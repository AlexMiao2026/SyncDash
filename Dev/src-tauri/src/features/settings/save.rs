//! Validate both log streams before adopting a directory. Once the sink switches, return the active
//! settings revision even if migration or retention needs attention.

use syncdash::obs::logging::AppLogSink;
use syncdash::run::history::{self, MigrateReport};
use syncdash::store::settings::{self, AppSettings, AppSettingsSnapshot};

use super::authorization::authorize_log_directory_change;
use super::authorization::grant::SettingsAuthority;

pub(crate) struct SavedSettings {
    pub(crate) snapshot: AppSettingsSnapshot,
    pub(crate) migration: MigrateReport,
}

pub(crate) fn save(
    settings: &AppSettings,
    expected_revision: &str,
    log_directory_grant: Option<&str>,
    authority: &SettingsAuthority,
    app_log: &AppLogSink,
) -> Result<SavedSettings, String> {
    settings.validate()?;
    let previous = settings::load_snapshot();
    if previous.revision != expected_revision {
        return Err(format!(
            "Settings changed on disk (expected revision {expected_revision}, found {}) — reload before saving",
            previous.revision
        ));
    }
    let old_dir = app_log.directory();
    let new_dir = settings.wanted_log_dir();
    authorize_log_directory_change(
        &previous.settings,
        settings,
        expected_revision,
        log_directory_grant,
        authority,
    )?;
    let unusable =
        |error| format!("Cannot use the log directory. Settings were not changed: {error}");
    // Same-second legacy runs can share details. They still support level changes,
    // but must not authorize migration into a newly selected directory.
    if old_dir != new_dir || previous.settings.wanted_log_dir() != new_dir {
        history::validate_log_dir_change(&old_dir, &new_dir).map_err(unusable)?;
        history::validate_log_dir(&new_dir).map_err(unusable)?;
    }
    AppLogSink::validate_target(&new_dir, settings.level).map_err(unusable)?;
    let update = settings::save_if_revision(settings, expected_revision)
        .map_err(|error| error.to_string())?;
    let switched = app_log.reconfigure_after(&new_dir, settings.level, || {
        if old_dir != new_dir {
            history::migrate_log_dir(&old_dir, &new_dir)
        } else {
            MigrateReport::default()
        }
    });
    let mut migration = match switched {
        Ok(report) => report,
        Err(error) => {
            return Err(match update.rollback() {
                Ok(_) => format!(
                    "The new log directory became unusable; settings were restored, but migrated history may remain in the selected directory: {error}"
                ),
                Err(rollback_error) => format!(
                    "The new log directory became unusable ({error}) and restoring the previous settings failed: {rollback_error}"
                ),
            });
        }
    };
    if migration.failed > 0 {
        migration
            .messages
            .push("Skipped log cleanup because migration failed.".into());
    } else {
        match history::prune_log_dir(&new_dir, settings.keep_days, settings.max_total_mb) {
            Ok(0) => {}
            Ok(dropped) => syncdash::log_info!(
                "settings",
                "Log cleanup: removed the records of {dropped} runs"
            ),
            Err(error) => {
                migration.failed += 1;
                migration
                    .messages
                    .push(format!("Log cleanup failed: {error}"));
            }
        }
    }
    Ok(SavedSettings {
        snapshot: update.snapshot,
        migration,
    })
}

#[cfg(test)]
mod tests;
