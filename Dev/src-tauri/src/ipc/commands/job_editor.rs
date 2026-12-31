//! Job editor path checks, filter previews and junk presets.

use crate::contracts::jobs::JunkPresetDto;
use crate::contracts::paths::PathVerdict;
use crate::ipc::{require_window_role, WindowRole};

/// Report root and mount-marker problems while editing, before Compare.
#[tauri::command]
pub fn inspect_paths(
    window: tauri::WebviewWindow,
    source: String,
    target: String,
) -> Result<PathVerdict, String> {
    require_window_role(&window, WindowRole::Main)?;
    Ok(crate::features::jobs::editor::inspect_paths(source, target))
}

/// Preview masks with the engine's FFS matcher so saved exclusions behave identically.
#[tauri::command]
pub fn mask_match(
    window: tauri::WebviewWindow,
    masks: Vec<String>,
    paths: Vec<String>,
) -> Result<Vec<bool>, String> {
    require_window_role(&window, WindowRole::Main)?;
    Ok(syncdash::pipeline::filter::mask_hits(&masks, &paths))
}

/// The editor writes the engine's exact preset patterns.
#[tauri::command]
pub fn junk_presets(window: tauri::WebviewWindow) -> Result<Vec<JunkPresetDto>, String> {
    require_window_role(&window, WindowRole::Main)?;
    Ok(syncdash::job::junk::JUNK_PRESETS
        .iter()
        .map(|p| JunkPresetDto {
            id: p.id.to_string(),
            label: p.label.to_string(),
            hint: p.hint.to_string(),
            patterns: p.patterns.iter().map(|s| s.to_string()).collect(),
        })
        .collect())
}
