//! scan: walk a root and produce a snapshot table — the first of the three stages.
//!
//! Two lanes sit behind one entry point. A backend with a retained `LocalRoot` takes the platform
//! metadata walker and rayon fast path; anything else takes the generic VFS lane. The split is
//! which primitives are available, not how far away the bytes are: an OS-mounted SMB root is local.
//!
//! Both speak the same filter contract and the same exclusion accounting, and both emit the same
//! events; the difference is only how bytes are reached.
//!
//! Content evidence is blake3, cached by `(path, size, mtime)` in `store::hashcache` so an
//! unchanged tree is not re-read. `digest` holds the sampled variant used by the fast tier.
//!
//! What the lanes may not each decide for themselves lives here rather than in either of them:
//! `model` owns the row under construction and the evidence label it becomes, `state` owns how the
//! acceleration tables are read, and `evidence_tier` owns the header's tier.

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

/// The evidence tier a scan actually ran at, from the two facts that decide it.
///
/// One mapping, three readers: both lanes stamp it into `TableHeader.evidence`, and
/// `run::evidence_label` renders the same decision for the archive check and for the peer lane's
/// `--evidence` argument. `sampled` is passed rather than read off `ScanOptions` because the
/// generic lane may have been forced down a tier by a backend that cannot do ranged reads; the
/// header has to record what ran, not what was asked for.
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
    /// Sampled evidence: files ≥4MB are not read whole but get a sampled digest (size + blake3 of 256KB at head/middle/tail);
    /// its typed observation keeps it strictly apart from a full hash. Files <4MB are hashed in full. Cloud placeholders hydrate
    /// only those three windows. Not a byte-for-byte equality proof —— the escalation rule (same digest, different mtime → full rehash) backstops it.
    pub sampled: bool,
    /// Whether to trust the (path,size,mtime) cache. **The ladder's decisive axis**:
    /// fast/balanced = true (only the changed surface is really read; the unchanged surface is cache memory);
    /// standard/paranoid = false (every file is really read this run —— "identical ✓" is measured now, not remembered).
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

/// Route a root to the right scan lane: a local (or locally-translated) root keeps the
/// platform-native local fast path; everything else runs the generic VFS lane. Both lanes speak
/// the same filter contract and the same exclusion accounting —
/// `both_lanes_produce_the_same_table_for_the_same_tree` scans one tree through both and compares
/// the tables entry for entry.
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
            // The local lane used to leave this empty, which meant a table could not say whether
            // its root was a disk on this machine or a share on another — the very fact that
            // decides where its deletions were preserved.
            snap.header.vfs = Some(vfs_note(vfs.as_ref()));
            Ok(snap)
        }
        None => scan_vfs(vfs, opt, ctx, stage),
    }
}

/// The local lane's refusal when the root itself cannot be read.
///
/// It is one sentence in one place because the alternative — returning the bare I/O error — lets an
/// unreachable root arrive at compare as an empty table, and an empty table is a mass deletion. The
/// caller's error `kind()` is preserved so a retry can still classify the failure. The generic lane
/// refuses on the same grounds through `vfs::discovery`, which cannot separate the root from any
/// other unreadable directory and so reports both with its half-table sentence.
pub(crate) fn root_unreadable_error(root: &Path, error: std::io::Error) -> std::io::Error {
    std::io::Error::new(
        error.kind(),
        format!(
            "scan of '{}' could not read the root itself: {error} — refusing to report it as an empty tree (that reads as a mass deletion on the other side)",
            root.display()
        ),
    )
}

/// A snapshot's self-description, written by both lanes so they cannot drift.
///
/// `sampled` is passed rather than read off `opt` because the generic lane may have been forced
/// down a tier by a backend that cannot do ranged reads; the note has to record what ran, not
/// what was asked for.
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
