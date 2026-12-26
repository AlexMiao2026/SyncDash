//! A disconnected SFTP session cannot release its remote lease. After the owner
//! has stopped writing, remember exactly which release it failed to publish.
//! The next authorized acquisition can complete it even in a new process. No
//! clock, process ID or heartbeat timeout is sufficient to release a live claim.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;

use crate::foundation::path::{base_name, RootRelativePath};
use crate::foundation::token::{is_lower_hex, TOKEN_HEX_LEN};
use crate::fs::local_root::LocalRoot;
use crate::fs::vfs::{Vfs, VfsEntryKind};

use super::{invalid_lock, lease_identity_is_current, release_claim, LockAnchor, LockClaim};

#[cfg(test)]
mod tests;

pub(super) struct PendingReleases(pub(super) PathBuf);

const MAX_RECEIPT: u64 = 1024 * 1024;

fn stage_names(bytes: &[u8]) -> io::Result<Vec<RootRelativePath>> {
    let paths: Vec<RootRelativePath> = serde_json::from_slice(bytes)?;
    for path in &paths {
        let valid = base_name(path.as_str())
            .strip_prefix(crate::foundation::names::TEMP_PREFIX)
            .and_then(|name| name.rsplit_once('.'))
            .is_some_and(|(base, token)| !base.is_empty() && is_lower_hex(token, TOKEN_HEX_LEN));
        if !valid {
            return Err(invalid_lock("invalid SFTP staging name in pending release"));
        }
    }
    Ok(paths)
}

fn encode_stages(names: &[String]) -> io::Result<Vec<u8>> {
    let stages = serde_json::to_vec(names)?;
    if stages.len() as u64 + 32 > MAX_RECEIPT || stage_names(&stages).is_err() {
        // Optional debris cleanup must never prevent persisting the owner's release.
        // Validation of a receipt already on disk remains strict.
        crate::log_warn!(
            "root-lock",
            "saving the SFTP release without an invalid or oversized cleanup list"
        );
        return Ok(b"[]".to_vec());
    }
    Ok(stages)
}

fn remove_stage(vfs: &dyn Vfs, path: &RootRelativePath) -> io::Result<()> {
    let rel = path.as_str();
    // A parent may have changed while offline. Never follow a substituted link
    // through a previously valid relative path or sweep other writers' files.
    for (end, _) in rel.match_indices('/') {
        match vfs.stat(&rel[..end])?.map(|entry| entry.kind) {
            Some(VfsEntryKind::Directory) => {}
            None => return Ok(()),
            _ => return Err(invalid_lock("SFTP staging parent is no longer a directory")),
        }
    }
    match vfs.stat(rel)?.map(|entry| entry.kind) {
        Some(VfsEntryKind::File) => Ok(vfs.remove_file(rel)?),
        None => Ok(()),
        _ => Err(invalid_lock("SFTP staging name is no longer a file")),
    }
}

impl PendingReleases {
    pub(super) fn for_root(vfs: &Arc<dyn Vfs>) -> Option<Self> {
        (vfs.caps().protocol == "sftp")
            .then(|| Self(crate::foundation::dirs::data_dir().join("pending-releases")))
    }

    // Opaque, deterministic lookup. The remote directory never supplies a local
    // filename or a release request. Bind every immutable field and the endpoint.
    fn key(vfs: &Arc<dyn Vfs>, claim: &LockClaim) -> io::Result<(RootRelativePath, [u8; 32])> {
        let bytes = serde_json::to_vec(&("release-v1", vfs.identity(), claim))?;
        let digest = blake3::hash(&bytes);
        let name = RootRelativePath::new(digest.to_hex().to_string())
            .map_err(|e| invalid_lock(e.to_string()))?;
        Ok((name, *digest.as_bytes()))
    }

    fn save(&self, vfs: &Arc<dyn Vfs>, claim: &LockClaim) -> io::Result<()> {
        let (name, digest) = Self::key(vfs, claim)?;
        let stages = encode_stages(&vfs.abandoned_stages())?;
        let root = LocalRoot::create(self.0.clone())?;
        let mut record = root.create_staged(&name)?;
        record.write_all(blake3::keyed_hash(&digest, &stages).as_bytes())?;
        record.write_all(&stages)?;
        record.seal(true)?;
        record.commit_noreplace()
    }

    /// Called only for the latest claim in a fully validated ledger.
    pub(super) fn complete(
        &self,
        vfs: &Arc<dyn Vfs>,
        anchor: &LockAnchor,
        claim: &LockClaim,
        already_released: bool,
    ) -> io::Result<bool> {
        let (name, digest) = Self::key(vfs, claim)?;
        let (root, record) = match LocalRoot::open(self.0.clone())
            .and_then(|root| root.open_read(&name).map(|file| (root, file)))
        {
            Ok(pair) => pair,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        let mut contents = Vec::new();
        (&record).take(MAX_RECEIPT + 1).read_to_end(&mut contents)?;
        if contents.len() as u64 > MAX_RECEIPT || contents.len() < 32 {
            return Err(invalid_lock("invalid pending SFTP release record"));
        }
        let (checksum, bytes) = contents.split_at(32);
        if blake3::keyed_hash(&digest, bytes).as_bytes() != checksum {
            return Err(invalid_lock("invalid pending SFTP release checksum"));
        }
        let stages = stage_names(bytes)?;
        if !already_released {
            if !lease_identity_is_current(vfs, anchor, claim) {
                return Err(invalid_lock("SFTP lease changed before recovery"));
            }
            for path in stages {
                if let Err(error) = remove_stage(vfs.as_ref(), &path) {
                    // A leftover private file must not permanently lock the whole tree.
                    crate::log_warn!(
                        "root-lock",
                        "could not remove abandoned SFTP stage {}: {error}",
                        path.as_str()
                    );
                }
            }
            release_claim(vfs, claim)?;
        }
        match root.remove_open_file(&name, &record) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                crate::log_warn!(
                    "root-lock",
                    "SFTP lease released but local receipt cleanup failed: {e}"
                );
            }
            _ => {}
        }
        Ok(!already_released)
    }
}

pub(super) fn defer(
    store: Option<&PendingReleases>,
    vfs: &Arc<dyn Vfs>,
    claim: &LockClaim,
    error: io::Error,
) -> io::Error {
    let Some(store) = store else { return error };
    match store.save(vfs, claim) {
        Ok(()) => io::Error::new(
            error.kind(),
            format!("{error}. Pending SFTP release saved. Reconnect and run Compare and Apply again from this machine"),
        ),
        Err(save) => io::Error::other(format!(
            "{error}. Could not save the pending SFTP release: {save}"
        )),
    }
}

pub(super) fn release(
    store: Option<&PendingReleases>,
    vfs: &Arc<dyn Vfs>,
    anchor: &LockAnchor,
    claim: &LockClaim,
) -> io::Result<()> {
    if store.is_some() && !lease_identity_is_current(vfs, anchor, claim) {
        return Err(defer(
            store,
            vfs,
            claim,
            io::Error::other("could not verify the SFTP lease for release"),
        ));
    }
    release_claim(vfs, claim).map_err(|e| defer(store, vfs, claim, e.into()))
}
