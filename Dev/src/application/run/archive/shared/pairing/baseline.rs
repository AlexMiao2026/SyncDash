//! A baseline grant contains no executable rows. Check once before acquiring
//! either lease, then authenticate a fresh full scan before publishing.

use super::super::{apply, fingerprint, invalid, Pair, Transaction};
use crate::job::SingleTargetJob;
use crate::model::{
    plan::{Plan, Side},
    table::{TableArtifact, TableEvidence},
};
use crate::obs::progress::RunCtx;
use crate::pipeline::{apply::LeasedHistory, guard};
use std::io;

#[derive(serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct BaselinePreview {
    pub approval: String,
    #[ts(type = "number")]
    pub files: usize,
    #[ts(type = "number")]
    pub excluded: u64,
    #[ts(type = "number")]
    pub bytes: u64,
}

pub(in crate::run::archive::shared) fn signature(
    left: &TableArtifact,
    right: &TableArtifact,
) -> io::Result<String> {
    let mut digest = blake3::Hasher::new();
    for table in [left, right] {
        let h = &table.header;
        if h.evidence != TableEvidence::Full
            || !crate::pipeline::scan::vfs::incremental::complete(table)
        {
            return Err(invalid("Baseline requires two complete full-content scans"));
        }
        digest.update(&table.header.entry_count.to_le_bytes());
        for entry in &table.entries {
            serde_json::to_writer(&mut digest, entry)?;
        }
    }
    Ok(digest.finalize().to_hex().to_string())
}

fn review(pair: Pair<'_>) -> io::Result<(BaselinePreview, Plan, String)> {
    if !pair.job.shared_history {
        return Err(invalid("Enable shared history on a two-way job first"));
    }
    for (side, root) in [(Side::Source, pair.source), (Side::Target, pair.target)] {
        if let Some(reason) = guard::roots::write_blocker(side, root.as_ref(), &[], true, true) {
            return Err(io::Error::other(reason));
        }
        root.check_helper()?;
    }
    let result =
        crate::run::local::compare_resolved(pair.job, pair.source, pair.target, &RunCtx::null())?;
    let revision = result
        .plan
        .header
        .shared_history
        .as_ref()
        .ok_or_else(|| invalid("Missing shared history revision"))?;
    if revision.head.is_some() || revision.repair.is_some() {
        return Err(invalid(
            "Shared history already exists. Read History or review a repair in Storage",
        ));
    }
    if !result.plan.ops.is_empty()
        || result.plan.header.op_count != 0
        || result.plan.header.conflict_count != 0
    {
        return Err(invalid(
            "The folders differ. Review Compare before establishing shared history",
        ));
    }
    let evidence = signature(&result.source, &result.target)?;
    let approval = fingerprint(&("baseline-v1", pair.job, revision, &evidence))?;
    let mut files = 0;
    let mut bytes = 0u64;
    for file in result.source.entries.iter().filter_map(|e| e.as_file()) {
        files += 1;
        bytes = bytes
            .checked_add(file.size)
            .filter(|n| *n <= 9_007_199_254_740_991)
            .ok_or_else(|| invalid("Baseline exceeds the display limit"))?;
    }
    let excluded = result.plan.header.source_excluded + result.plan.header.target_excluded;
    Ok((
        BaselinePreview {
            approval,
            files,
            bytes,
            excluded,
        },
        result.plan,
        evidence,
    ))
}

pub fn preview(job: &SingleTargetJob) -> io::Result<BaselinePreview> {
    crate::run::roots::with_pair(job, |pair| Ok(review(pair)?.0))
}

pub fn apply(job: &SingleTargetJob, approval: &str) -> io::Result<()> {
    crate::run::roots::with_pair(job, |pair| {
        let (preview, plan, signature) = review(pair)?;
        if preview.approval != approval {
            return Err(invalid(
                "Baseline preview changed. Review both folders again",
            ));
        }
        apply::with_history_leases(pair.source, pair.target, |generations, verify| {
            let ctx = RunCtx::null();
            let mut tx = Transaction::new(pair, &plan, &ctx);
            tx.baseline = Some(signature);
            tx.before(generations, verify)?;
            tx.publish(&Default::default(), verify)
        })
    })
}
