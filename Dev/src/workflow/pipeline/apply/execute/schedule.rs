//! The worker pool and the shared state one apply run hands to its threads.
//!
//! Ops are executed in classes rather than in plan order: moves before copies before deletes,
//! and directory removals deepest-first. `compare` already emits them ranked, but the input to
//! `apply` is not trusted to have come from `compare` — a plan can arrive from a package built
//! by another machine, so the ordering is re-derived here.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

use super::super::lease::ApplyLeaseGuard;
use super::super::ApplyOptions;
use super::exec_op;
use super::ledger::record;
use crate::model::plan::Op;
use crate::model::plan::Side;
use crate::obs::progress::{PhaseProgress, RunCtx};

/// Execution environment shared by the worker threads. All counters are atomic and writers sit behind locks — a worker only borrows &Shared.
pub(in crate::pipeline::apply) struct Shared<'a> {
    pub(in crate::pipeline::apply) undo: Option<&'a dyn super::super::UndoWriter>,
    pub(in crate::pipeline::apply) retention_ms: u64,
    pub(in crate::pipeline::apply) budget: super::pacing::Budget,
    pub(in crate::pipeline::apply) published: Option<&'a Mutex<super::super::PublishedCopies>>,
    pub(in crate::pipeline::apply) opt: &'a ApplyOptions,
    pub(in crate::pipeline::apply) ctx: &'a RunCtx,
    pub(in crate::pipeline::apply) lease: &'a ApplyLeaseGuard,
    pub(in crate::pipeline::apply) source: &'a std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    pub(in crate::pipeline::apply) target: &'a std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    pub(in crate::pipeline::apply) source_local_root: Option<crate::fs::local_root::LocalRoot>,
    pub(in crate::pipeline::apply) target_local_root: Option<crate::fs::local_root::LocalRoot>,
    /// Whether the central trash store may take each side's deletions.
    ///
    /// Separate from local-capability presence: a mounted share or external disk supports the
    /// descriptor-local delta lane, but a move into another volume would copy every deleted file.
    pub(in crate::pipeline::apply) source_trash_ok: bool,
    pub(in crate::pipeline::apply) target_trash_ok: bool,
    pub(in crate::pipeline::apply) central_trash_root: Option<crate::fs::local_root::LocalRoot>,
    /// The in-root retention area for every side that cannot rename into the central store:
    /// `.syncdash/trash/<run_ms>` under that root. This includes protocol roots, mounted shares,
    /// and external local volumes.
    pub(in crate::pipeline::apply) in_root_keep_rel: String,
    pub(in crate::pipeline::apply) central_preserved: AtomicBool,
    pub(in crate::pipeline::apply) source_in_root_preserved: AtomicBool,
    pub(in crate::pipeline::apply) target_in_root_preserved: AtomicBool,
    pub(in crate::pipeline::apply) ver_source: Mutex<Option<crate::store::version::VersionWriter>>,
    pub(in crate::pipeline::apply) ver_target: Mutex<Option<crate::store::version::VersionWriter>>,
    /// Directories already ensured on each side this run (spares one round-trip per network root)
    pub(in crate::pipeline::apply) mkdir_memo: Mutex<std::collections::HashSet<(bool, String)>>,
    /// Load each pre-Apply correction table at most once, even for large batches.
    pub(in crate::pipeline::apply) source_times:
        std::sync::OnceLock<crate::store::mtimefix::MtimeCorrections>,
    pub(in crate::pipeline::apply) target_times:
        std::sync::OnceLock<crate::store::mtimefix::MtimeCorrections>,
    // Preserve rounded on-disk and intended mtimes so the next scan can reconcile them exactly.
    pub(in crate::pipeline::apply) mtime_fixes: Mutex<Vec<(bool, String, i64, i64)>>,
    pub(in crate::pipeline::apply) delta_saved: AtomicU64,
    /// Only a successful reviewed rename can supply a source and its exact clock correction.
    pub(in crate::pipeline::apply) renamed_copies: std::collections::HashMap<
        (bool, &'a str),
        std::sync::OnceLock<crate::store::mtimefix::MtimeCorrection>,
    >,
    /// A paired Update may create a fresh name only after its Move actually succeeded.
    pub(in crate::pipeline::apply) recreations:
        std::collections::HashMap<(bool, &'a str), AtomicBool>,
}

impl<'a> Shared<'a> {
    pub(super) fn record_copy(&self, op: &Op, size: u64, hash: &str) -> std::io::Result<()> {
        if let Some(copies) = self.published {
            let digest = crate::model::digest::Blake3Digest::try_from(hash)
                .map_err(std::io::Error::other)?;
            copies
                .lock()
                .unwrap()
                .insert(op.path.clone(), (size, op.mtime_ms, digest));
        }
        self.record_publication(op, Some((size, hash)))
    }

    pub(in crate::pipeline::apply) fn checkpoint(
        &self,
        pp: &PhaseProgress<'_>,
    ) -> std::io::Result<()> {
        if let Some(undo) = self.undo {
            undo.check()?;
        }
        self.lease.checkpoint(pp)
    }

    pub(in crate::pipeline::apply) fn check_before_mutation(&self) -> std::io::Result<()> {
        if let Some(undo) = self.undo {
            undo.check()?;
        }
        self.lease.check_before_mutation()
    }

    pub(in crate::pipeline::apply) fn lease_lost(&self) -> bool {
        self.lease.lost()
    }

    pub(in crate::pipeline::apply) fn exec_other(
        &self,
        side: &Side,
    ) -> (
        &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
        &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    ) {
        match side {
            Side::Target => (self.target, self.source),
            Side::Source => (self.source, self.target),
        }
    }

    pub(in crate::pipeline::apply) fn local_root_of(
        &self,
        side: &Side,
    ) -> Option<&crate::fs::local_root::LocalRoot> {
        match side {
            Side::Target => self.target_local_root.as_ref(),
            Side::Source => self.source_local_root.as_ref(),
        }
    }

    pub(in crate::pipeline::apply) fn trash_reaches(&self, side: &Side) -> bool {
        match side {
            Side::Target => self.target_trash_ok,
            Side::Source => self.source_trash_ok,
        }
    }

    pub(in crate::pipeline::apply) fn note_central_preservation(&self) {
        self.central_preserved.store(true, Ordering::Relaxed);
    }

    pub(in crate::pipeline::apply) fn note_in_root_preservation(&self, side: &Side) {
        match side {
            Side::Source => self.source_in_root_preserved.store(true, Ordering::Relaxed),
            Side::Target => self.target_in_root_preserved.store(true, Ordering::Relaxed),
        }
    }

    pub(in crate::pipeline::apply) fn central_preservation_used(&self) -> bool {
        self.central_preserved.load(Ordering::Relaxed)
    }

    pub(in crate::pipeline::apply) fn in_root_preservation_used(&self, side: &Side) -> bool {
        match side {
            Side::Source => self.source_in_root_preserved.load(Ordering::Relaxed),
            Side::Target => self.target_in_root_preserved.load(Ordering::Relaxed),
        }
    }

    /// Ensure a directory exists on `exec`, memoized per (side, rel).
    pub(in crate::pipeline::apply) fn ensure_dir(
        &self,
        side: &Side,
        exec: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
        rel: &str,
    ) -> std::io::Result<()> {
        if rel.is_empty() {
            return Ok(());
        }
        let key = (*side == Side::Source, rel.to_string());
        if self.mkdir_memo.lock().unwrap().contains(&key) {
            return Ok(());
        }
        self.check_before_mutation()?;
        exec.mkdir_all(rel)?;
        self.mkdir_memo.lock().unwrap().insert(key);
        Ok(())
    }
}

#[derive(Default)]
pub(in crate::pipeline::apply) struct Counters {
    pub(in crate::pipeline::apply) done: AtomicU64,
    pub(in crate::pipeline::apply) skipped: AtomicU64,
    pub(in crate::pipeline::apply) errors: AtomicU64,
    pub(in crate::pipeline::apply) lease_failure_recorded: AtomicBool,
}

/// Run one operation class sequentially or on owned scoped threads. Work tickets avoid range
/// imbalance, and owned threads keep a user pause from pinning Rayon workers.
pub(in crate::pipeline::apply) fn run_class(
    class: &[&Op],
    width: usize,
    sh: &Shared,
    pp: &PhaseProgress,
    acc: &Counters,
) {
    if class.is_empty() {
        return;
    }
    let width = width.clamp(1, 16).min(class.len());
    let ssh = sh.source.caps().protocol == "sftp" || sh.target.caps().protocol == "sftp";
    let small =
        |op: &Op| op.link.is_none() && op.size.is_some_and(|n| n <= crate::fs::vfs::SMALL_TRANSFER);
    let short = if ssh && width > 1 {
        class.iter().filter(|op| small(op)).count()
    } else {
        0
    };
    let width = if ssh && short == 0 {
        width.min(4)
    } else {
        width
    };
    let admission = (short > 0).then(|| super::pacing::Admission::new(width, true));
    let large = (ssh && width > 4).then(|| super::pacing::Admission::new(4, false));
    if short > 0 {
        sh.ctx.log(
            crate::model::event::LogLevel::Info,
            "apply",
            format!("SSH small-file batches: {short} items, up to {width} workers"),
        );
    }
    let next = AtomicUsize::new(0);
    let work = || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= class.len() {
                break;
            }
            let op = class[i];
            // The cooperation point between two adjacent ops (a pause spins here, a cancel exits here)
            if sh.checkpoint(pp).is_err() {
                break;
            }
            // Per-item timing: "which file slowed this sync down" in the execution ledger can only be measured here
            let window = if small(op) { &admission } else { &large };
            let permit = window.as_ref().map(|window| window.enter());
            let t_op = std::time::Instant::now();
            let res = exec_op(sh, op, pp);
            if let Some(mut permit) = permit {
                permit.ok = res.is_ok();
            }
            let bail = matches!(&res, Err(e) if crate::obs::progress::is_cancelled(e) && sh.ctx.ctl.cancelled());
            record(sh, op, res, pp, acc, t_op.elapsed().as_millis() as u64);
            if bail {
                break;
            }
        }
    };
    if width == 1 {
        work();
    } else {
        std::thread::scope(|s| {
            for _ in 0..width {
                s.spawn(work);
            }
        });
    }
}
