//! One in-memory baseline per active AutoScan generation. Persisted cursors
//! and earlier Compare results cannot seed a new generation after restart.

use std::collections::BTreeSet;
use std::io;
use std::sync::Arc;

use super::WorkCoverage;
use crate::fs::vfs::Vfs;
use crate::job::SingleTargetJob;
use crate::model::table::TableArtifact;
use crate::obs::progress::RunCtx;
use crate::pipeline::scan::vfs::incremental;
use crate::run::{resolve_root, CompareOutcome};

#[derive(Default)]
pub struct Snapshots {
    baseline: Option<Baseline>,
}

struct Baseline {
    binding: (String, String, String),
    source: TableArtifact,
    target: TableArtifact,
    pending: BTreeSet<String>,
}

pub(in crate::run) struct Update {
    pub source: TableArtifact,
    pub target: TableArtifact,
    pub paths: BTreeSet<String>,
}

fn binding(root: &Arc<dyn Vfs>) -> String {
    if let Some(local) = root.local_root() {
        let id = crate::store::localid::LocalScanStateIdentity::for_root(local.display_path());
        return blake3::hash(id.binding()).to_hex().to_string();
    }
    root.identity()
}

impl Snapshots {
    pub fn compare(
        &mut self,
        job: &SingleTargetJob,
        coverage: Option<WorkCoverage>,
        ctx: &RunCtx,
    ) -> io::Result<CompareOutcome> {
        let prior = self.baseline.take();
        let config = job.configuration();
        let source = resolve_root(&config.source)?;
        let target = resolve_root(job.target())?;
        let Some(coverage) = coverage else {
            // Polling has no cursor to reuse, so do not clone two large trees.
            return crate::run::local::compare_watched(config, &source, &target, ctx, None);
        };
        let binding = (
            crate::job::config_revision(config).map_err(io::Error::other)?,
            binding(&source),
            binding(&target),
        );
        let opt = crate::run::effective_scan_opts(config, &source, &target);
        let eligible = matches!(config.rigor.as_str(), "fast" | "balanced" | "quick")
            && (!opt.hash || opt.use_cache);
        let update = match (prior, coverage) {
            (Some(mut base), WorkCoverage::IncrementalEligible { changed_paths })
                if eligible && base.binding == binding =>
            {
                base.pending
                    .extend(changed_paths.into_iter().map(|p| p.path));
                (base.pending.len() <= crate::fs::watch::journal::MAX_PATHS
                    && !base.pending.is_empty())
                .then_some(Update {
                    source: base.source,
                    target: base.target,
                    paths: base.pending,
                })
            }
            _ => None,
        };
        let result = crate::run::local::compare_watched(config, &source, &target, ctx, update)?;
        if eligible
            && result
                .source
                .entries
                .len()
                .saturating_add(result.target.entries.len())
                <= 250_000
            && incremental::complete(&result.source)
            && incremental::complete(&result.target)
            && result.plan.ops.len() <= crate::fs::watch::journal::MAX_PATHS
        {
            let pending = result
                .plan
                .ops
                .iter()
                .flat_map(|op| std::iter::once(op.path.clone()).chain(op.from.clone()))
                .collect();
            self.baseline = Some(Baseline {
                binding,
                source: result.source.clone(),
                target: result.target.clone(),
                pending,
            });
        }
        Ok(result)
    }
}
