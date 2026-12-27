//! The sync-mode archive: the record of what the two sides last agreed on.
//!
//! Refresh records only agreement observed on both roots. Deferred work and edit-versus-delete
//! conflicts retain the previous common generation for the same pair of roots.
//!
//! Reading is separate from replacement because the read path is used by Compare and by the CLI's
//! snapshot commands, which must never take the write lock.

mod agreement;
mod binding;
mod paths;
mod publish;
mod refresh;
pub(super) mod shared;
mod target;

#[cfg(test)]
mod tests;

pub use binding::matches_snapshots;
pub(super) use binding::{check as check_binding, job_binding};
pub(crate) use refresh::refresh_archive_with;
pub use shared::timeline::{shared_history, SharedPage, SharedVersion, WriterPlatform};

use self::target::ArchiveTarget;

use crate::model::table::TableArtifact;
use std::io::{self};
use std::path::Path;

pub fn load_archive(destination: &Path) -> io::Result<Option<TableArtifact>> {
    match ArchiveTarget::open_for_read(destination)? {
        Some(target) => {
            let lock = target.acquire_lock()?;
            target.load_or_migrate(&lock)
        }
        None => Ok(None),
    }
}
