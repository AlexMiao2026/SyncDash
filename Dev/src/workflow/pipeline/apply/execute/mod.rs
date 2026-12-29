//! What a single op does, dispatched by action.
//!
//! Copy requires an empty destination. Update preserves a checked predecessor or recreates a
//! name after the corresponding Move succeeds. Both publish exclusively.

mod checkpoint;
mod delta;
mod destination;
mod directory;
mod file_transaction;
mod ledger;
mod operations;
pub(super) mod pacing;
pub(super) mod preservation;
mod recording;
pub(super) mod schedule;

use self::directory::{try_delete_dir_vfs, DirOutcome};
use self::preservation::preserve;
use self::schedule::Shared;
use crate::model::plan::{Action, Op};
use crate::obs::progress::PhaseProgress;

/// Above this size, skip the in-memory delta path instead of retaining several GiB in memory.
const DELTA_MEM_CAP: u64 = 1024 * 1024 * 1024;

/// Execute a single op through the VFS pair. Cancel/pause are honored at chunk boundaries via
/// `Shared::checkpoint`; staged-write Drop contracts keep interrupted work unpublished.
pub(super) fn exec_op(sh: &Shared, op: &Op, pp: &PhaseProgress) -> std::io::Result<()> {
    sh.checkpoint(pp)?;
    let measured = sh.complete_evidence(op, pp)?;
    let op = measured.as_ref().unwrap_or(op);
    let (exec, _) = sh.exec_other(&op.side);
    match op.action {
        Action::Copy | Action::Update => {
            if sh
                .renamed_copies
                .get(&(op.side == crate::model::plan::Side::Target, op.other_path()))
                .is_some_and(|done| done.get().is_none())
            {
                return Err(std::io::Error::other(
                    "The reviewed conflict copy was not created. Compare again.",
                ));
            }
            operations::copy_file::execute(sh, op, pp)
        }
        Action::Chmod => {
            let mode = op.mode.ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "chmod op without mode")
            })?;
            if exec.caps().unix_mode != crate::fs::vfs::Support::Yes {
                return Ok(());
            }
            let mut recorded = None;
            if op.prior.is_some() {
                let before = destination::predecessor(sh, exec.as_ref(), op)?
                    .ok_or_else(|| std::io::Error::other("missing chmod predecessor"))?;
                destination::check_prior(sh, exec.as_ref(), op, &before, false, None, pp)?;
                if sh.undo.is_some() {
                    let mut measured = op.clone();
                    let Some(crate::model::plan::PriorEntry::File { mode, .. }) =
                        measured.prior.as_deref_mut()
                    else {
                        return Err(std::io::Error::other("Missing file evidence for chmod"));
                    };
                    *mode = Some(before.mode.ok_or_else(|| {
                        std::io::Error::other("Cannot record previous permissions")
                    })?);
                    recorded = Some(measured);
                }
            } else if sh.undo.is_some() {
                return Err(std::io::Error::other("Missing chmod evidence"));
            }
            sh.check_before_mutation()?;
            sh.prepare_publication(recorded.as_ref().unwrap_or(op), None, None)?;
            sh.check_before_mutation()?;
            exec.set_mode(&op.path, mode)?;
            sh.record_publication(recorded.as_ref().unwrap_or(op), None)
        }
        Action::Move => {
            operations::move_file::execute(sh, op, pp)?;
            if let Some(completed) = sh.renamed_copies.get(&(
                op.side == crate::model::plan::Side::Source,
                op.path.as_str(),
            )) {
                let meta = exec.stat(&op.path)?.ok_or_else(|| {
                    std::io::Error::other("The conflict copy disappeared after rename.")
                })?;
                let correction = destination::rename_correction(sh, op, meta.mtime_ms)?;
                if correction.ondisk_ms != correction.intended_ms {
                    sh.mtime_fixes.lock().unwrap().push((
                        op.side == crate::model::plan::Side::Source,
                        op.path.clone(),
                        correction.ondisk_ms,
                        correction.intended_ms,
                    ));
                }
                completed
                    .set(correction)
                    .map_err(|_| std::io::Error::other("Duplicate conflict rename."))?;
            }
            if let Some(from) = op.from.as_deref() {
                if let Some(completed) = sh
                    .recreations
                    .get(&(op.side == crate::model::plan::Side::Source, from))
                {
                    completed.store(true, std::sync::atomic::Ordering::Release);
                }
            }
            sh.record_publication(op, None)
        }
        Action::Delete => {
            if let Some(before) = destination::check_delete(sh, exec.as_ref(), op, pp)? {
                sh.record_removed(op, Some(&before), true)?;
                preserve(sh, op, exec, "deleted", None, None, pp)?;
                sh.record_removed(op, Some(&before), false)?;
            }
            Ok(())
        }
        Action::DeleteDir => {
            if sh.undo.is_some() && exec.stat(&op.path)?.is_some() {
                sh.record_removed(op, None, true)?;
            }
            match try_delete_dir_vfs(exec, &op.path, sh.opt.filter.as_ref(), || {
                sh.check_before_mutation()
            }) {
                DirOutcome::Removed => sh.record_removed(op, None,false),
                DirOutcome::Absent => Ok(()),
                DirOutcome::NotEmpty { sample } => Err(std::io::Error::new(
                    std::io::ErrorKind::DirectoryNotEmpty,
                    format!(
                        "directory not empty, kept: {} (protected by filters or unknown to the plan). \
                         Add them to `deletable` in the job to have them removed with the directory.",
                        sample.join(", ")
                    ),
                )),
                DirOutcome::Failed(error) => Err(error),
            }
        }
        Action::Conflict | Action::Note => Ok(()),
    }
}
