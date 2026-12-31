//! A retained `LocalRoot` selects platform traversal and Rayon even for OS-mounted shares. Other
//! roots stream through the VFS. Both lanes share filters, exclusion counts, events and `(path,
//! size, mtime)` hash-cache rules. `model` classifies observations, `state` interprets cached data
//! and `evidence_tier` labels snapshots.

pub mod digest;
pub mod local;
mod metrics;
mod model;
pub mod ssh_blocks;
mod state;
pub mod vfs;

use std::path::Path;

use crate::model::table::{TableArtifact, TableEvidence};

use local::scan_local_root_impl;
use metrics::ScanMetrics;
use vfs::scan_vfs;

/// Use the actual tier for snapshot headers, archives and peer `--evidence`. Backends without
/// ranges force full reads despite a sampling request.
pub fn evidence_tier(hash: bool, sampled: bool) -> TableEvidence {
    if !hash {
        TableEvidence::None
    } else if sampled {
        TableEvidence::Sampled
    } else {
        TableEvidence::Full
    }
}

/// A refresh keeps a single progress phase for the desktop while attributing
/// metrics and unreadable paths to the folder that actually produced them.
#[derive(Clone)]
pub enum ScanStage {
    Source,
    Target,
    Refresh(crate::model::plan::Side),
}

impl ScanStage {
    fn phase(&self) -> crate::model::event::Phase {
        use crate::model::event::Phase;
        match self {
            Self::Source => Phase::ScanSource,
            Self::Target => Phase::ScanTarget,
            Self::Refresh(_) => Phase::Refresh,
        }
    }

    fn side(&self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Target => "target",
            Self::Refresh(side) => side.as_str(),
        }
    }
}

fn scan_local_path(
    root_path: &Path,
    options: &ScanOptions,
    progress: Option<ProgressFn<'_>>,
    context: Option<(&crate::obs::progress::RunCtx, ScanStage)>,
) -> std::io::Result<TableArtifact> {
    use crate::fs::vfs::Vfs;
    let local = crate::fs::vfs::local::LocalVfs::open(root_path.to_path_buf())
        .map_err(|error| root_unreadable_error(root_path, std::io::Error::from(error)))?;
    scan_local_root_impl(
        local.local_root(),
        options,
        progress,
        context,
        local.caps().max_parallel_streams,
    )
}

pub struct ScanOptions {
    pub hash: bool,
    /// For files ≥4 MiB, hash size plus three 256 KiB windows at head, midpoint and tail. Smaller
    /// files use full hashes. Sampling limits placeholder reads but cannot prove equality.
    /// Escalation can rehash matching samples with divergent mtimes.
    pub sampled: bool,
    /// Fast and balanced reuse `(path, size, mtime)` digests. Standard and paranoid read fresh
    /// content.
    pub use_cache: bool,
    /// symlinks="direct": record the link itself (its target string); otherwise symlinks are ignored
    pub symlinks_direct: bool,
    /// Filter with FFS semantics (see filter.rs); the default exclusions are built in
    pub filter: crate::pipeline::filter::PathFilter,
}

/// Legacy CLI scan progress. `complete` is the only 100% boundary; byte totals alone cannot express
/// cached or zero-byte files that are still moving through the worker queue.
#[derive(Clone, Copy, Debug)]
pub struct ScanProgress {
    /// "walk" (metadata traversal) | "hash" (parallel hashing)
    pub phase: &'static str,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub mib_per_s: f64,
    pub complete: bool,
}

pub type ProgressFn<'a> = &'a (dyn Fn(ScanProgress) + Sync);

pub fn scan(root: &Path, opt: &ScanOptions) -> std::io::Result<TableArtifact> {
    scan_local_path(root, opt, None, None)
}

pub fn scan_with_progress(
    root: &Path,
    opt: &ScanOptions,
    progress: Option<ProgressFn<'_>>,
) -> std::io::Result<TableArtifact> {
    scan_local_path(root, opt, progress, None)
}

/// Scan with cooperative run control and progress events.
pub fn scan_ctx(
    root: &Path,
    opt: &ScanOptions,
    ctx: &crate::obs::progress::RunCtx,
    stage: ScanStage,
) -> std::io::Result<TableArtifact> {
    scan_local_path(root, opt, None, Some((ctx, stage)))
}

/// Select the native walker when a local handle exists. Both lanes must produce equivalent tables
/// and exclusion counts.
pub fn scan_root(
    vfs: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    opt: &ScanOptions,
    ctx: &crate::obs::progress::RunCtx,
    stage: ScanStage,
) -> std::io::Result<TableArtifact> {
    match vfs.local_root() {
        Some(root) => {
            let mut snap = scan_local_root_impl(
                root,
                opt,
                None,
                Some((ctx, stage)),
                vfs.caps().max_parallel_streams,
            )?;
            // Mounted shares can use the local walker but need a different preservation
            // destination.
            snap.header.vfs = Some(vfs_note(vfs.as_ref()));
            Ok(snap)
        }
        None => scan_vfs(vfs, opt, ctx, stage),
    }
}

/// An unreadable root must never yield an empty table because mirror would delete the other tree.
/// Preserve the error kind for retries.
pub(crate) fn root_unreadable_error(root: &Path, error: std::io::Error) -> std::io::Error {
    std::io::Error::new(
        error.kind(),
        format!(
            "scan of '{}' could not read the root itself: {error} — refusing to report it as an empty tree (that reads as a mass deletion on the other side)",
            root.display()
        ),
    )
}

/// Both scan lanes record the backend's observed capabilities.
pub(crate) fn vfs_note(vfs: &dyn crate::fs::vfs::Vfs) -> crate::model::table::VfsNote {
    let caps = vfs.caps();
    crate::model::table::VfsNote {
        protocol: caps.protocol.to_string(),
        display_root: vfs.display(),
        mtime_precision_ms: caps.mtime_precision_ms,
        medium: match caps.medium {
            crate::fs::vfs::Medium::FixedDisk => crate::model::table::ObservedMedium::FixedDisk,
            crate::fs::vfs::Medium::RemovableDisk => {
                crate::model::table::ObservedMedium::RemovableDisk
            }
            crate::fs::vfs::Medium::NetworkShare => {
                crate::model::table::ObservedMedium::NetworkShare
            }
            crate::fs::vfs::Medium::Unknown => crate::model::table::ObservedMedium::Unknown,
        },
        name_rules: match caps.name_rules {
            crate::fs::vfs::NameRules::Windows => crate::model::table::ObservedNameRules::Windows,
            crate::fs::vfs::NameRules::Posix => crate::model::table::ObservedNameRules::Posix,
            crate::fs::vfs::NameRules::Unknown => crate::model::table::ObservedNameRules::Unknown,
        },
        degraded: Vec::new(),
    }
}

#[cfg(test)]
mod tests;
