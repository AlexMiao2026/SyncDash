//! Main-window-only pairing, recovery review and explicit approvals.

use crate::contracts::jobs::{InspectionTarget, JobSaveDto};
use crate::features::{inspection, maintenance, operations::lifecycle::RunLifecycle};
use crate::ipc::{require_window_role, WindowRole};
use std::sync::Arc;
use syncdash::run::{
    pairing::{baseline::BaselinePreview, PairPreview},
    undo::{UndoPreview, UndoRun},
};

#[tauri::command]
pub async fn undo_runs(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
    offset: usize,
) -> Result<Vec<UndoRun>, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::undo_runs(target, offset).await
}

#[tauri::command]
pub async fn preview_undo(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
    run: String,
    path: Option<String>,
    offset: usize,
) -> Result<UndoPreview, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::undo_preview(target, run, path, offset).await
}

#[tauri::command]
pub async fn apply_undo(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    target: InspectionTarget,
    run: String,
    path: Option<String>,
    approval: String,
) -> Result<usize, String> {
    require_window_role(&window, WindowRole::Main)?;
    maintenance::undo(app, target, run, path, approval).await
}

#[tauri::command]
pub async fn preview_baseline(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
) -> Result<BaselinePreview, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::baseline(target).await
}

#[tauri::command]
pub async fn apply_baseline(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    target: InspectionTarget,
    approval: String,
) -> Result<(), String> {
    require_window_role(&window, WindowRole::Main)?;
    maintenance::baseline(app, target, approval).await
}

#[tauri::command]
pub async fn export_pair(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
) -> Result<String, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::pairing_code(target).await
}

#[tauri::command]
pub async fn preview_pair(
    window: tauri::WebviewWindow,
    code: String,
    name: String,
    host: String,
) -> Result<PairPreview, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::pairing_preview(code, name, host).await
}

#[tauri::command]
pub async fn import_pair(
    window: tauri::WebviewWindow,
    run_lifecycle: tauri::State<'_, Arc<RunLifecycle>>,
    code: String,
    name: String,
    host: String,
    approval: String,
) -> Result<JobSaveDto, String> {
    require_window_role(&window, WindowRole::Main)?;
    maintenance::import(run_lifecycle.inner().clone(), code, name, host, approval).await
}

#[tauri::command]
pub async fn cleanup_policy(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
) -> Result<Option<syncdash::run::undo::retention::CleanupPolicy>, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::cleanup_policy(target).await
}

#[tauri::command]
pub async fn preview_cleanup(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
    policy: syncdash::run::undo::retention::CleanupPolicy,
) -> Result<syncdash::run::undo::retention::CleanupPreview, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::preview_cleanup(target, policy).await
}

#[tauri::command]
pub async fn preview_repair(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
) -> Result<syncdash::run::undo::retention::repair::RepairPreview, String> {
    require_window_role(&window, WindowRole::Main)?;
    inspection::preview_repair(target).await
}

#[tauri::command]
pub async fn apply_cleanup(
    window: tauri::WebviewWindow,
    run_lifecycle: tauri::State<'_, Arc<RunLifecycle>>,
    target: InspectionTarget,
    policy: syncdash::run::undo::retention::CleanupPolicy,
    approval: String,
) -> Result<syncdash::run::undo::retention::CleanupPreview, String> {
    require_window_role(&window, WindowRole::Main)?;
    maintenance::apply_cleanup(run_lifecycle.inner().clone(), target, policy, approval).await
}

#[tauri::command]
pub async fn apply_repair(
    window: tauri::WebviewWindow,
    run_lifecycle: tauri::State<'_, Arc<RunLifecycle>>,
    target: InspectionTarget,
    approval: String,
) -> Result<syncdash::run::undo::retention::repair::RepairPreview, String> {
    require_window_role(&window, WindowRole::Main)?;
    maintenance::apply_repair(run_lifecycle.inner().clone(), target, approval).await
}

#[tauri::command]
pub async fn disable_cleanup(
    window: tauri::WebviewWindow,
    target: InspectionTarget,
) -> Result<(), String> {
    require_window_role(&window, WindowRole::Main)?;
    maintenance::disable_cleanup(target).await
}
