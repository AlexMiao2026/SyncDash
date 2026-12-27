//! Exclusive lease for a sync root.
//!
//! `.syncdash.lock` is an immutable random ledger anchor. Each acquisition contends on one
//! generation-specific claim name with an atomic no-replace commit; release is a separate,
//! owner-specific immutable record. No guard updates or deletes a shared claim, so an old guard
//! cannot touch or release a later owner's lease.
//! A stopped owner's exact local release receipt, or its unlocked write-ahead
//! receipt after process death, can finish the matching lease on a later Apply.

mod artifact;
mod ledger;
mod owner;
mod pending;
mod record_store;

#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;

use crate::fs::local_root::LocalRoot;
use crate::fs::vfs::error::VfsErrorKind;
use crate::fs::vfs::{ReconnectGuard, Vfs};

use self::artifact::{
    claim_name, heartbeat_name, invalid_lock, release_name, LockAnchor, LockClaim, LockHeartbeat,
    LOCK_PROTOCOL,
};
use self::ledger::{
    inspect_ledger, lease_identity_is_current, occupied_error, release_claim,
    verified_lease_records,
};
use self::record_store::{ensure_anchor, publish_record};

#[cfg(not(test))]
const HEARTBEAT_MS: u64 = 4000;
#[cfg(test)]
const HEARTBEAT_MS: u64 = 40;
#[cfg(not(test))]
const HEARTBEAT_POLL_MS: u64 = 250;
#[cfg(test)]
const HEARTBEAT_POLL_MS: u64 = 10;

/// A read-only identity for history. Only lease acquisition may create an anchor.
pub(crate) fn ledger_id(vfs: &Arc<dyn Vfs>) -> std::io::Result<Option<String>> {
    Ok(record_store::read_anchor(vfs)?.map(|anchor| anchor.ledger_id))
}

pub struct RootLock {
    vfs: Arc<dyn Vfs>,
    anchor: LockAnchor,
    claim: LockClaim,
    heartbeat_stop: Option<Sender<()>>,
    lease_lost: Arc<AtomicBool>,
    pub(crate) guard: ReconnectGuard,
    checks: ledger::LeaseChecks,
    heartbeat: Option<std::thread::JoinHandle<()>>,
    pending: Option<pending::PendingReleases>,
    receipt: Option<owner::Receipt>,
}

impl RootLock {
    pub fn acquire_vfs(vfs: &Arc<dyn Vfs>) -> std::io::Result<Self> {
        Self::acquire(vfs, pending::PendingReleases::for_root(vfs))
    }

    fn acquire(
        vfs: &Arc<dyn Vfs>,
        pending: Option<pending::PendingReleases>,
    ) -> std::io::Result<Self> {
        Self::acquire_inner(vfs, pending, None)
    }

    pub(crate) fn acquire_for_apply(
        vfs: &Arc<dyn Vfs>,
        store: Option<&LocalRoot>,
    ) -> std::io::Result<Self> {
        Self::acquire_inner(vfs, pending::PendingReleases::for_root(vfs), store)
    }

    pub(crate) fn recovery(&self) -> Option<(&LocalRoot, &str)> {
        Some((&self.receipt.as_ref()?.root, &self.anchor.ledger_id))
    }

    fn acquire_inner(
        vfs: &Arc<dyn Vfs>,
        pending: Option<pending::PendingReleases>,
        store: Option<&LocalRoot>,
    ) -> std::io::Result<Self> {
        let anchor = ensure_anchor(vfs)?;
        let (claim, receipt) = loop {
            let state = inspect_ledger(vfs, &anchor)?;
            if let (Some(store), Some(latest)) = (&pending, &state.latest) {
                if store.complete(vfs, &anchor, latest, state.latest_released)? {
                    // Another contender may already have acquired the next generation.
                    continue;
                }
            }
            if let (Some(root), Some(latest)) = (store, &state.latest) {
                if owner::Receipt::recover(root, vfs, &anchor, latest, state.latest_released)? {
                    continue;
                }
            }
            let generation = match state.latest {
                Some(ref latest) if !state.latest_released => {
                    return Err(occupied_error(vfs, latest));
                }
                Some(ref latest) => latest.generation.checked_add(1).ok_or_else(|| {
                    invalid_lock(
                        "lock generation exhausted; start a new ledger after all owners stop",
                    )
                })?,
                None => 0,
            };
            let candidate = LockClaim {
                protocol: LOCK_PROTOCOL,
                ledger_id: anchor.ledger_id.clone(),
                generation,
                owner_id: super::vfs::random_name_token().map_err(std::io::Error::from)?,
                host: crate::foundation::machine::host_name(),
                pid: std::process::id(),
                started_ms: crate::foundation::time::now_ms(),
            };
            let path = claim_name(&anchor.ledger_id, generation);
            let receipt = store
                .map(|root| owner::Receipt::create(root, vfs.as_ref(), &candidate))
                .transpose()?;
            match publish_record(vfs, &path, &candidate) {
                Ok(()) => break (candidate, receipt),
                Err(publish_error) => {
                    let after = inspect_ledger(vfs, &anchor).map_err(|error| {
                        // An unacknowledged exclusive claim may already be visible. No
                        // operation will run under this candidate once we return an error.
                        pending::defer(pending.as_ref(), vfs, &candidate, error)
                    })?;
                    if after.latest.as_ref() != Some(&candidate) || after.latest_released {
                        if let Some(receipt) = receipt {
                            receipt.retire();
                        }
                    } else {
                        // A backend may report a durability/transport error after the atomic
                        // namespace operation already succeeded. The immutable body identifies
                        // our own claim exactly, so continue as its owner instead of orphaning a
                        // live generation and reporting ourselves as the contender.
                        break (candidate, receipt);
                    }
                    match after.latest {
                        Some(ref winner) if !after.latest_released => {
                            return Err(occupied_error(vfs, winner));
                        }
                        Some(ref winner) if winner.generation >= generation => continue,
                        _ => return Err(publish_error.into()),
                    }
                }
            }
        };

        let heartbeat_path = heartbeat_name(&claim.ledger_id, claim.generation, &claim.owner_id);
        let heartbeat_record = LockHeartbeat {
            protocol: LOCK_PROTOCOL,
            ledger_id: claim.ledger_id.clone(),
            generation: claim.generation,
            owner_id: claim.owner_id.clone(),
        };
        let records = match publish_record(vfs, &heartbeat_path, &heartbeat_record)
            .map_err(std::io::Error::from)
            .and_then(|_| verified_lease_records(vfs, &anchor, &claim))
        {
            Ok(records) => records,
            Err(error) => {
                pending::release(pending.as_ref(), vfs, &anchor, &claim)?;
                if let Some(receipt) = receipt {
                    receipt.retire();
                }
                return Err(error);
            }
        };
        let guard = ReconnectGuard {
            stop: Arc::default(),
            records,
            release: release_name(&claim.ledger_id, claim.generation, &claim.owner_id),
        };
        vfs.set_reconnect_guard(Some(guard.clone()));

        let (heartbeat_stop, heartbeat_wake) = mpsc::channel();
        let lease_lost = Arc::new(AtomicBool::new(false));
        let heartbeat_lost = lease_lost.clone();
        let heartbeat_vfs = vfs.clone();
        let heartbeat_anchor = anchor.clone();
        let heartbeat_claim = claim.clone();
        let heartbeat = std::thread::spawn(move || {
            let mut elapsed = 0u64;
            let mut touch_warning_emitted = false;
            loop {
                match heartbeat_wake
                    .recv_timeout(std::time::Duration::from_millis(HEARTBEAT_POLL_MS))
                {
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if !lease_identity_is_current(&heartbeat_vfs, &heartbeat_anchor, &heartbeat_claim) {
                    heartbeat_lost.store(true, Ordering::Release);
                    break;
                }
                elapsed += HEARTBEAT_POLL_MS;
                if elapsed < HEARTBEAT_MS {
                    continue;
                }
                elapsed = 0;
                let path = heartbeat_name(
                    &heartbeat_claim.ledger_id,
                    heartbeat_claim.generation,
                    &heartbeat_claim.owner_id,
                );
                if let Err(error) =
                    heartbeat_vfs.set_mtime(&path, crate::foundation::time::now_ms() as i64)
                {
                    if error.kind != VfsErrorKind::Unsupported && !touch_warning_emitted {
                        crate::log_warn!(
                            "root-lock",
                            "root lock remains owned, but its observational heartbeat timestamp could not be refreshed on {}: {}",
                            heartbeat_vfs.display(),
                            error
                        );
                        touch_warning_emitted = true;
                    }
                }
            }
        });

        Ok(Self {
            vfs: vfs.clone(),
            anchor,
            claim,
            heartbeat_stop: Some(heartbeat_stop),
            lease_lost,
            guard,
            checks: ledger::LeaseChecks::default(),
            heartbeat: Some(heartbeat),
            pending,
            receipt,
        })
    }

    pub(crate) fn generation(&self) -> u64 {
        self.claim.generation
    }

    pub fn lease_lost(&self) -> bool {
        self.lease_lost.load(Ordering::Acquire)
    }

    pub(crate) fn lease_loss_signal(&self) -> Arc<AtomicBool> {
        self.lease_lost.clone()
    }

    pub(crate) fn verify_lease_identity(&self) -> bool {
        let check = || {
            let valid = match self.vfs.check_lease_proof(&self.guard) {
                None => lease_identity_is_current(&self.vfs, &self.anchor, &self.claim),
                Some(Ok(())) => true,
                Some(Err(error)) => {
                    crate::log_warn!(
                        "root-lock",
                        "Could not verify root lock on {}: {error}",
                        self.vfs.display()
                    );
                    false
                }
            };
            if !valid {
                self.lease_lost.store(true, Ordering::Release);
            }
        };
        if self.vfs.caps().protocol == "sftp" {
            self.checks.verify(check);
        } else {
            check();
        }
        !self.lease_lost()
    }

    /// Finish once, after the last mutation. A failed remote release must be
    /// visible to the caller before it decides whether to refresh the archive.
    pub(crate) fn finish(&mut self) -> std::io::Result<()> {
        let Some(stop) = self.heartbeat_stop.take() else {
            return Ok(());
        };
        // The heartbeat itself can be waiting for the network under the connection mutex.
        // Wake it before joining or attempting a release on the same connection.
        self.guard.stop.request();
        let _ = stop.send(());
        if let Some(heartbeat) = self.heartbeat.take() {
            let _ = heartbeat.join();
        }
        let result = pending::release(self.pending.as_ref(), &self.vfs, &self.anchor, &self.claim);
        self.vfs.set_reconnect_guard(None);
        if result.is_ok() {
            if let Some(receipt) = self.receipt.take() {
                receipt.retire();
            }
        }
        result
    }
}

impl Drop for RootLock {
    fn drop(&mut self) {
        if let Err(error) = self.finish() {
            crate::log_warn!(
                "root-lock",
                "could not publish release for root lock generation {} on {}: {}",
                self.claim.generation,
                self.vfs.display(),
                error
            );
        }
    }
}
