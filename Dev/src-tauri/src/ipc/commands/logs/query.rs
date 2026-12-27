use crate::contracts::jobs::InspectionTarget;
use crate::features::inspection;
use crate::ipc::{require_window_role, WindowRole};

const RUN_HISTORY_LIMIT: usize = 100;
const LOG_ARTIFACT_LINE_LIMIT: usize = 5_000;

#[tauri::command]
pub fn latest_run_records(
    window: tauri::WebviewWindow,
) -> Result<Vec<syncdash::run::history::LatestRunRecord>, String> {
    require_window_role(&window, WindowRole::Main)?;
    syncdash::run::history::latest_by_job().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn log_runs(
    window: tauri::WebviewWindow,
    job_id: Option<String>,
) -> Result<Vec<syncdash::run::history::RunRecord>, String> {
    require_window_role(&window, WindowRole::Main)?;
    syncdash::run::history::history_merged_for_registered_job(job_id.as_deref(), RUN_HISTORY_LIMIT)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn log_artifact(
    window: tauri::WebviewWindow,
    record_id: String,
    artifact: syncdash::run::history::LogArtifactKind,
) -> Result<Vec<String>, String> {
    require_window_role(&window, WindowRole::Main)?;
    syncdash::run::history::artifact_lines(&record_id, artifact, LOG_ARTIFACT_LINE_LIMIT)
}

#[tauri::command]
pub async fn recovery_transfers(
    window: tauri::WebviewWindow,
    check: Option<InspectionTarget>,
    offset: usize,
) -> Result<syncdash::pipeline::apply::recovery::RecoveryPage, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::recovery(check, offset).await
}

#[tauri::command]
pub async fn connection_timeline(
    window: tauri::WebviewWindow,
    record_id: String,
    offset: usize,
) -> Result<syncdash::run::history::connections::ConnectionPage, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::timeline(record_id, offset).await
}

#[tauri::command]
pub async fn probe_connections(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
) -> Result<Vec<syncdash::run::diagnostics::ConnectionCheck>, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::test(target).await
}

#[tauri::command]
pub async fn inspect_storage(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
    keep: usize,
) -> Result<syncdash::run::storage::StorageReport, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::storage(target, keep).await
}

#[tauri::command]
pub async fn shared_history(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
    offset: usize,
    head: Option<String>,
) -> Result<syncdash::run::archive::SharedPage, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::history(target, offset, head).await
}
