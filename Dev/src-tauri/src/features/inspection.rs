//! Local-only log and receipt views. Explicit network checks are limited to
//! a saved job at the revision and target the user was looking at.

use crate::contracts::jobs::InspectionTarget;
use syncdash::pipeline::apply::recovery::RecoveryPage;
use syncdash::run::diagnostics::ConnectionCheck;
use syncdash::run::history::connections::ConnectionPage;
use syncdash::{job, run};

fn selected_job(request: &InspectionTarget) -> Result<job::SingleTargetJob, String> {
    let (_, saved) = job::load_by_id(&request.job_id).map_err(|e| e.to_string())?;
    if job::config_revision(&saved)? != request.config_revision {
        return Err("The job changed. Refresh it before checking these folders.".into());
    }
    saved.select_target(request.target_index)
}

pub(crate) async fn storage(
    target: InspectionTarget,
    keep: usize,
) -> Result<run::storage::StorageReport, String> {
    inspect(Some(target), move |job| {
        run::storage::inspect(job.ok_or("Select a saved job.")?, keep).map_err(|e| e.to_string())
    })
    .await
}

pub(crate) async fn maintain(
    lifecycle: std::sync::Arc<crate::features::operations::lifecycle::RunLifecycle>,
    target: InspectionTarget,
    keep: usize,
    approval: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.with_idle_mutation("Maintaining shared history", || {
            let selected = selected_job(&target)?;
            run::storage::apply(&selected, keep, &approval).map_err(|e| e.to_string())
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn inspect<T: Send + 'static>(
    target: Option<InspectionTarget>,
    action: impl FnOnce(Option<&job::SingleTargetJob>) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(request) = target else {
            return action(None);
        };
        // A slow network check can outlive the panel. Do not accumulate
        // connections when it is reopened or the user switches jobs.
        static LIVE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _gate = LIVE.try_lock().map_err(|_| {
            "Another connection check is in progress. Try again shortly.".to_string()
        })?;
        let selected = selected_job(&request)?;
        action(Some(&selected))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn recovery(
    check: Option<InspectionTarget>,
    offset: usize,
) -> Result<RecoveryPage, String> {
    inspect(check, move |job| {
        run::recovery::transfers(offset, job).map_err(|e| e.to_string())
    })
    .await
}

pub(crate) async fn timeline(record_id: String, offset: usize) -> Result<ConnectionPage, String> {
    inspect(None, move |_| {
        run::history::connections::timeline(&record_id, offset).map_err(|e| e.to_string())
    })
    .await
}

pub(crate) async fn test(target: InspectionTarget) -> Result<Vec<ConnectionCheck>, String> {
    inspect(Some(target), |job| {
        run::diagnostics::check(job.ok_or("Select an SSH job.")?)
    })
    .await
}

pub(crate) async fn history(
    target: InspectionTarget,
    offset: usize,
    head: Option<String>,
) -> Result<run::archive::SharedPage, String> {
    inspect(Some(target), move |job| {
        run::archive::shared_history(job.ok_or("Select a shared job.")?, offset, head.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
}
