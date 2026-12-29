//! Explicit workspace mutations. Authenticate the saved revision again
//! under the lifecycle gate, expire executable evidence before any possible
//! writes, and keep previous observations available for inspection.

use crate::contracts::{
    compare::CompareExecutionExpiryReasonDto,
    jobs::{InspectionTarget, JobSaveDto},
};
use crate::features::{
    autoscan::controller::AutoScanController,
    compare::evidence::repository::CompareResultRepository,
    inspection::selected_job,
    jobs::mutation::projection::job_save_dto,
    operations::{authorization::store::OperationAuthorizationStore, lifecycle::RunLifecycle},
};
use crate::window::MAIN_WINDOW_LABEL;
use std::sync::Arc;
use syncdash::{job, run};
use tauri::{Emitter, Manager};

async fn change<T: Send + 'static>(
    app: tauri::AppHandle,
    target: InspectionTarget,
    label: &'static str,
    operation: impl FnOnce(&job::SingleTargetJob) -> std::io::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let lifecycle = app.state::<Arc<RunLifecycle>>();
        lifecycle.with_idle_mutation(label, || {
            let selected = selected_job(&target)?;
            app.state::<Arc<AutoScanController>>().stop_job(
                &target.job_id,
                "AutoScan stopped for maintenance. Run Compare again before syncing.",
            );
            app.state::<Arc<OperationAuthorizationStore>>()
                .revoke_job_authority(&target.job_id);
            let statuses = app.state::<Arc<CompareResultRepository>>().expire_revision(
                &target.job_id,
                &target.config_revision,
                CompareExecutionExpiryReasonDto::WriteStarted,
            );
            for status in statuses {
                let _ = app.emit_to(MAIN_WINDOW_LABEL, "compare-execution-status", status);
            }
            operation(&selected).map_err(|error| error.to_string())
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn undo(
    app: tauri::AppHandle,
    target: InspectionTarget,
    run: String,
    path: Option<String>,
    approval: String,
) -> Result<usize, String> {
    change(app, target, "Undoing a sync", move |job| {
        run::undo::apply(job, &run, path.as_deref(), &approval)
    })
    .await
}

pub(crate) async fn baseline(
    app: tauri::AppHandle,
    target: InspectionTarget,
    approval: String,
) -> Result<(), String> {
    change(app, target, "Creating a shared baseline", move |job| {
        run::pairing::baseline::apply(job, &approval)
    })
    .await
}

pub(crate) async fn import(
    lifecycle: Arc<RunLifecycle>,
    code: String,
    name: String,
    host: String,
    approval: String,
) -> Result<JobSaveDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.with_idle_mutation("Creating a paired job", || {
            let saved = run::pairing::import(&code, &name, &host, &approval)
                .map_err(|error| error.to_string())?;
            Ok(job_save_dto(saved, Vec::new()))
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn apply_cleanup(
    lifecycle: Arc<RunLifecycle>,
    target: InspectionTarget,
    policy: run::undo::retention::CleanupPolicy,
    approval: String,
) -> Result<run::undo::retention::CleanupPreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.with_idle_mutation("Cleaning up recovery storage", || {
            let job = selected_job(&target)?;
            run::undo::retention::apply(&job, policy, &approval).map_err(|e| e.to_string())
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn apply_repair(
    lifecycle: Arc<RunLifecycle>,
    target: InspectionTarget,
    approval: String,
) -> Result<run::undo::retention::repair::RepairPreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        lifecycle.with_idle_mutation("Repairing recovery storage", || {
            let job = selected_job(&target)?;
            run::undo::retention::repair::apply(&job, &approval).map_err(|e| e.to_string())
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn disable_cleanup(target: InspectionTarget) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let job = selected_job(&target)?;
        run::undo::retention::disable(&job).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
