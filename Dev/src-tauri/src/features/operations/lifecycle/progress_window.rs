//! Reserve the launch and register the mount channel before building the window.
//! Writes require a mounted webview and arm acknowledgement so progress and Cancel are available.
//! Each wait has a five-second limit. This module owns creation and teardown, including failed handshakes.

use std::sync::mpsc::Receiver;

use tauri::{Emitter, Manager};

use crate::features::operations::lifecycle::RunLifecycle;
use crate::window::PROGRESS_WINDOW_LABEL;

const WINDOW_SIGNAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

const MOUNT_FAILURE: &str = "Progress window did not load; synchronization was not started";
const ACKNOWLEDGEMENT_FAILURE: &str =
    "Progress window did not acknowledge this run; synchronization was not started";

/// Test failed handshakes and subsequent launch eligibility without a live webview.
pub(super) trait ProgressWindowSurface {
    fn emit_arm(&self, launch_id: u64) -> Result<(), String>;
    fn destroy_window(&self) -> Result<(), String>;
}

impl<R: tauri::Runtime> ProgressWindowSurface for tauri::WebviewWindow<R> {
    fn emit_arm(&self, launch_id: u64) -> Result<(), String> {
        self.emit("progress-window-arm", launch_id)
            .map_err(|error| error.to_string())
    }

    fn destroy_window(&self) -> Result<(), String> {
        self.destroy().map_err(|error| error.to_string())
    }
}

async fn wait_for_window_signal(
    receiver: Receiver<()>,
    failure: &'static str,
) -> Result<(), String> {
    let received =
        tauri::async_runtime::spawn_blocking(move || receiver.recv_timeout(WINDOW_SIGNAL_TIMEOUT))
            .await
            .map_err(|error| error.to_string())?;
    received.map_err(|_| failure.to_string())
}

pub(crate) async fn prepare(
    app: &tauri::AppHandle,
    lifecycle: &RunLifecycle,
    launch_id: u64,
) -> Result<(), String> {
    let (window, mounted_rx) = match app.get_webview_window(PROGRESS_WINDOW_LABEL) {
        Some(window) => {
            window.show().map_err(|error| error.to_string())?;
            window.set_focus().map_err(|error| error.to_string())?;
            (window, None)
        }
        None => {
            // Register first so a fast webview cannot report its mount before a receiver exists.
            let mounted_rx = lifecycle.prepare_progress_window_mount(launch_id)?;
            let window = tauri::WebviewWindowBuilder::new(
                app,
                PROGRESS_WINDOW_LABEL,
                tauri::WebviewUrl::App(format!("progress.html?launch_id={launch_id}").into()),
            )
            .title("SyncDash — Run")
            .inner_size(620.0, 500.0)
            .min_inner_size(440.0, 380.0)
            .build()
            .map_err(|error| error.to_string())?;
            (window, Some(mounted_rx))
        }
    };
    arm(&window, lifecycle, launch_id, mounted_rx).await
}

/// Every handshake failure after acquisition must tear down the window.
pub(super) async fn arm(
    window: &impl ProgressWindowSurface,
    lifecycle: &RunLifecycle,
    launch_id: u64,
    mounted_rx: Option<Receiver<()>>,
) -> Result<(), String> {
    match handshake(window, lifecycle, launch_id, mounted_rx).await {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = tear_down(Some(window), lifecycle);
            Err(error)
        }
    }
}

async fn handshake(
    window: &impl ProgressWindowSurface,
    lifecycle: &RunLifecycle,
    launch_id: u64,
    mounted_rx: Option<Receiver<()>>,
) -> Result<(), String> {
    if let Some(mounted_rx) = mounted_rx {
        wait_for_window_signal(mounted_rx, MOUNT_FAILURE).await?;
    }
    let ready_rx = lifecycle.prepare_progress_launch_acknowledgement(launch_id)?;
    window.emit_arm(launch_id)?;
    wait_for_window_signal(ready_rx, ACKNOWLEDGEMENT_FAILURE).await
}

pub(crate) fn destroy(app: &tauri::AppHandle, lifecycle: &RunLifecycle) -> Result<(), String> {
    tear_down(
        app.get_webview_window(PROGRESS_WINDOW_LABEL).as_ref(),
        lifecycle,
    )
}

/// Only the progress webview can request its own destruction. Settle any pending close here
/// even when teardown races that request, or every later Apply will be blocked.
fn tear_down(
    window: Option<&impl ProgressWindowSurface>,
    lifecycle: &RunLifecycle,
) -> Result<(), String> {
    let removed = window.map_or(Ok(()), ProgressWindowSurface::destroy_window);
    if removed.is_ok() {
        lifecycle.finish_progress_window_close();
    }
    removed
}
