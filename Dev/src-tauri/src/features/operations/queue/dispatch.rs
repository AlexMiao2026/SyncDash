//! Re-resolve saved identity at each launch. Queue Sync requires explicit
//! scheduling and the saved unattended Apply setting for this exact revision.

use super::{model::Outcome, ActiveJob};
use crate::contracts::{jobs::InspectionTarget, queue::QueueAction};
use crate::features::autoscan::controller::AutoScanController;
use crate::features::operations::{
    apply,
    authorization::compare::CompareOrigin,
    compare,
    lifecycle::lease::RunCommandLease,
    target::{build_compare_authorization, load_review_target, ResolvedJobTarget},
};
use std::sync::Arc;
use syncdash::model::plan::Action;
use tauri::{Emitter, Manager};

pub(super) fn resolve(
    owner: &InspectionTarget,
    action: QueueAction,
) -> Result<ResolvedJobTarget, String> {
    let target = load_review_target(&owner.job_id, Some(owner.target_index))?;
    if target.config_revision != owner.config_revision {
        return Err("The saved job changed. Remove the schedule and review the job before queuing it again.".into());
    }
    if syncdash::run::is_peer_job(&target.registered_job) {
        return Err("The background queue requires a direct folder or SSH job.".into());
    }
    if action == QueueAction::Sync && !target.registered_job.autoscan_auto_apply {
        return Err("Enable automatic Apply in the saved job before scheduling sync.".into());
    }
    Ok(target)
}

impl ActiveJob<'_> {
    pub(super) fn execute(
        &self,
        app: &tauri::AppHandle,
        command: &RunCommandLease,
    ) -> Result<Outcome, String> {
        let target = resolve(&self.entry.target, self.entry.action)?;
        let status = app.state::<Arc<AutoScanController>>().status();
        if status.active
            && status.job_id.as_deref() == Some(&target.registered_job.job_id)
            && status.target_index == Some(target.target_index)
        {
            return Ok(Outcome::Retry(
                "AutoScan owns this target. Checking again in one minute.".into(),
            ));
        }
        let authorization = build_compare_authorization(&target, CompareOrigin::Scheduled)?;
        let workspace = compare::execution::scheduled(app, command, authorization, self)?;
        let plan = workspace.plan;
        let identity = &plan.owner.identity;
        if identity.config_revision != self.entry.target.config_revision
            || identity.job_id != self.entry.target.job_id
            || identity.target_index != self.entry.target.target_index
        {
            return Err("The scheduled target changed during Compare.".into());
        }
        // Deliver a small reference. The main window fetches the exact retained
        // result and stages it beside any existing review edits.
        let offer_review = || {
            let _ = app.emit_to(
                crate::window::MAIN_WINDOW_LABEL,
                "queue-compare-ready",
                identity,
            );
        };
        let conflicts = plan
            .ops
            .iter()
            .filter(|op| op.action == Action::Conflict)
            .count();
        let changes = plan
            .ops
            .iter()
            .filter(|op| op.action.is_executable())
            .count();
        if conflicts > 0 {
            offer_review();
            return Ok(Outcome::Review(format!(
                "{conflicts} unresolved conflict(s). Review Differences before resuming."
            )));
        }
        if self.entry.action == QueueAction::Compare || changes == 0 {
            offer_review();
            return Ok(Outcome::Completed(format!(
                "Compared both folders. {changes} pending change(s)."
            )));
        }
        let applied = apply::execution::scheduled(app, command, identity, self)
            .inspect_err(|_| offer_review())?;
        if applied.cancelled || applied.errors > 0 || applied.skipped > 0 {
            return Ok(Outcome::Review(format!(
                "Sync stopped after {} changes. {} skipped, {} errors. Review the run log.",
                applied.done, applied.skipped, applied.errors
            )));
        }
        Ok(Outcome::Completed(format!(
            "Synced {} changes.",
            applied.done
        )))
    }
}
