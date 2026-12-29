//! Flush each intended inverse before changing a name or its permissions.
//! Completed frames replace predicted metadata with observed evidence.

use super::schedule::Shared;
use crate::foundation::path::{EntryName, RootRelativePath};
use crate::fs::vfs::{VMeta, VfsEntryKind};
use crate::model::{
    digest::Blake3Digest,
    plan::{Action, Op, PriorEntry, Side},
    undo::{Change, Image, Inverse, Retained},
};
use std::io;

fn missing() -> io::Error {
    io::Error::other("Cannot record undo without complete file evidence")
}

fn file(size: u64, digest: Option<&str>, mtime_ms: i64, mode: Option<u32>) -> io::Result<Image> {
    Ok(Image::File {
        size,
        digest: Blake3Digest::parse(digest.ok_or_else(missing)?).map_err(|_| missing())?,
        mtime_ms,
        mode,
    })
}

fn prior(op: &Op) -> io::Result<Image> {
    match op.prior.as_deref() {
        Some(PriorEntry::File {
            size,
            hash,
            mtime_ms,
            mode,
            ..
        }) => file(*size, hash.as_deref(), *mtime_ms, *mode),
        Some(PriorEntry::Symlink { link }) => Ok(Image::Link {
            target: link.clone(),
        }),
        _ => Err(missing()),
    }
}

impl Shared<'_> {
    /// A desktop direction change can turn a metadata-only copy into a
    /// removal. Gather its undo proof before the first namespace change,
    /// retaining any sampled comparison as a separate prerequisite.
    pub(super) fn complete_evidence(
        &self,
        op: &Op,
        pp: &crate::obs::progress::PhaseProgress<'_>,
    ) -> io::Result<Option<Op>> {
        use super::file_transaction::evidence_hash;
        use crate::model::digest::{is_blake3_hex, is_sampled_digest};
        if self.undo.is_none()
            || op.link.is_some()
            || !matches!(op.action, Action::Delete | Action::Move)
            || op.hash.as_deref().is_some_and(is_blake3_hex)
        {
            return Ok(None);
        }
        let root = self.exec_other(&op.side).0.as_ref();
        let path = if op.action == Action::Move {
            op.from.as_deref().ok_or_else(missing)?
        } else {
            &op.path
        };
        let Some(meta) = root.stat(path)? else {
            return if op.action == Action::Delete {
                Ok(None)
            } else {
                Err(missing())
            };
        };
        if meta.kind != VfsEntryKind::File || op.size != Some(meta.size) {
            return Err(missing());
        }
        if let Some(expected) = op.hash.as_deref() {
            if !is_sampled_digest(expected)
                || evidence_hash(self, root, path, meta.size, true, pp)? != expected
            {
                return Err(missing());
            }
        }
        let mut measured = op.clone();
        measured.hash = Some(evidence_hash(self, root, path, meta.size, false, pp)?);
        Ok(Some(measured))
    }

    fn store(&self, side: &Side) -> io::Result<Retained> {
        if self.opt.versioning && self.local_root_of(side).is_some() {
            let writer =
                super::preservation::version_writer(self, side, || self.check_before_mutation())?;
            let id = writer.as_ref().ok_or_else(missing)?.id();
            return Ok(Retained::Version {
                id: EntryName::try_from(id).map_err(io::Error::other)?,
            });
        }
        if self.trash_reaches(side) {
            let path = self
                .central_trash_root
                .as_ref()
                .ok_or_else(missing)?
                .display_path();
            let batch = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.parse().ok())
                .ok_or_else(missing)?;
            return Ok(Retained::LocalTrash { batch });
        }
        Ok(Retained::Trash {
            batch: self.retention_ms,
        })
    }

    fn write_change(
        &self,
        op: &Op,
        inverse: Inverse,
        preparing: bool,
        hold: Option<&str>,
    ) -> io::Result<()> {
        let path = RootRelativePath::try_from(op.path.as_str()).map_err(io::Error::other)?;
        let undo = self.undo.ok_or_else(missing)?;
        let change = Change {
            side: op.side.clone(),
            path,
            inverse,
        };
        if preparing {
            undo.prepare(change, hold)
        } else {
            undo.record(change)
        }
    }

    pub(super) fn record_removed(
        &self,
        op: &Op,
        meta: Option<&VMeta>,
        preparing: bool,
    ) -> io::Result<()> {
        if self.undo.is_none() {
            return Ok(());
        }
        let Some(before) = meta else {
            return self.write_change(op, Inverse::Directory, preparing, None);
        };
        let original = match &op.link {
            Some(target) => Image::Link {
                target: target.clone(),
            },
            None => file(
                before.size,
                op.hash.as_deref(),
                before.mtime_ms,
                before.mode,
            )?,
        };
        self.write_change(
            op,
            Inverse::Recover {
                original,
                store: self.store(&op.side)?,
            },
            preparing,
            None,
        )
    }

    pub(super) fn record_publication(&self, op: &Op, copy: Option<(u64, &str)>) -> io::Result<()> {
        if self.undo.is_none() {
            return Ok(());
        }
        let root = self.exec_other(&op.side).0;
        let published = if let Some(target) = &op.link {
            Image::Link {
                target: target.clone(),
            }
        } else {
            let meta = root.stat(&op.path)?.ok_or_else(missing)?;
            let (size, digest) = match copy {
                Some((size, digest)) => (size, Some(digest)),
                None if op.action == Action::Chmod => {
                    let Some(PriorEntry::File { size, hash, .. }) = op.prior.as_deref() else {
                        return Err(missing());
                    };
                    (*size, hash.as_deref())
                }
                None => (op.size.ok_or_else(missing)?, op.hash.as_deref()),
            };
            if meta.kind != VfsEntryKind::File || meta.size != size {
                return Err(missing());
            }
            file(
                size,
                digest,
                meta.mtime_ms,
                root.caps().unix_mode.yes().then_some(meta.mode).flatten(),
            )?
        };
        self.publication(op, published, false, None)
    }

    pub(super) fn prepare_publication(
        &self,
        op: &Op,
        copy: Option<(u64, &str, Option<i64>)>,
        hold: Option<&str>,
    ) -> io::Result<()> {
        if self.undo.is_none() {
            return Ok(());
        }
        let root = self.exec_other(&op.side).0;
        let published = if let Some(target) = &op.link {
            Image::Link {
                target: target.clone(),
            }
        } else if let Some((size, hash, time)) = copy {
            file(
                size,
                Some(hash),
                time.ok_or_else(missing)?,
                root.caps().unix_mode.yes().then_some(op.mode).flatten(),
            )?
        } else if op.action == Action::Chmod {
            let mut image = prior(op)?;
            let Image::File { mode, .. } = &mut image else {
                return Err(missing());
            };
            *mode = op.mode;
            image
        } else {
            let source = op.from.as_deref().ok_or_else(missing)?;
            let meta = root.stat(source)?.ok_or_else(missing)?;
            file(
                op.size.ok_or_else(missing)?,
                op.hash.as_deref(),
                meta.mtime_ms,
                meta.mode,
            )?
        };
        self.publication(op, published, true, hold)
    }

    fn publication(
        &self,
        op: &Op,
        published: Image,
        preparing: bool,
        hold: Option<&str>,
    ) -> io::Result<()> {
        let inverse = match op.action {
            Action::Copy => Inverse::Retire { published },
            Action::Update
                if self
                    .recreations
                    .contains_key(&(op.side == Side::Source, op.path.as_str())) =>
            {
                Inverse::Retire { published }
            }
            Action::Update => Inverse::Replace {
                published,
                original: prior(op)?,
                store: self.store(&op.side)?,
            },
            Action::Move => Inverse::Rename {
                published,
                from: RootRelativePath::try_from(op.from.as_deref().ok_or_else(missing)?)
                    .map_err(io::Error::other)?,
                peer_copy: match op.prior.as_deref() {
                    Some(PriorEntry::Peer {
                        alternate: Some(other),
                        ..
                    }) => {
                        Some(RootRelativePath::try_from(other.as_str()).map_err(io::Error::other)?)
                    }
                    _ => None,
                },
            },
            Action::Chmod => {
                let Some(PriorEntry::File {
                    mode: Some(previous),
                    ..
                }) = op.prior.as_deref()
                else {
                    return Err(missing());
                };
                Inverse::Mode {
                    published,
                    previous: *previous,
                }
            }
            _ => return Err(missing()),
        };
        self.write_change(op, inverse, preparing, hold)
    }
}
