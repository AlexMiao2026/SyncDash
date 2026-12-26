//! Durable proof of *this machine's* claim, created before publishing it.
//! The OS drops the exclusive file lock on process death. A matching record
//! alone, an old timestamp or a reused PID can never displace a running owner.

use std::fs::{File, TryLockError};
use std::io::{self, Read, Write};
use std::sync::Arc;

use crate::foundation::path::RootRelativePath;
use crate::fs::local_root::LocalRoot;
use crate::fs::vfs::Vfs;

use super::{invalid_lock, lease_identity_is_current, release_claim, LockAnchor, LockClaim};

pub(super) struct Receipt {
    pub root: LocalRoot,
    name: RootRelativePath,
    file: File,
}

fn key(vfs: &dyn Vfs, claim: &LockClaim) -> io::Result<(RootRelativePath, [u8; 32])> {
    let bytes = serde_json::to_vec(&("apply-owner-v1", vfs.identity(), claim))?;
    let digest = blake3::hash(&bytes);
    let name = RootRelativePath::new(format!("owner-{}", digest.to_hex()))
        .map_err(|e| invalid_lock(e.to_string()))?;
    Ok((
        name,
        blake3::derive_key("SyncDash owner receipt v1", &bytes),
    ))
}

impl Receipt {
    pub fn create(root: &LocalRoot, vfs: &dyn Vfs, claim: &LockClaim) -> io::Result<Self> {
        let (name, proof) = key(vfs, claim)?;
        let mut file = root.create_regular_file_new(&name)?;
        file.try_lock().map_err(io::Error::from)?;
        file.write_all(&proof)?;
        file.sync_all()?;
        root.sync_parent(&name)?;
        Ok(Self {
            root: root.clone(),
            name,
            file,
        })
    }

    /// Only the latest generation in the fully validated ledger is eligible.
    pub fn recover(
        root: &LocalRoot,
        vfs: &Arc<dyn Vfs>,
        anchor: &LockAnchor,
        claim: &LockClaim,
        released: bool,
    ) -> io::Result<bool> {
        let (name, expected) = key(vfs.as_ref(), claim)?;
        let file = match root.open_read(&name) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(false),
            Err(TryLockError::Error(e)) => return Err(e),
        }
        let mut proof = Vec::new();
        (&file).take(33).read_to_end(&mut proof)?;
        if proof != expected {
            return Err(invalid_lock("invalid local Apply owner receipt"));
        }
        if !released {
            if !lease_identity_is_current(vfs, anchor, claim) {
                return Err(invalid_lock("root lease changed before crash recovery"));
            }
            release_claim(vfs, claim)?;
            crate::log_info!(
                "root-lock",
                "Recovered interrupted Apply lease on {}",
                vfs.display()
            );
        }
        Self {
            root: root.clone(),
            name,
            file,
        }
        .retire();
        Ok(!released)
    }

    pub fn retire(self) {
        if let Err(error) = self.root.remove_open_file(&self.name, &self.file) {
            crate::log_warn!("root-lock", "Could not retire Apply owner receipt: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::lock::{inspect_ledger, RootLock};
    use crate::fs::vfs::memory::MemVfs;

    fn fixture() -> (Arc<dyn Vfs>, LocalRoot) {
        let token = crate::fs::vfs::random_name_token().unwrap();
        let dir = std::env::temp_dir().join(format!("syncdash-owner-{token}"));
        (
            Arc::new(MemVfs::new("owner")),
            LocalRoot::create(dir).unwrap(),
        )
    }

    fn remove_store(store: LocalRoot) {
        let path = store.display_path().to_owned();
        drop(store);
        std::fs::remove_dir(path).unwrap();
    }

    fn abandon(mut lease: RootLock) -> LockClaim {
        // Stop the heartbeat and close the OS handle without publishing a release.
        drop(lease.heartbeat_stop.take());
        lease.heartbeat.take().unwrap().join().unwrap();
        lease.claim.clone()
    }

    #[test]
    fn live_receipt_excludes_contenders_and_crash_recovers_once() {
        let (root, store) = fixture();
        let acquire = || RootLock::acquire_for_apply(&root, Some(&store));
        let first = acquire().unwrap();
        assert_eq!(acquire().err().unwrap().kind(), io::ErrorKind::WouldBlock);
        let old = abandon(first);
        assert_eq!(
            RootLock::acquire_vfs(&root).err().unwrap().kind(),
            io::ErrorKind::WouldBlock
        );
        let next = acquire().unwrap();
        assert_eq!(next.claim.generation, old.generation + 1);
        assert_eq!(next.claim.ledger_id, old.ledger_id);
        assert_eq!(acquire().err().unwrap().kind(), io::ErrorKind::WouldBlock);
        drop(next);
        remove_store(store);
    }

    #[test]
    fn missing_corrupt_or_mismatched_receipts_never_displace_a_claim() {
        let (root, store) = fixture();
        let first = RootLock::acquire_for_apply(&root, Some(&store)).unwrap();
        let anchor = first.anchor.clone();
        let old = abandon(first);
        let other: Arc<dyn Vfs> = Arc::new(MemVfs::new("elsewhere"));
        assert!(!Receipt::recover(&store, &other, &anchor, &old, false).unwrap());
        let mut changed = old.clone();
        changed.started_ms += 1;
        assert!(!Receipt::recover(&store, &root, &anchor, &changed, false).unwrap());
        let (name, _) = key(root.as_ref(), &old).unwrap();
        let mut corrupt = store.create_staged(&name).unwrap();
        corrupt.write_all(&[0; 32]).unwrap();
        corrupt.commit().unwrap();
        let error = RootLock::acquire_for_apply(&root, Some(&store))
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!inspect_ledger(&root, &anchor).unwrap().latest_released);
        store.remove_file(&name).unwrap();
        assert_eq!(
            RootLock::acquire_for_apply(&root, Some(&store))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        remove_store(store);
    }
}
