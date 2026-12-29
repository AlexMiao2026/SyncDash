//! apply: execute a plan — the last of the three stages, and the only one that writes.
//!
//! Everything here is arranged around one rule: an interruption at any moment must leave the
//! target either as it was or as the plan intended, never half way. Writes stage into a temp name
//! and land by rename, both roots are locked for the duration, and what is overwritten or deleted
//! is preserved first.
//!
//! Ops run in five classes, deepest-first for directory removal, because the order the plan
//! arrives in is not trusted — see `execute::schedule`.
//!
mod coordination;
mod execute;
mod lease;
pub mod recovery;
mod reporting;
mod validation;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use crate::model::plan::Op;
use crate::obs::progress::{ApplyOutcome, RunCtx};

pub struct ApplyOptions {
    pub dry_run: bool,
    pub trash: Option<PathBuf>,
    pub verbose: bool,
    /// paranoid rigor tier: after a copy/update, re-read the destination and verify blake3 (same as FFS "verify copied files")
    pub verify: bool,
    /// Versioning (optional): deleted/overwritten files go into each root's .version_syncDash/ instead of the local trash
    pub versioning: bool,
    /// Whether to fsync the temp file before the rename. Default true; can be turned off if it feels slow over SMB (at your own risk)
    pub fsync: bool,
    /// Used on directory deletion to decide "may the leftovers inside be removed along with it" (syncthing's `(?d)`)
    pub filter: Option<crate::pipeline::filter::PathFilter>,
    /// Reuse matching blocks for local and block-enabled SSH regular-file updates.
    pub delta: bool,
    /// Parallel width of the Copy/Update phase (1 = sequential). Default 4: over SMB, 2-4 streams basically
    /// saturate the uplink, and going wider only worsens queueing on the far end. Clamped to 1..=16.
    pub parallel: usize,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        ApplyOptions {
            dry_run: true,
            trash: None,
            verbose: false,
            verify: false,
            versioning: false,
            fsync: true,
            filter: None,
            delta: false,
            parallel: 4,
        }
    }
}

pub fn apply(
    ops: &[Op],
    source_root: &Path,
    target_root: &Path,
    opt: &ApplyOptions,
) -> (u64, u64, u64) {
    apply_with(ops, source_root, target_root, opt, &RunCtx::null()).into_tuple()
}

/// Apply to two local paths through the same VFS transaction engine used by every backend.
pub fn apply_with(
    ops: &[Op],
    source_root: &Path,
    target_root: &Path,
    opt: &ApplyOptions,
    ctx: &RunCtx,
) -> ApplyOutcome {
    let sv: std::sync::Arc<dyn crate::fs::vfs::Vfs> =
        match crate::fs::vfs::local::LocalVfs::open(source_root.to_path_buf()) {
            Ok(root) => std::sync::Arc::new(root),
            Err(error) => {
                crate::log_error!("apply", "cannot open source root: {error}");
                return ApplyOutcome {
                    done: 0,
                    skipped: ops.len() as u64,
                    errors: 1,
                    bytes_copied: 0,
                    cancelled: false,
                };
            }
        };
    let tv: std::sync::Arc<dyn crate::fs::vfs::Vfs> =
        match crate::fs::vfs::local::LocalVfs::open(target_root.to_path_buf()) {
            Ok(root) => std::sync::Arc::new(root),
            Err(error) => {
                crate::log_error!("apply", "cannot open target root: {error}");
                return ApplyOutcome {
                    done: 0,
                    skipped: ops.len() as u64,
                    errors: 1,
                    bytes_copied: 0,
                    cancelled: false,
                };
            }
        };
    apply_vfs(ops, &sv, &tv, opt, ctx)
}

/// The Copy/Update lane's parallel width.
///
/// `pref` is what the job asked for, but a copy holds a stream open on **both** roots at once, so
/// the narrower backend governs. This is not tuning: for a backend that means its limit, exceeding
/// it is not slower, it is an error. FTP has one control connection, so a second concurrent
/// transfer fails outright with "Data connection is already open" and that file never lands — a
/// four-wide default silently reduced every `ftp://` run to one file copied and the rest errored.
///
/// The `Vfs` trait has always documented this clamp ("pool width, scan hash width, apply copy width
/// all clamp to it"); the scan lane honoured it and this one did not.
pub fn copy_width(
    pref: usize,
    src: &crate::fs::vfs::VfsCaps,
    tgt: &crate::fs::vfs::VfsCaps,
    has_dup: bool,
) -> usize {
    if has_dup {
        return 1;
    }
    pref.min(src.max_parallel_streams.min(tgt.max_parallel_streams))
        .max(1)
}

/// Execute the validated mutation schedule over any backend pair.
pub fn apply_vfs(
    ops: &[Op],
    source: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    target: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    options: &ApplyOptions,
    context: &RunCtx,
) -> ApplyOutcome {
    coordination::execute(ops, source, target, options, context, Default::default())
}

/// Only committed copies from this invocation contribute a full digest to
/// archive refresh. Partial, rejected and unselected rows cannot seed history.
pub(crate) type PublishedCopies =
    std::collections::HashMap<String, (u64, Option<i64>, crate::model::digest::Blake3Digest)>;

/// Shared agreement must be fenced by the same leases as the file operations.
/// The run layer owns the archive format and supplies both checks.
pub(crate) trait LeasedHistory {
    fn before(
        &mut self,
        generations: [u64; 2],
        verify: &dyn Fn() -> std::io::Result<()>,
    ) -> std::io::Result<()>;
    fn publish(
        &mut self,
        copies: &PublishedCopies,
        verify: &dyn Fn() -> std::io::Result<()>,
    ) -> std::io::Result<()>;
}

/// A maintenance grant covers only the reviewed metadata operation. Use the
/// normal crashed-owner recovery rules without starting a transfer or watcher.
pub(crate) fn with_history_leases<T>(
    source: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    target: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    action: impl FnOnce([u64; 2], &dyn Fn() -> std::io::Result<()>) -> std::io::Result<T>,
) -> std::io::Result<T> {
    use crate::fs::lock::RootLock;
    let store = lease::recovery_store(source.as_ref(), target.as_ref())?;
    let mut first = RootLock::acquire_for_apply(source, store.as_ref())?;
    let mut second = match RootLock::acquire_for_apply(target, store.as_ref()) {
        Ok(lock) => lock,
        Err(error) => {
            first.finish()?;
            return Err(error);
        }
    };
    let check = || {
        if !first.verify_lease_identity() || !second.verify_lease_identity() {
            return Err(std::io::Error::other(
                "History maintenance lost a folder lease",
            ));
        }
        Ok(())
    };
    let result = check().and_then(|_| action([first.generation(), second.generation()], &check));
    let release = first.finish();
    second.finish()?;
    release?;
    result
}

pub(crate) trait UndoWriter: Sync {
    fn begin(&self, scheduled: bool) -> std::io::Result<()>;
    fn check(&self) -> std::io::Result<()>;
    fn prepare(
        &self,
        change: crate::model::undo::Change,
        hold: Option<&str>,
    ) -> std::io::Result<()>;
    fn pending(&self) -> bool;
    fn record(&self, change: crate::model::undo::Change) -> std::io::Result<()>;
    fn save(&self, verify: &dyn Fn() -> std::io::Result<()>) -> std::io::Result<()>;
}

#[derive(Default)]
struct Evidence<'a, 'b, 'c> {
    copies: Option<&'a std::sync::Mutex<PublishedCopies>>,
    history: Option<&'b mut dyn LeasedHistory>,
    undo: Option<&'c dyn UndoWriter>,
}

pub(crate) fn apply_for_job(
    ops: &[Op],
    source: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    target: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    options: &ApplyOptions,
    context: &RunCtx,
    history: Option<&mut dyn LeasedHistory>,
    undo: Option<&dyn UndoWriter>,
) -> (ApplyOutcome, PublishedCopies) {
    let copies = std::sync::Mutex::new(PublishedCopies::new());
    let outcome = coordination::execute(
        ops,
        source,
        target,
        options,
        context,
        Evidence {
            copies: Some(&copies),
            history,
            undo,
        },
    );
    (outcome, copies.into_inner().unwrap())
}
