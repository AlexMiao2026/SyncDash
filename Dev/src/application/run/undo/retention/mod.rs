//! Recovery storage has its own grant. Shared agreement snapshots, successful
//! Compare evidence and active transfer checkpoints are outside this policy.

mod files;
mod grant;
mod inventory;
pub mod repair;
#[cfg(test)]
mod tests;
mod ticket;

use super::{
    catalog::{self, Scope},
    content, fingerprint, invalid, Pair, Side,
};
use crate::foundation::time::now_ms;
use crate::job::SingleTargetJob;
use crate::obs::progress::RunCtx;
use crate::pipeline::{apply, guard};
use inventory::Batch;
use std::io;

const DAY: u64 = 86_400_000;
const MAX_BYTES: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct CleanupPolicy {
    pub days: u32,
    pub max_mib: u32,
    pub keep_latest: u32,
    pub automatic: bool,
}

impl CleanupPolicy {
    fn validate(&self) -> io::Result<()> {
        if self.keep_latest == 0
            || self.keep_latest > 100_000
            || self.days > 36_500
            || (self.days == 0 && self.max_mib == 0)
        {
            return Err(invalid(
                "Keep at least one run and set an age or storage limit.",
            ));
        }
        Ok(())
    }

    fn eligible(&self, time: u64, now: u64, remaining: u64) -> bool {
        time <= now
            && ((self.days > 0 && now - time >= u64::from(self.days) * DAY)
                || (self.max_mib > 0 && remaining > u64::from(self.max_mib) * 1024 * 1024))
    }
}

#[derive(Default, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct CleanupPreview {
    pub approval: String,
    #[ts(type = "number")]
    pub managed_bytes: u64,
    #[ts(type = "number")]
    pub reclaim_bytes: u64,
    #[ts(type = "number")]
    pub undo_runs: usize,
    #[ts(type = "number")]
    pub trash_files: usize,
    #[ts(type = "number")]
    pub versions: usize,
    #[ts(type = "number")]
    pub stages: usize,
    #[ts(type = "number")]
    pub protected: usize,
    pub limit_reached: bool,
    pub examples: Vec<String>,
}

struct Review {
    preview: CleanupPreview,
    batches: Vec<Batch>,
}

fn select(
    policy: CleanupPolicy,
    batches: Vec<Batch>,
    now: u64,
    mut preview: CleanupPreview,
    check: impl Fn(&Batch) -> io::Result<()>,
) -> io::Result<Review> {
    policy.validate()?;
    for batch in &batches {
        preview.managed_bytes = preview
            .managed_bytes
            .checked_add(batch.bytes()?)
            .filter(|v| *v <= MAX_BYTES)
            .ok_or_else(|| invalid("Recovery storage exceeds the display limit."))?;
    }
    let mut selected = Vec::new();
    for batch in batches {
        if batch.protected {
            preview.protected += 1;
            continue;
        }
        if !policy.eligible(
            batch.time,
            now,
            preview.managed_bytes - preview.reclaim_bytes,
        ) {
            continue;
        }
        if let Err(error) = check(&batch) {
            if !matches!(
                error.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::NotFound
            ) {
                return Err(error);
            }
            crate::log_warn!(
                "retention",
                "Protected recovery batch {}: {error}",
                batch.id
            );
            preview.protected += 1;
            continue;
        }
        preview.reclaim_bytes += batch.bytes()?;
        preview.stages += usize::from(batch.stage);
        preview.undo_runs += usize::from(!batch.stage);
        preview.trash_files += batch.trash;
        preview.versions += batch.versions.len();
        if preview.examples.len() < 5 {
            preview.examples.push(batch.id.clone());
        }
        selected.push(batch);
    }
    preview.limit_reached = policy.max_mib > 0
        && preview.managed_bytes - preview.reclaim_bytes > u64::from(policy.max_mib) * 1024 * 1024;
    Ok(Review {
        preview,
        batches: selected,
    })
}

fn scope(pair: Pair<'_>) -> io::Result<Scope> {
    catalog::validate_location(pair, &grant::directory())?;
    for (side, root) in [(Side::Source, pair.source), (Side::Target, pair.target)] {
        if let Some(reason) = guard::roots::write_blocker(side, root.as_ref(), &[], true, true) {
            return Err(io::Error::other(reason));
        }
    }
    Scope::open(pair)?
        .ok_or_else(|| invalid("Complete a sync before configuring recovery storage."))
}

fn review(
    pair: Pair<'_>,
    scope: &Scope,
    policy: CleanupPolicy,
    nonce: Option<&str>,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<Review> {
    policy.validate()?;
    check()?;
    let (batches, protected) = inventory::read(pair, scope, policy.keep_latest as usize)?;
    let mut result = select(
        policy,
        batches,
        now_ms(),
        CleanupPreview {
            protected,
            ..Default::default()
        },
        |batch| {
            for file in batch.files() {
                check()?;
                file.check(pair, scope)?;
            }
            Ok(())
        },
    )?;
    result.preview.approval = fingerprint(&(
        "recovery-cleanup-v1",
        grant::binding(pair, scope)?,
        nonce,
        policy,
        &result.preview,
        &result.batches,
    ))?;
    Ok(result)
}

pub fn current(job: &SingleTargetJob) -> io::Result<Option<CleanupPolicy>> {
    let Some(grant) = grant::read(job.configuration())? else {
        return Ok(None);
    };
    grant.current(job.configuration())
}

pub fn disable(job: &SingleTargetJob) -> io::Result<()> {
    let config = job.configuration();
    let (root, _lock) = grant::lock(config)?;
    grant::save(&root, config, String::new(), None)
}

pub fn preview(job: &SingleTargetJob, policy: CleanupPolicy) -> io::Result<CleanupPreview> {
    crate::run::roots::with_pair(job, |pair| {
        let scope = scope(pair)?;
        let saved = grant::read(pair.job)?;
        Ok(review(
            pair,
            &scope,
            policy,
            saved.as_ref().map(|g| g.nonce.as_str()),
            &|| Ok(()),
        )?
        .preview)
    })
}

pub fn apply(
    job: &SingleTargetJob,
    policy: CleanupPolicy,
    approval: &str,
) -> io::Result<CleanupPreview> {
    crate::run::roots::with_pair(job, |pair| {
        let before = scope(pair)?;
        let (root, _lock) = grant::lock(pair.job)?;
        let saved = grant::read(pair.job)?;
        let nonce = saved.as_ref().map(|g| g.nonce.as_str());
        let stale = || invalid("The cleanup preview changed. Review the policy and files again.");
        if review(pair, &before, policy, nonce, &|| Ok(()))?
            .preview
            .approval
            != approval
        {
            return Err(stale());
        }
        apply::with_history_leases(pair.source, pair.target, |_, check| {
            let scope = scope(pair)?;
            let reviewed = review(pair, &scope, policy, nonce, check)?;
            if reviewed.preview.approval != approval {
                return Err(stale());
            }
            inventory::remove(pair, &scope, &reviewed.batches, check)?;
            check()?;
            grant::save(
                &root,
                pair.job,
                grant::binding(pair, &scope)?,
                policy.automatic.then_some(policy),
            )?;
            Ok(reviewed.preview)
        })
    })
}

pub(in crate::run) fn after_apply(pair: Pair<'_>, ctx: &RunCtx) -> io::Result<()> {
    if pair.job.job_id.is_empty() || !grant::directory().try_exists()? {
        return Ok(());
    }
    let Some(saved) = grant::read(pair.job)? else {
        return Ok(());
    };
    if saved.current(pair.job)?.is_none() {
        return Ok(());
    }
    let (_root, _lock) = grant::lock(pair.job)?;
    let Some(saved) = grant::read(pair.job)? else {
        return Ok(());
    };
    let before = scope(pair)?;
    let Some(policy) = saved.approved(pair, &before)? else {
        return Ok(());
    };
    apply::with_history_leases(pair.source, pair.target, |_, verify| {
        let check = || {
            if ctx.ctl.cancelled() {
                return Err(crate::obs::progress::cancelled_err());
            }
            verify()
        };
        let scope = scope(pair)?;
        if saved.approved(pair, &scope)? != Some(policy) {
            return Err(invalid("Cleanup approval expired."));
        }
        let review = review(pair, &scope, policy, Some(&saved.nonce), &check)?;
        inventory::remove(pair, &scope, &review.batches, &check)?;
        ctx.log(
            crate::model::event::LogLevel::Info,
            "retention",
            format!(
                "Recovery cleanup removed {} old runs and {} rejected stages, freeing {} bytes.",
                review.preview.undo_runs, review.preview.stages, review.preview.reclaim_bytes
            ),
        );
        Ok(())
    })
}
