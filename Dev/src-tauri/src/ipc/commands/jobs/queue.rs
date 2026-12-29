//! The progress window cannot schedule or modify unattended work.

use crate::contracts::queue::{QueueControl, QueueEntry, QueueRequest};
use crate::features::operations::queue::Queue;
use crate::ipc::{require_window_role, WindowRole};
use std::sync::Arc;

#[tauri::command]
pub async fn queue_entries(
    window: tauri::WebviewWindow,
    queue: tauri::State<'_, Arc<Queue>>,
) -> Result<Vec<QueueEntry>, String> {
    require_window_role(&window, WindowRole::Main)?;
    queue.list()
}

#[tauri::command]
pub async fn schedule_job(
    window: tauri::WebviewWindow,
    queue: tauri::State<'_, Arc<Queue>>,
    request: QueueRequest,
) -> Result<(), String> {
    require_window_role(&window, WindowRole::Main)?;
    queue.inner().clone().schedule(request).await
}

#[tauri::command]
pub async fn control_queued_job(
    window: tauri::WebviewWindow,
    queue: tauri::State<'_, Arc<Queue>>,
    id: String,
    version: u32,
    action: QueueControl,
) -> Result<(), String> {
    require_window_role(&window, WindowRole::Main)?;
    queue.inner().clone().control(id, version, action).await
}
