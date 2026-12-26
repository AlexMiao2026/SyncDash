//! Destination checks before preservation. Copy and a post-Move recreation never have a
//! predecessor to preserve, so the final exclusive publish alone decides whether they land.

use std::io;
use std::sync::atomic::Ordering;

use super::file_transaction::evidence_hash;
use super::schedule::Shared;
use crate::fs::vfs::{VMeta, Vfs, VfsEntryKind};
use crate::model::plan::{Action, Op, Side};
use crate::obs::progress::PhaseProgress;

fn changed(op: &Op) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "destination changed after Compare, run Compare again: {}",
            op.path
        ),
    )
}

pub(super) fn predecessor(sh: &Shared<'_>, exec: &dyn Vfs, op: &Op) -> io::Result<Option<VMeta>> {
    if op.action == Action::Copy {
        return Ok(None);
    }
    if let Some(completed) = sh
        .recreations
        .get(&(op.side == Side::Source, op.path.as_str()))
    {
        return if completed.load(Ordering::Acquire) {
            Ok(None)
        } else {
            Err(io::Error::other(format!(
                "cannot recreate '{}' because the corresponding move failed",
                op.path
            )))
        };
    }
    let prior = exec.stat(&op.path)?.ok_or_else(|| changed(op))?;
    let expected = if op.link.is_some() {
        VfsEntryKind::Symlink
    } else {
        VfsEntryKind::File
    };
    if prior.kind != expected {
        return Err(changed(op));
    }
    Ok(Some(prior))
}

pub(super) fn same_entry(before: &VMeta, after: &VMeta) -> bool {
    before.kind == after.kind
        && before.size == after.size
        && before.mtime_ms == after.mtime_ms
        && before.mode == after.mode
        && before.file_id == after.file_id
        && before.link == after.link
}

pub(super) fn recheck(exec: &dyn Vfs, op: &Op, before: &VMeta) -> io::Result<()> {
    let after = exec.stat(&op.path)?.ok_or_else(|| changed(op))?;
    if !same_entry(before, &after) {
        return Err(changed(op));
    }
    Ok(())
}

/// SFTP exposes whole seconds and no file ID. A same-size edit during a disconnect can
/// match every metadata field, so a resumed Update also needs the original file digest.
pub(super) fn recheck_resumed_update(
    sh: &Shared<'_>,
    exec: &dyn Vfs,
    op: &Op,
    before: &VMeta,
    digest: Option<&str>,
    pp: &PhaseProgress<'_>,
) -> io::Result<()> {
    let expected = digest.ok_or_else(|| changed(op))?;
    recheck(exec, op, before)?;
    if evidence_hash(sh, exec, &op.path, before.size, false, pp)? != expected {
        return Err(changed(op));
    }
    recheck(exec, op, before)
}

pub(super) fn check_delete(
    sh: &Shared<'_>,
    exec: &dyn Vfs,
    op: &Op,
    pp: &PhaseProgress<'_>,
) -> io::Result<bool> {
    let Some(before) = exec.stat(&op.path)? else {
        return Ok(false);
    };
    if let Some(link) = &op.link {
        if before.kind != VfsEntryKind::Symlink || exec.read_link(&op.path)? != *link {
            return Err(changed(op));
        }
    } else {
        if before.kind != VfsEntryKind::File || op.size.is_some_and(|size| size != before.size) {
            return Err(changed(op));
        }
        if let Some(expected) = &op.hash {
            let hash = evidence_hash(
                sh,
                exec,
                &op.path,
                before.size,
                crate::model::digest::is_sampled_digest(expected),
                pp,
            )?;
            if hash != *expected {
                return Err(changed(op));
            }
        }
    }
    recheck(exec, op, &before)?;
    Ok(true)
}
