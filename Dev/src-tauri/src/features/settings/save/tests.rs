use std::fs;
use std::path::Path;

use syncdash::foundation::names::{
    APP_LOG_FILE, RUNLOG_INDEX_FILE, RUNLOG_LEGACY_INDEX_FILE, RUNLOG_SUMMARY_FILE,
};
use syncdash::foundation::token::random_token_128;
use syncdash::model::event::LogLevel;

use super::*;

const LEGACY: &str = r#"{"ts_ms":1,"job":"job","kind":"compare","done":1,"skipped":0,"errors":0,"bytes":0,"elapsed_ms":5,"cancelled":false,"ops_found":1}"#;

// Exercise the real settings file and job registry without changing other tests' environment.
fn isolated(test: impl FnOnce(&Path, &AppSettingsSnapshot, &AppLogSink)) {
    const CHILD: &str = "SYNCDASH_SETTINGS_TEST_ROOT";
    let parent = std::env::temp_dir().canonicalize().unwrap();
    if let Some(root) = std::env::var_os(CHILD) {
        let root = Path::new(&root);
        assert_eq!(root.parent(), Some(parent.as_path()));
        let config = root.join("syncdash");
        assert_eq!(settings::settings_path(), config.join("settings.toml"));
        fs::create_dir(config).unwrap();
        let loaded = settings::load_snapshot();
        let sink = AppLogSink::open(&loaded.settings.wanted_log_dir(), loaded.settings.level);
        test(root, &loaded, &sink);
        return;
    }
    let root = parent.join(format!("syncdash-settings-{}", random_token_128().unwrap()));
    fs::create_dir(&root).unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(std::thread::current().name().unwrap())
        .env(CHILD, &root)
        .env("APPDATA", &root)
        .output()
        .unwrap();
    assert_eq!(root.canonicalize().unwrap(), root);
    let ran = root.join("syncdash").is_dir();
    fs::remove_dir_all(root).unwrap();
    assert!(
        ran && result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

fn select(
    target: &Path,
    loaded: &AppSettingsSnapshot,
    sink: &AppLogSink,
) -> Result<SavedSettings, String> {
    let authority = SettingsAuthority::default();
    let grant = authority
        .issue_log_directory_grant(&loaded.revision, target.to_owned())
        .unwrap();
    let settings = AppSettings {
        log_dir: target.to_str().unwrap().to_owned(),
        ..loaded.settings.clone()
    };
    save(&settings, &loaded.revision, Some(&grant), &authority, sink)
}

#[test]
fn foreign_log_files_block_saving_before_settings_or_sink_change() {
    isolated(|root, loaded, sink| {
        let old = sink.directory();
        for name in [APP_LOG_FILE, RUNLOG_INDEX_FILE, RUNLOG_SUMMARY_FILE] {
            let target = root.join(format!("target-{name}"));
            let file = if name == RUNLOG_SUMMARY_FILE {
                target.join("19700101-000000-job-apply").join(name)
            } else {
                target.join(name)
            };
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, b"{\"personal\":true}\n").unwrap();
            let Err(error) = select(&target, loaded, sink) else {
                panic!("accepted an unrelated {name}");
            };
            assert!(error.contains("Settings were not changed"), "{error}");
            assert_eq!(fs::read(file).unwrap(), b"{\"personal\":true}\n");
            if name != APP_LOG_FILE {
                assert!(!target.join(APP_LOG_FILE).exists());
            }
            assert_eq!(sink.directory(), old);
            assert!(!settings::settings_path().exists());
            assert_eq!(settings::load_snapshot().revision, loaded.revision);
        }
    });
}

#[test]
fn shared_legacy_details_allow_level_changes_only_in_the_active_log_directory() {
    isolated(|root, loaded, sink| {
        let row = r#"{"ts_ms":1,"job":"job","kind":"apply","done":1,"skipped":0,"errors":0,"bytes":0,"elapsed_ms":5,"cancelled":false,"run_id":"19700101-000000-job-apply"}"#;
        let index = format!("{row}\n{row}\n");
        let other = root.join("other");
        let fallback = AppLogSink::open(&other, loaded.settings.level);
        fs::write(other.join(RUNLOG_INDEX_FILE), &index).unwrap();
        assert!(select(&other, loaded, sink).is_err());
        assert!(select(&other, loaded, &fallback).is_err());
        assert_eq!(
            fs::read_to_string(other.join(RUNLOG_INDEX_FILE)).unwrap(),
            index
        );
        assert!(!settings::settings_path().exists());

        let active = sink.directory();
        fs::write(active.join(RUNLOG_INDEX_FILE), &index).unwrap();
        let detail = active.join("19700101-000000-job-apply");
        fs::create_dir(&detail).unwrap();
        fs::write(detail.join(RUNLOG_SUMMARY_FILE), row).unwrap();
        let next = AppSettings {
            level: LogLevel::Warn,
            ..loaded.settings.clone()
        };
        let authority = SettingsAuthority::default();
        let saved = save(&next, &loaded.revision, None, &authority, sink).unwrap();
        assert_eq!(saved.snapshot.settings, next);
        assert_eq!(saved.snapshot.revision, settings::load_snapshot().revision);
        assert_eq!(saved.migration.failed, 1, "{:?}", saved.migration);
        assert!(saved.migration.messages[0].contains("Log cleanup failed"));
        assert_eq!(history::history(None, 10).unwrap().len(), 2);
        assert!(detail.join(RUNLOG_SUMMARY_FILE).is_file());
        assert_eq!(
            fs::read_to_string(active.join(RUNLOG_LEGACY_INDEX_FILE)).unwrap(),
            index
        );
    });
}

#[test]
fn nested_destination_is_rejected_before_creation_and_a_separate_root_works() {
    isolated(|root, loaded, sink| {
        let nested = sink.directory().join("nested");
        assert!(select(&nested, loaded, sink).is_err());
        assert!(!nested.exists());
        assert!(!settings::settings_path().exists());

        let target = root.join("new");
        let saved = select(&target, loaded, sink).unwrap();
        assert_eq!(saved.migration.failed, 0, "{:?}", saved.migration);
        assert_eq!(sink.directory(), target);
        assert_eq!(saved.snapshot.settings.wanted_log_dir(), target);
        assert_eq!(saved.snapshot.revision, settings::load_snapshot().revision);
    });
}

#[test]
fn failed_migration_returns_the_active_revision_and_defers_cleanup() {
    isolated(|root, loaded, sink| {
        let source = sink.directory().join(RUNLOG_INDEX_FILE);
        fs::write(&source, b"damaged history").unwrap();
        let target = root.join("target");
        fs::create_dir(&target).unwrap();
        let index = target.join(RUNLOG_INDEX_FILE);
        fs::write(&index, LEGACY).unwrap();
        let saved = select(&target, loaded, sink).unwrap();
        assert_eq!(saved.migration.failed, 1, "{:?}", saved.migration);
        assert!(saved
            .migration
            .messages
            .join(" ")
            .contains("Skipped log cleanup"));
        assert_eq!(fs::read(source).unwrap(), b"damaged history");
        assert!(!fs::read(index).unwrap().is_empty());
        assert_eq!(sink.directory(), target);
        assert_ne!(saved.snapshot.revision, loaded.revision);
        assert_eq!(saved.snapshot.revision, settings::load_snapshot().revision);
    });
}

#[test]
fn cleanup_failure_preserves_the_index_and_returns_a_reusable_revision() {
    isolated(|_, loaded, sink| {
        let index = sink.directory().join(RUNLOG_INDEX_FILE);
        let backup = sink.directory().join(RUNLOG_LEGACY_INDEX_FILE);
        fs::write(&index, LEGACY).unwrap();
        fs::write(&backup, b"other backup").unwrap();
        let authority = SettingsAuthority::default();
        let mut next = loaded.settings.clone();
        next.keep_days = 7;
        let saved = save(&next, &loaded.revision, None, &authority, sink).unwrap();
        assert_eq!(saved.migration.failed, 1, "{:?}", saved.migration);
        assert!(saved.migration.messages[0].contains("Log cleanup failed"));
        assert_eq!(saved.snapshot.settings, next);
        assert_ne!(saved.snapshot.revision, loaded.revision);
        assert_eq!(saved.snapshot.revision, settings::load_snapshot().revision);
        next.keep_days = 14;
        let retried = save(&next, &saved.snapshot.revision, None, &authority, sink).unwrap();
        assert_eq!(retried.snapshot.settings, next);
        assert_eq!(fs::read_to_string(index).unwrap(), LEGACY);
        assert_eq!(fs::read(backup).unwrap(), b"other backup");
    });
}
