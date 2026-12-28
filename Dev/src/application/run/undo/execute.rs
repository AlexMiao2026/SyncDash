//! Reconstruct and read back each original before touching the live name.
//! An undo never unlinks a user file. A changed occupant is returned only
//! to an absent name while both leases are still held.

use super::{content, invalid, Pair};
use crate::foundation::path::RootRelativePath;
use crate::fs::vfs::{Vfs, WriteHint, WriteStaged};
use crate::model::undo::{Change, Image, Inverse, Retained};
use std::io;

enum Prepared {
    File(Box<dyn WriteStaged>),
    Link(String),
}

impl Prepared {
    fn publish(self, root: &dyn Vfs, path: &str) -> io::Result<()> {
        match self {
            Self::Link(target) => root.make_symlink(path, &target)?,
            Self::File(writer) => {
                writer.check_publish_session()?;
                let report = writer.commit_noreplace()?;
                if let Some(error) = report.mode_error.or(report.mtime_error) {
                    return Err(io::Error::other(format!(
                        "Original restored, but metadata could not be applied: {error}"
                    )));
                }
            }
        }
        Ok(())
    }
}

fn prepare(
    pair: Pair<'_>,
    change: &Change,
    original: &Image,
    store: &Retained,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<Prepared> {
    let root = content::root(pair, &change.side);
    let path = change.path.as_str();
    content::parents(root, path, check)?;
    check()?;
    match original {
        Image::Link { target } => {
            content::original(pair, change, original, store, |_| Ok(()))?;
            Ok(Prepared::Link(target.clone()))
        }
        Image::File {
            size,
            digest,
            mtime_ms,
            mode,
        } => {
            let mut writer = root.open_write(
                path,
                &WriteHint {
                    mtime_ms: Some(*mtime_ms),
                    mode: mode.filter(|_| root.caps().unix_mode.yes()),
                },
            )?;
            content::original(pair, change, original, store, |chunk| {
                Ok(writer.write(chunk)?)
            })?;
            writer.seal(pair.job.fsync)?;
            if writer.staged_len()? != *size {
                return Err(invalid("Restored stage size changed"));
            }
            if let Some(proof) = writer.staged_digest(*size, &mut || Ok(()))? {
                if proof != *digest {
                    return Err(invalid("Restored stage does not match its original"));
                }
            } else {
                content::stream(writer.open_staged_read()?, *size, digest, |_| Ok(()))?;
            }
            writer.check_publish_session()?;
            Ok(Prepared::File(writer))
        }
    }
}

fn sync_parent(root: &dyn Vfs, path: &str) -> io::Result<()> {
    if let Some(local) = root.local_root() {
        local.sync_parent(&RootRelativePath::try_from(path).map_err(io::Error::other)?)?;
    }
    Ok(())
}

fn require(root: &dyn Vfs, path: &str, published: &Image) -> io::Result<()> {
    if !content::matches(root, path, published)? {
        return Err(invalid(
            "A later edit was detected. Undo stopped before replacing it",
        ));
    }
    Ok(())
}

fn rollback(
    root: &dyn Vfs,
    held: &str,
    path: &str,
    check: &dyn Fn() -> io::Result<()>,
    cause: io::Error,
) -> io::Error {
    let result = check().and_then(|_| Ok(root.rename_noreplace(held, path)?));
    match result {
        Ok(()) => cause,
        Err(error) => io::Error::other(format!(
            "{cause}. Could not return the displaced file ({error}). Preserved at {held}"
        )),
    }
}

fn claim(
    root: &dyn Vfs,
    path: &str,
    published: &Image,
    held: &str,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    content::parents(root, held, check)?;
    require(root, path, published)?;
    check()?;
    root.rename_noreplace(path, held)?;
    let result = require(root, held, published)
        .and_then(|_| sync_parent(root, held))
        .and_then(|_| sync_parent(root, path));
    result.map_err(|error| rollback(root, held, path, check, error))
}

pub(super) fn restore(
    pair: Pair<'_>,
    changes: &[Change],
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let session = crate::fs::vfs::random_name_token()?;
    for (i, change) in changes.iter().enumerate() {
        let root = content::root(pair, &change.side);
        let path = change.path.as_str();
        let held = content::recovery_path(&session, path);
        let result = (|| -> io::Result<()> {
            check()?;
            match &change.inverse {
                Inverse::Retire { published } => claim(root, path, published, &held, check)?,
                Inverse::Replace {
                    published,
                    original,
                    store,
                } => {
                    let staged = prepare(pair, change, original, store, check)?;
                    claim(root, path, published, &held, check)?;
                    if let Err(error) = check().and_then(|_| staged.publish(root, path)) {
                        return Err(rollback(root, &held, path, check, error));
                    }
                }
                Inverse::Recover { original, store } => {
                    let staged = prepare(pair, change, original, store, check)?;
                    check()?;
                    if content::inspect(root, path)?.is_some() {
                        return Err(invalid("The deleted name was recreated"));
                    }
                    staged.publish(root, path)?;
                }
                Inverse::Rename {
                    from, published, ..
                } => {
                    if content::inspect(root, from.as_str())?.is_some() {
                        return Err(invalid("The previous name was recreated"));
                    }
                    claim(root, path, published, from.as_str(), check)?;
                }
                Inverse::Mode {
                    published,
                    previous,
                } => {
                    claim(root, path, published, &held, check)?;
                    let result = (|| -> io::Result<()> {
                        check()?;
                        root.set_mode(&held, *previous)?;
                        check()?;
                        Ok(root.rename_noreplace(&held, path)?)
                    })();
                    if let Err(error) = result {
                        return Err(rollback(root, &held, path, check, error));
                    }
                }
                Inverse::Directory => {
                    if content::inspect(root, path)?.is_some() {
                        return Err(invalid("The directory name was recreated"));
                    }
                    root.mkdir_all(path)?;
                }
            }
            if pair.job.fsync {
                sync_parent(root, path)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "Undo stopped after {i} change(s) at '{}': {error}. Preview the run again.",
                    path
                ),
            ));
        }
        if matches!(
            change.inverse,
            Inverse::Retire { .. } | Inverse::Replace { .. }
        ) {
            crate::log_info!(
                "undo",
                "Retained {} file '{}' at '{}'",
                change.side.as_str(),
                path,
                held
            );
        }
    }
    Ok(())
}
