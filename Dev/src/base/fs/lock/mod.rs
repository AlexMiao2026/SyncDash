//! Exclusive lease for a sync root.
//!
//! `.syncdash.lock` is an immutable random ledger anchor. Each acquisition contends on one
//! generation-specific claim name with an atomic no-replace commit; release is a separate,
//! owner-specific immutable record. No guard updates or deletes a shared claim, so an old guard
//! cannot touch or release a later owner's lease.
//! After an interrupted SFTP run, only a local record made by the stopped owner
//! can authorize finishing that exact release on a subsequent Apply.

mod artifact;
mod ledger;
mod pending;
mod record_store;

#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;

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

pub struct RootLock {
    vfs: Arc<dyn Vfs>,
    anchor: LockAnchor,
    claim: LockClaim,
    heartbeat_stop: Option<Sender<()>>,
    lease_lost: Arc<AtomicBool>,
    pub(crate) reconnect_stop: Arc<crate::fs::vfs::ReconnectStop>,
    heartbeat: Option<std::thread::JoinHandle<()>>,
    pending: Option<pending::PendingReleases>,
}

impl RootLock {
    pub fn acquire_vfs(vfs: &Arc<dyn Vfs>) -> std::io::Result<Self> {
        Self::acquire(vfs, pending::PendingReleases::for_root(vfs))
    }

    fn acquire(
        vfs: &Arc<dyn Vfs>,
        pending: Option<pending::PendingReleases>,
    ) -> std::io::Result<Self> {
        let anchor = ensure_anchor(vfs)?;
        let claim = loop {
            let state = inspect_ledger(vfs, &anchor)?;
            if let (Some(store), Some(latest)) = (&pending, &state.latest) {
                if store.complete(vfs, &anchor, latest, state.latest_released)? {
                    // Another contender may already have acquired the next generation.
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
            match publish_record(vfs, &path, &candidate) {
                Ok(()) => break candidate,
                Err(publish_error) => {
                    let after = inspect_ledger(vfs, &anchor).map_err(|error| {
                        // An unacknowledged exclusive claim may already be visible. No
                        // operation will run under this candidate once we return an error.
                        pending::defer(pending.as_ref(), vfs, &candidate, error)
                    })?;
                    match after.latest {
                        // A backend may report a durability/transport error after the atomic
                        // namespace operation already succeeded. The immutable body identifies
                        // our own claim exactly, so continue as its owner instead of orphaning a
                        // live generation and reporting ourselves as the contender.
                        Some(ref winner) if winner == &candidate && !after.latest_released => {
                            break candidate;
                        }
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
                return Err(error);
            }
        };
        let reconnect_stop = Arc::new(crate::fs::vfs::ReconnectStop::default());
        vfs.set_reconnect_guard(Some(ReconnectGuard {
            stop: reconnect_stop.clone(),
            records,
            release: release_name(&claim.ledger_id, claim.generation, &claim.owner_id),
        }));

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
            reconnect_stop,
            heartbeat: Some(heartbeat),
            pending,
        })
    }

    pub fn lease_lost(&self) -> bool {
        self.lease_lost.load(Ordering::Acquire)
    }

    pub(crate) fn lease_loss_signal(&self) -> Arc<AtomicBool> {
        self.lease_lost.clone()
    }

    pub(crate) fn verify_lease_identity(&self) -> bool {
        let current = lease_identity_is_current(&self.vfs, &self.anchor, &self.claim);
        if !current {
            self.lease_lost.store(true, Ordering::Release);
        }
        current
    }

    /// Finish once, after the last mutation. A failed remote release must be
    /// visible to the caller before it decides whether to refresh the archive.
    pub(crate) fn finish(&mut self) -> std::io::Result<()> {
        let Some(stop) = self.heartbeat_stop.take() else {
            return Ok(());
        };
        let _ = stop.send(());
        if let Some(heartbeat) = self.heartbeat.take() {
            let _ = heartbeat.join();
        }
        let result = pending::release(self.pending.as_ref(), &self.vfs, &self.anchor, &self.claim);
        self.vfs.set_reconnect_guard(None);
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
