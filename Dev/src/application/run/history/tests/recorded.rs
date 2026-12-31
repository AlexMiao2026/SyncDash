//! Replay sanitized run indexes in isolation. Supplying bindings directly keeps migration
//! independent of both the machine's job registry and its live log directory.

use super::super::paths::random_record_id;
use super::super::repository::history_at;
use super::{
    migrate_current_schema_locked, LegacyRunRecord, LocalRoot, RunArtifacts, RunKind, INDEX_FILE,
    RECORD_A, RUNLOG_LEGACY_INDEX_FILE, RUNLOG_SCHEMA_FILE,
};
use std::collections::{HashMap, HashSet};
use std::fs;

const WINDOWS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/recorded/windows-history.ndjson"
));
const MACOS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/recorded/macos-legacy.ndjson"
));

pub(super) fn with_index(index: &str, test: impl FnOnce(&LocalRoot)) {
    let parent = std::env::temp_dir().canonicalize().unwrap();
    let path = parent.join(format!("syncdash-history-{}", random_record_id().unwrap()));
    fs::create_dir(&path).unwrap();
    fs::write(path.join(INDEX_FILE), index).unwrap();
    test(&LocalRoot::open(path.clone()).unwrap());
    assert_eq!(path.canonicalize().unwrap(), path);
    fs::remove_dir_all(path).unwrap();
}

#[test]
fn current_history_filters_before_limiting_and_retains_failed_runs() {
    with_index(WINDOWS, |root| {
        let all = history_at(root, None, usize::MAX).unwrap();
        assert_eq!(all.len(), 93);
        assert_eq!(
            all.iter().filter(|r| r.kind == RunKind::Compare).count(),
            76
        );
        assert_eq!(all.iter().filter(|r| r.cancelled).count(), 2);
        assert_eq!(all.iter().filter(|r| r.errors > 0).count(), 7);
        assert!(matches!(
            &all.last().unwrap().artifacts,
            RunArtifacts::LegacyFile { file_name } if file_name == "detail-001.jsonl"
        ));
        let failed = all.iter().find(|r| r.errors == 2075).unwrap();
        assert_eq!((failed.done, failed.skipped), (4806, 4));
        assert_eq!(failed.artifacts.run_id(), Some("20000101-000000-run-001"));

        let recent = history_at(root, Some("job-01"), 3).unwrap();
        let times: Vec<_> = recent.iter().map(|r| r.ts_ms).collect();
        assert_eq!(times, [82_000, 56_000, 52_000]);
    });
}

#[test]
fn legacy_migration_preserves_each_outcome_and_only_binds_known_jobs() {
    with_index(MACOS, |root| {
        let bindings = HashMap::from([("job-01".to_owned(), RECORD_A.to_owned())]);
        migrate_current_schema_locked(root, &bindings).unwrap();
        let backup = root.display_path().join(RUNLOG_LEGACY_INDEX_FILE);
        assert_eq!(fs::read_to_string(backup).unwrap(), MACOS);

        let all = history_at(root, None, usize::MAX).unwrap();
        assert_eq!(all.len(), 84);
        assert_eq!(all.iter().filter(|r| r.cancelled).count(), 6);
        assert_eq!(all.iter().filter(|r| r.kind == RunKind::Apply).count(), 25);
        let mut ids = HashSet::new();
        for (record, line) in all.iter().rev().zip(MACOS.lines()) {
            let old: LegacyRunRecord = serde_json::from_str(line).unwrap();
            assert!(ids.insert(&record.record_id));
            assert_eq!(record.subject.job_name, old.job);
            let registered = old.job == "job-01";
            assert_eq!(
                record.subject.registered_job_id(),
                registered.then_some(RECORD_A)
            );
            assert_eq!(record.subject.target_index, registered.then_some(0));
            assert_eq!(record.artifacts.run_id(), old.run_id.as_deref());
            assert_eq!(record.ts_ms, old.ts_ms);
            assert_eq!(record.ops_found, old.ops_found);
            assert_eq!(record.cancelled, old.cancelled);
            assert_eq!(record.finished, old.finished);
            assert_eq!(record.done, old.done);
            assert_eq!(record.skipped, old.skipped);
            assert_eq!(record.errors, old.errors);
            assert_eq!(record.warnings, old.warnings);
            assert_eq!(record.bytes, old.bytes);
            assert_eq!(record.elapsed_ms, old.elapsed_ms);
        }
    });
}

#[test]
fn mixed_generations_are_rejected_before_publishing_a_backup_or_schema() {
    let mixed = format!("{MACOS}{WINDOWS}");
    with_index(&mixed, |root| {
        let error = migrate_current_schema_locked(root, &HashMap::new()).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("mixes current and legacy"));
        let dir = root.display_path();
        assert_eq!(fs::read_to_string(dir.join(INDEX_FILE)).unwrap(), mixed);
        assert!(!dir.join(RUNLOG_LEGACY_INDEX_FILE).exists());
        assert!(!dir.join(RUNLOG_SCHEMA_FILE).exists());
    });
}
