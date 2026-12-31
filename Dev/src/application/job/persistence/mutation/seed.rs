//! Stage generated jobs under the registry lock so readers never see partial TOML.
//! `commit_noreplace` prevents a racing save from being overwritten after an absence check.

use std::path::{Path, PathBuf};

use crate::job::persistence::codec::staged_text;
use crate::job::persistence::registry::{lock_job_mutations, registered_job_path_in};

/// What a single seed attempt did.
#[derive(Debug, Eq, PartialEq)]
pub enum SeedOutcome {
    /// The file did not exist and now holds exactly `text`.
    Written,
    /// A file was already there and `overwrite` was not requested, so it was left untouched.
    Kept,
}

/// Seed a job under the registry lock. Without `overwrite`, atomic no-replace publication
/// preserves any job created concurrently.
pub fn seed_job_file(
    dir: &Path,
    name: &str,
    text: &str,
    overwrite: bool,
) -> std::io::Result<(PathBuf, SeedOutcome)> {
    let _lock = lock_job_mutations(dir)?;
    let path = registered_job_path_in(dir, name)?;
    let staged = staged_text(&path, text)?;
    if overwrite {
        staged.commit()?;
        return Ok((path, SeedOutcome::Written));
    }
    match staged.commit_noreplace() {
        Ok(()) => Ok((path, SeedOutcome::Written)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok((path, SeedOutcome::Kept))
        }
        Err(error) => Err(error),
    }
}
