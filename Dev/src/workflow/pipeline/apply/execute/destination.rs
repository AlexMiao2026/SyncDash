//! Destination checks before preservation. Copy and a post-Move recreation never have a
//! predecessor to preserve, so the final exclusive publish alone decides whether they land.

use std::io;
use std::sync::atomic::Ordering;

use super::file_transaction::evidence_hash;
use super::schedule::Shared;
use crate::fs::vfs::{VMeta, Vfs, VfsEntryKind};
use crate::model::plan::{Action, Op, PriorEntry, Side};
use crate::obs::progress::PhaseProgress;

fn planned_mtime_matches(
    sh: &Shared<'_>,
    side: &Side,
    path: &str,
    intended: Option<i64>,
    raw_ms: i64,
) -> bool {
    let Some(planned_ms) = intended else {
        return true;
    };
    if planned_ms == raw_ms {
        return true;
    }
    // Compare reports corrected times for rounded filesystems. Accept only the exact
    // recorded correction, never a general tolerance window after a disconnect.
    let corrections = match side {
        Side::Source => &sh.source_times,
        Side::Target => &sh.target_times,
    }
    .get_or_init(|| {
        let (source, _) = sh.exec_other(side);
        if let Some(root) = source.local_root() {
            let identity =
                crate::store::localid::LocalScanStateIdentity::for_root(root.display_path());
            crate::store::mtimefix::load_local(&identity)
        } else {
            crate::store::mtimefix::load_by_key(&source.identity())
        }
    });
    corrections
        .get(path)
        .is_some_and(|entry| entry.ondisk_ms == raw_ms && entry.intended_ms == planned_ms)
}

pub(super) fn rename_correction(
    sh: &Shared<'_>,
    op: &Op,
    raw_ms: i64,
) -> io::Result<crate::store::mtimefix::MtimeCorrection> {
    let intended_ms = op.mtime_ms.ok_or_else(|| changed(op))?;
    let original = op.from.as_deref().ok_or_else(|| changed(op))?;
    if !planned_mtime_matches(sh, &op.side, original, Some(intended_ms), raw_ms) {
        return Err(changed(op));
    }
    Ok(crate::store::mtimefix::MtimeCorrection {
        ondisk_ms: raw_ms,
        intended_ms,
    })
}

pub(super) fn planned_source_mtime_matches(sh: &Shared<'_>, op: &Op, raw_ms: i64) -> bool {
    // The new pathname has no persistent correction until Apply finishes. Trust only
    // the pair verified against the old name by this Apply's successful rename.
    if let Some(moved) = sh
        .renamed_copies
        .get(&(op.side == Side::Target, op.other_path()))
    {
        return moved.get().is_some_and(|entry| {
            entry.ondisk_ms == raw_ms && Some(entry.intended_ms) == op.mtime_ms
        });
    }
    let origin = match op.side {
        Side::Target => Side::Source,
        Side::Source => Side::Target,
    };
    planned_mtime_matches(sh, &origin, op.other_path(), op.mtime_ms, raw_ms)
}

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

/// Reject post-Compare changes *before* writing a stage. Keep the full digest
/// for the last check, even if no disconnect occurs and metadata stays equal.
pub(super) fn check_prior(
    sh: &Shared<'_>,
    exec: &dyn Vfs,
    op: &Op,
    before: &VMeta,
    resumable: bool,
    indexed: Option<&crate::model::digest::Blake3Digest>,
    pp: &PhaseProgress<'_>,
) -> io::Result<Option<String>> {
    let expected = match op.prior.as_deref() {
        Some(PriorEntry::Symlink { link }) => {
            if before.kind != VfsEntryKind::Symlink || exec.read_link(&op.path)? != *link {
                return Err(changed(op));
            }
            recheck(exec, op, before)?;
            return Ok(None);
        }
        Some(PriorEntry::File {
            size,
            mtime_ms,
            mode,
            file_id,
            hash,
        }) => {
            if before.kind != VfsEntryKind::File
                || before.size != *size
                || (mode.is_some() && before.mode != *mode)
                || (file_id.is_some() && before.file_id != *file_id)
                || !planned_mtime_matches(sh, &op.side, &op.path, Some(*mtime_ms), before.mtime_ms)
            {
                return Err(changed(op));
            }
            hash.as_deref()
        }
        Some(PriorEntry::Peer { .. }) => return Err(changed(op)),
        None if !resumable || before.kind != VfsEntryKind::File => {
            recheck(exec, op, before)?;
            return Ok(None);
        }
        None => None,
    };
    let sampled = expected.is_some_and(crate::model::digest::is_sampled_digest);
    let hash = match indexed {
        Some(hash) if !sampled => hash.as_str().to_owned(),
        _ => evidence_hash(sh, exec, &op.path, before.size, sampled, pp)?,
    };
    if expected.is_some_and(|expected| expected != hash) {
        return Err(changed(op));
    }
    let full = if sampled {
        evidence_hash(sh, exec, &op.path, before.size, false, pp)?
    } else {
        hash
    };
    recheck(exec, op, before)?;
    Ok(Some(full))
}

pub(super) fn recheck_update(
    sh: &Shared<'_>,
    exec: &dyn Vfs,
    op: &Op,
    before: &VMeta,
    digest: Option<&str>,
    pp: &PhaseProgress<'_>,
) -> io::Result<()> {
    let Some(expected) = digest else {
        return recheck(exec, op, before);
    };
    recheck(exec, op, before)?;
    if evidence_hash(sh, exec, &op.path, before.size, false, pp)? != expected {
        return Err(changed(op));
    }
    recheck(exec, op, before)
}

pub(super) fn check_peer(sh: &Shared<'_>, op: &Op, pp: &PhaseProgress<'_>) -> io::Result<()> {
    let Some(PriorEntry::Peer {
        path,
        alternate,
        hash,
        size,
    }) = op.prior.as_deref()
    else {
        return Ok(());
    };
    let (_, peer) = sh.exec_other(&op.side);
    let stale = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("The other version of '{path}' changed after review. Run Compare again."),
        )
    };
    if let Some(alt) = alternate {
        if peer.stat(alt)?.is_some() {
            return Err(stale());
        }
    }
    match (peer.stat(path)?, hash, size) {
        (None, None, None) => Ok(()),
        (Some(before), Some(expected), Some(size))
            if before.kind == VfsEntryKind::File && before.size == *size =>
        {
            if evidence_hash(sh, peer.as_ref(), path, *size, false, pp)? != *expected
                || !peer
                    .stat(path)?
                    .is_some_and(|after| same_entry(&before, &after))
            {
                return Err(stale());
            }
            Ok(())
        }
        _ => Err(stale()),
    }
}

pub(super) fn check_delete(
    sh: &Shared<'_>,
    exec: &dyn Vfs,
    op: &Op,
    pp: &PhaseProgress<'_>,
) -> io::Result<Option<VMeta>> {
    let Some(before) = exec.stat(&op.path)? else {
        return Ok(None);
    };
    if let Some(link) = &op.link {
        if before.kind != VfsEntryKind::Symlink || exec.read_link(&op.path)? != *link {
            return Err(changed(op));
        }
    } else {
        // A desktop reversal can turn a metadata-only Copy into a removal.
        // Its measured timestamp must still describe the surviving file.
        if before.kind != VfsEntryKind::File
            || (sh.undo.is_some()
                && !op
                    .hash
                    .as_deref()
                    .is_some_and(crate::model::digest::is_blake3_hex))
            || op.size.is_some_and(|size| size != before.size)
            || !planned_mtime_matches(sh, &op.side, &op.path, op.mtime_ms, before.mtime_ms)
        {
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
    check_peer(sh, op, pp)?;
    recheck(exec, op, &before)?;
    Ok(Some(before))
}
