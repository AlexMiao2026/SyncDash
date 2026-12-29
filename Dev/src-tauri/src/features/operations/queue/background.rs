//! Hiding a window must always leave a working native way back into the app.
use super::{Queue, RunLifecycle, MAIN_WINDOW_LABEL};
use crate::contracts::queue::{BackgroundSetting, BackgroundStatus};
use crate::features::autoscan::controller::AutoScanController;
use std::sync::Arc;
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager,
};
use tauri_plugin_autostart::ManagerExt;

pub(crate) fn show(app: &AppHandle) {
    if let Some(main) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
}

fn menu_action(app: &AppHandle, id: &str) -> Result<(), String> {
    let queue = app.state::<Arc<Queue>>();
    match id {
        "syncdash-open" => show(app),
        "syncdash-pause" | "syncdash-resume" => {
            queue.configure(app, BackgroundSetting::Paused, id == "syncdash-pause")?
        }
        "syncdash-quit" => {
            if !queue.close_if_idle(&app.state::<Arc<RunLifecycle>>()) {
                return Err(
                    "Finish or cancel the active operation before quitting SyncDash.".into(),
                );
            }
            app.state::<Arc<AutoScanController>>().stop();
            app.exit(0);
        }
        _ => {}
    }
    Ok(())
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let item = |id, text| MenuItem::with_id(app, id, text, true, None::<&str>);
    let open = item("syncdash-open", "Open SyncDash")?;
    let pause = item("syncdash-pause", "Pause queue after current job")?;
    let resume = item("syncdash-resume", "Resume queue")?;
    let quit = item("syncdash-quit", "Quit SyncDash")?;
    let menu = Menu::with_items(app, &[&open, &pause, &resume, &quit])?;
    let icon = app
        .default_window_icon()
        .ok_or_else(|| std::io::Error::other("Missing tray icon"))?;
    TrayIconBuilder::with_id("syncdash")
        .tooltip("SyncDash")
        .icon(icon.clone())
        .menu(&menu)
        .on_menu_event(|app, event| {
            if let Err(message) = menu_action(app, event.id().as_ref()) {
                show(app);
                let _ = app.emit_to(MAIN_WINDOW_LABEL, "main-close-blocked", message);
            }
        })
        .build(app)?;
    Ok(())
}

impl Queue {
    pub(crate) fn install_tray(&self, app: &AppHandle) {
        if let Err(error) = tray(app) {
            syncdash::log_error!("queue", "Background mode unavailable: {error}");
            return;
        }
        self.state.lock().unwrap().tray = true;
        if self.resident() && std::env::args_os().any(|arg| arg == "--background") {
            if let Some(main) = app.get_webview_window(MAIN_WINDOW_LABEL) {
                let _ = main.hide();
            }
        }
    }

    pub(crate) fn resident(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.tray && state.options.resident && state.store.is_ok() && !state.closing
    }

    pub(crate) fn background(&self, app: &AppHandle) -> Result<BackgroundStatus, String> {
        let login = app.autolaunch().is_enabled().map_err(|e| e.to_string())?;
        let state = self.state.lock().unwrap();
        Ok(BackgroundStatus {
            available: state.tray,
            resident: state.options.resident,
            login,
            paused: state.options.paused,
        })
    }

    pub(crate) fn configure(
        &self,
        app: &AppHandle,
        setting: BackgroundSetting,
        enabled: bool,
    ) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let store = state.store.as_ref().map_err(Clone::clone)?;
        let mut options = state.options;
        if enabled && !state.tray && !matches!(setting, BackgroundSetting::Paused) {
            return Err("Background mode requires a working menu bar or system tray.".into());
        }
        match setting {
            BackgroundSetting::Login => {
                let login = app.autolaunch();
                if enabled && !options.resident {
                    return Err("Enable background sync before starting at login.".into());
                }
                if enabled {
                    login.enable()
                } else {
                    login.disable()
                }
                .map_err(|e| e.to_string())?;
            }
            BackgroundSetting::Resident => {
                if !enabled && app.autolaunch().is_enabled().map_err(|e| e.to_string())? {
                    return Err("Turn off Start at login first.".into());
                }
                options.resident = enabled;
            }
            BackgroundSetting::Paused => options.paused = enabled,
        }
        if !matches!(setting, BackgroundSetting::Login) {
            store.save_options(options).map_err(|e| e.to_string())?;
            state.options = options;
        }
        drop(state);
        self.changed.notify_one();
        Self::notify(app);
        Ok(())
    }
}
