use super::recorded::with_index;
use super::{
    migrate_current_schema_locked, test_apply_record, write_current_index, LocalRoot, RunArtifacts,
    RunRecord, INDEX_FILE, RECORD_A, RECORD_B, RUNLOG_LEGACY_INDEX_FILE, RUNLOG_SCHEMA_FILE,
    SUMMARY_FILE,
};
use crate::foundation::names::{APP_LOG_FILE, RUNLOG_RUN_FILE};
use crate::run::history::codec::IndexReferences;
use crate::run::history::migration::with_index_lock;
use crate::run::history::retention::{prune_at, sweep_orphans};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

const LEGACY_OP: &str = r#"{"op":{"path":"a","side":"target","action":"copy","reason":"new"}}"#;
const LEGACY_ERROR: &str =
    r#"{"err":{"path":"a","side":"target","action":"copy","message":"denied"}}"#;
const FIRST: &str = "19700101-000000-001-job-apply-123-1";
const SECOND: &str = "19700101-000000-001-job-apply-123-2";

fn write_directory(root: &LocalRoot, record: &RunRecord) -> PathBuf {
    let path = root.display_path().join(record.artifacts.run_id().unwrap());
    fs::create_dir(&path).unwrap();
    fs::write(path.join(SUMMARY_FILE), serde_json::to_vec(record).unwrap()).unwrap();
    path
}

fn assert_protected(root: &LocalRoot, records: &[RunRecord]) {
    let index = root.display_path().join(INDEX_FILE);
    write_current_index(root.display_path(), records);
    let before = fs::read(&index).unwrap();
    assert!(with_index_lock(root, |root| prune_at(root, 1, 1)).is_err());
    assert_eq!(fs::read(index).unwrap(), before);
}

#[test]
fn marked_index_rejects_invalid_and_shared_references_before_any_delete() {
    with_index("", |root| {
        let first = test_apply_record(RECORD_A, FIRST, true);
        let path = write_directory(root, &first);
        let mut other = test_apply_record(RECORD_B, SECOND, true);
        other.schema += 1;
        assert_protected(root, &[first.clone(), other]);
        let mut shared = test_apply_record(RECORD_B, FIRST, true);
        shared.ts_ms = i64::MAX;
        assert_protected(root, &[first.clone(), shared]);
        let duplicate = test_apply_record(RECORD_A, SECOND, true);
        assert_protected(root, &[first, duplicate]);
        assert!(path.join(SUMMARY_FILE).is_file());
    });
}

#[test]
fn indexed_cleanup_rejects_foreign_paths_mismatched_summaries_and_unknown_children() {
    with_index("", |root| {
        let foreign = test_apply_record(RECORD_A, "unrelated", true);
        let unrelated = write_directory(root, &foreign);
        assert_protected(root, &[foreign]);
        assert!(unrelated.join(SUMMARY_FILE).is_file());

        let record = test_apply_record(RECORD_A, FIRST, true);
        let mut summary = record.clone();
        summary.record_id = RECORD_B.to_owned();
        let path = write_directory(root, &summary);
        assert_protected(root, std::slice::from_ref(&record));
        summary = record.clone();
        summary.schema += 1;
        fs::write(
            path.join(SUMMARY_FILE),
            serde_json::to_vec(&summary).unwrap(),
        )
        .unwrap();
        assert_protected(root, std::slice::from_ref(&record));
        fs::write(
            path.join(SUMMARY_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        fs::write(path.join("personal.txt"), b"keep").unwrap();
        assert_protected(root, &[record]);
        assert_eq!(fs::read(path.join("personal.txt")).unwrap(), b"keep");
        assert!(path.join(SUMMARY_FILE).is_file());
    });
}

#[test]
fn legacy_cleanup_only_removes_the_original_timestamp_and_sanitized_job_file() {
    let legacy = r#"{"ts_ms":9,"job":"a b","kind":"apply","done":1,"skipped":0,"errors":0,"bytes":0,"elapsed_ms":5,"cancelled":false,"detail":"9-a_b.jsonl"}"#;
    with_index(legacy, |root| {
        let path = root.display_path();
        fs::write(path.join("9-a_b.jsonl"), LEGACY_OP).unwrap();
        migrate_current_schema_locked(root, &HashMap::new()).unwrap();
        let migrated = fs::read_to_string(path.join(INDEX_FILE)).unwrap();
        let mut row = super::parse_current_record(migrated.trim(), "legacy row").unwrap();
        for name in [APP_LOG_FILE, RUNLOG_LEGACY_INDEX_FILE, "9-other.jsonl"] {
            let file = path.join(name);
            if !file.exists() {
                fs::write(&file, b"keep").unwrap();
            }
            let before = fs::read(&file).unwrap();
            row.artifacts = RunArtifacts::LegacyFile {
                file_name: name.to_owned(),
            };
            assert_protected(root, std::slice::from_ref(&row));
            assert_eq!(fs::read(file).unwrap(), before);
        }
        fs::write(path.join(INDEX_FILE), &migrated).unwrap();
        fs::write(path.join("9-a_b.jsonl"), b"personal").unwrap();
        assert_eq!(prune_at(root, 1, 0).unwrap(), 0);
        assert_eq!(fs::read(path.join("9-a_b.jsonl")).unwrap(), b"personal");
        assert_eq!(fs::read_to_string(path.join(INDEX_FILE)).unwrap(), migrated);
        fs::write(path.join("9-a_b.jsonl"), LEGACY_OP).unwrap();
        assert_eq!(prune_at(root, 1, 0).unwrap(), 1);
        assert!(!path.join("9-a_b.jsonl").exists());
        assert_eq!(
            fs::read_to_string(path.join(RUNLOG_LEGACY_INDEX_FILE)).unwrap(),
            legacy
        );
    });
}

#[test]
fn orphan_sweep_requires_a_current_summary_and_unreferenced_identity() {
    with_index("", |root| {
        let mut invalid = test_apply_record(RECORD_A, FIRST, true);
        invalid.schema += 1;
        let bad = write_directory(root, &invalid);
        let valid = test_apply_record(RECORD_B, SECOND, true);
        let orphan = write_directory(root, &valid);
        let mut indexed = IndexReferences::default();
        indexed
            .insert(&test_apply_record(RECORD_B, FIRST, true))
            .unwrap();
        sweep_orphans(root, &indexed, i64::MAX).unwrap();
        assert!(orphan.is_dir());
        sweep_orphans(root, &IndexReferences::default(), i64::MAX).unwrap();
        assert!(bad.join(SUMMARY_FILE).is_file());
        assert!(!orphan.exists());
    });
}

#[test]
fn size_cap_drops_only_the_oldest_owned_directory() {
    with_index("", |root| {
        let first = test_apply_record(RECORD_A, FIRST, true);
        let second = test_apply_record(RECORD_B, SECOND, true);
        let old = write_directory(root, &first);
        let kept = write_directory(root, &second);
        fs::File::create(old.join(RUNLOG_RUN_FILE))
            .unwrap()
            .set_len(1024 * 1024)
            .unwrap();
        write_current_index(root.display_path(), &[first, second]);
        assert_eq!(prune_at(root, 0, 1).unwrap(), 1);
        assert!(!old.exists());
        assert!(kept.join(SUMMARY_FILE).is_file());
        let index = fs::read_to_string(root.display_path().join(INDEX_FILE)).unwrap();
        assert_eq!(
            super::parse_current_record(index.trim(), "kept")
                .unwrap()
                .record_id,
            RECORD_B
        );
    });
}

#[test]
fn migration_does_not_relabel_a_summary_for_another_directory() {
    let legacy = r#"{"ts_ms":1,"job":"job","kind":"apply","done":1,"skipped":0,"errors":0,"bytes":0,"elapsed_ms":5,"cancelled":false,"run_id":"19700101-000000-001-job-apply-123-2"}"#;
    with_index("", |root| {
        let dir = root.display_path().join(FIRST);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(SUMMARY_FILE), legacy).unwrap();
        assert!(migrate_current_schema_locked(root, &HashMap::new()).is_err());
        assert_eq!(fs::read_to_string(dir.join(SUMMARY_FILE)).unwrap(), legacy);
        assert!(!root.display_path().join(RUNLOG_SCHEMA_FILE).exists());
    });
}

#[cfg(unix)]
#[test]
fn symlinked_artifacts_are_never_removed_or_followed() {
    use std::os::unix::fs::symlink;

    with_index("", |root| {
        let outside = root.display_path().join("sentinel");
        fs::write(&outside, b"keep").unwrap();
        let mut record = test_apply_record(RECORD_A, FIRST, true);
        let path = write_directory(root, &record);
        let stream = path.join(RUNLOG_RUN_FILE);
        symlink(&outside, &stream).unwrap();
        assert_protected(root, std::slice::from_ref(&record));
        sweep_orphans(root, &IndexReferences::default(), i64::MAX).unwrap();
        assert!(stream.is_symlink());
        assert!(path.join(SUMMARY_FILE).is_file());

        let flat = root.display_path().join("1-job.jsonl");
        symlink(&outside, &flat).unwrap();
        record.artifacts = RunArtifacts::LegacyFile {
            file_name: "1-job.jsonl".into(),
        };
        assert_protected(root, &[record]);
        assert!(flat.is_symlink());
        assert_eq!(fs::read(outside).unwrap(), b"keep");
    });
}

#[test]
fn pending_runs_survive_both_age_and_size_limits_until_publication() {
    with_index("", |root| {
        let pending = test_apply_record(RECORD_A, FIRST, false);
        let path = write_directory(root, &pending);
        fs::File::create(path.join(RUNLOG_RUN_FILE))
            .unwrap()
            .set_len(2 * 1024 * 1024)
            .unwrap();
        sweep_orphans(root, &IndexReferences::default(), i64::MAX).unwrap();
        assert!(path.join(SUMMARY_FILE).is_file());
        write_current_index(root.display_path(), &[pending]);
        assert_eq!(prune_at(root, 1, 1).unwrap(), 0);
        assert!(path.join(RUNLOG_RUN_FILE).is_file());
    });
}

#[test]
fn expired_records_recover_after_an_interruption_without_removing_backups() {
    use crate::foundation::names::RUNLOG_LEGACY_SUMMARY_FILE;
    with_index("", |root| {
        let first = test_apply_record(RECORD_A, FIRST, true);
        let second = test_apply_record(RECORD_B, SECOND, true);
        let dir = write_directory(root, &first);
        let backup = dir.join(RUNLOG_LEGACY_SUMMARY_FILE);
        fs::write(&backup, b"original").unwrap();
        fs::create_dir(root.display_path().join(SECOND)).unwrap();
        write_current_index(root.display_path(), &[first.clone(), second.clone()]);
        assert_eq!(prune_at(root, 1, 1).unwrap(), 2);
        assert_eq!(fs::read(&backup).unwrap(), b"original");
        assert!(!dir.join(SUMMARY_FILE).exists());
        assert!(root.display_path().join(SECOND).is_dir());

        // Replay an index left behind after the details were already retired.
        write_current_index(root.display_path(), &[first, second]);
        assert_eq!(prune_at(root, 1, 1).unwrap(), 2);
        assert_eq!(fs::read(&backup).unwrap(), b"original");
        assert_eq!(fs::read(root.display_path().join(INDEX_FILE)).unwrap(), b"");
    });
}

#[test]
fn same_second_legacy_runs_remain_readable_but_cannot_authorize_removal() {
    let legacy = r#"{"ts_ms":1,"job":"job","kind":"remote-apply","done":1,"skipped":0,"errors":0,"bytes":0,"elapsed_ms":5,"cancelled":false,"run_id":"19700101-000000-job-remote-apply"}"#;
    let index = format!("{legacy}\n{legacy}\n");
    with_index(&index, |root| {
        let dir = root.display_path().join("19700101-000000-job-remote-apply");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(SUMMARY_FILE), legacy).unwrap();
        migrate_current_schema_locked(root, &HashMap::new()).unwrap();
        let records = crate::run::history::repository::history_at(root, None, 10).unwrap();
        assert_eq!(records.len(), 2);
        assert_ne!(records[0].record_id, records[1].record_id);
        assert!(prune_at(root, 1, 0).is_err());
        assert!(dir.join(SUMMARY_FILE).is_file());
        assert_eq!(
            fs::read_to_string(root.display_path().join(RUNLOG_LEGACY_INDEX_FILE)).unwrap(),
            index
        );
    });
}

#[test]
fn publication_separates_an_unterminated_index_line_from_the_next_record() {
    use crate::run::history::recording::append_index;
    use crate::run::history::repository::history_at;
    let first = test_apply_record(RECORD_A, FIRST, true);
    let row = serde_json::to_string(&first).unwrap();
    with_index(&row, |root| {
        migrate_current_schema_locked(root, &HashMap::new()).unwrap();
        let mut second = test_apply_record(RECORD_B, SECOND, false);
        write_directory(root, &second);
        let dir = root
            .open_directory(&crate::foundation::path::RootRelativeDir::try_from(SECOND).unwrap())
            .unwrap();
        second.finished = true;
        append_index(root, &second, Some(&dir));
        let records = history_at(root, None, 10).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].record_id, RECORD_B);
        let raw = fs::read_to_string(root.display_path().join(SECOND).join(SUMMARY_FILE)).unwrap();
        assert!(
            super::parse_current_record(&raw, "published summary")
                .unwrap()
                .finished
        );
    });
}

#[test]
fn destination_validation_reads_both_generations_without_writing_or_migrating() {
    use crate::foundation::names::RUNLOG_INDEX_LOCK_FILE;
    use crate::run::history::{prune_log_dir, validate_log_dir};

    let legacy = r#"{"ts_ms":9,"job":"job","kind":"apply","done":1,"skipped":0,"errors":0,"bytes":0,"elapsed_ms":5,"cancelled":false,"detail":"9-job.jsonl"}"#;
    with_index(legacy, |root| {
        let path = root.display_path();
        let missing = path.join("missing");
        validate_log_dir(&missing).unwrap();
        assert_eq!(prune_log_dir(&missing, 1, 0).unwrap(), 0);
        assert!(!missing.exists());
        validate_log_dir(path).unwrap();
        assert_eq!(fs::read_to_string(path.join(INDEX_FILE)).unwrap(), legacy);
        for name in [
            RUNLOG_SCHEMA_FILE,
            RUNLOG_LEGACY_INDEX_FILE,
            RUNLOG_INDEX_LOCK_FILE,
        ] {
            assert!(!path.join(name).exists());
        }
        fs::write(path.join(RUNLOG_SCHEMA_FILE), "2\n").unwrap();
        assert!(validate_log_dir(path).is_err());
        let mut current = test_apply_record(RECORD_A, FIRST, true);
        write_current_index(path, std::slice::from_ref(&current));
        validate_log_dir(path).unwrap();
        fs::write(path.join(RUNLOG_SCHEMA_FILE), "999\n").unwrap();
        assert!(validate_log_dir(path).is_err());
        current.schema += 1;
        write_current_index(path, std::slice::from_ref(&current));
        assert!(validate_log_dir(path).is_err());
        current.schema -= 1;
        write_directory(root, &current);
        write_current_index(path, &[current]);
        assert_eq!(prune_log_dir(path, 1, 0).unwrap(), 1);
        assert!(!path.join(FIRST).exists());
        validate_log_dir(path).unwrap();
    });
}

#[cfg(unix)]
#[test]
fn cleanup_rejects_a_symlinked_log_root() {
    use crate::run::history::{prune_log_dir, validate_log_dir};
    use std::os::unix::fs::symlink;
    with_index("", |root| {
        let folder = root.display_path().join("logs");
        let alias = root.display_path().join("alias");
        fs::create_dir(&folder).unwrap();
        symlink(&folder, &alias).unwrap();
        write_current_index(&folder, &[test_apply_record(RECORD_A, FIRST, true)]);
        let before = fs::read(folder.join(INDEX_FILE)).unwrap();
        assert!(validate_log_dir(&alias).is_err());
        assert!(prune_log_dir(&alias, 1, 0).is_err());
        assert_eq!(fs::read(folder.join(INDEX_FILE)).unwrap(), before);
    });
}

#[test]
fn unverified_legacy_bytes_never_evict_an_older_directory() {
    with_index("", |root| {
        let first = test_apply_record(RECORD_A, FIRST, true);
        let older = write_directory(root, &first);
        let stream = older.join(RUNLOG_RUN_FILE);
        fs::File::create(&stream)
            .unwrap()
            .set_len(1024 * 1024 - 2048)
            .unwrap();
        let mut other = test_apply_record(RECORD_B, SECOND, true);
        other.ts_ms = 2;
        other.artifacts = RunArtifacts::LegacyFile {
            file_name: "2-job.jsonl".into(),
        };
        let file = root.display_path().join("2-job.jsonl");
        let index = root.display_path().join(INDEX_FILE);
        write_current_index(root.display_path(), &[first, other]);
        let before = fs::read(&index).unwrap();

        let foreign = format!(
            "{LEGACY_OP}\n{{\"op\":{{\"personal\":true}}}}\n{}",
            "x".repeat(4096)
        );
        fs::write(&file, &foreign).unwrap();
        assert!(prune_at(root, 0, 1).is_err());
        assert_eq!(fs::read(&index).unwrap(), before);
        assert_eq!(fs::read_to_string(&file).unwrap(), foreign);
        assert!(stream.is_file());

        let valid = format!("{LEGACY_OP}\n{LEGACY_ERROR}\n").repeat(32);
        fs::write(&file, &valid).unwrap();
        assert_eq!(prune_at(root, 0, 1).unwrap(), 1);
        assert!(!older.exists());
        assert_eq!(fs::read_to_string(&file).unwrap(), valid);
        let kept = fs::read_to_string(index).unwrap();
        assert_eq!(
            super::parse_current_record(kept.trim(), "kept")
                .unwrap()
                .record_id,
            RECORD_B
        );
    });
}

#[test]
fn flat_stream_validation_requires_the_original_operation_or_error_fields() {
    use crate::run::history::storage::verify_legacy_stream;
    with_index("", |root| {
        let path = root.display_path().join("1-job.jsonl");
        let check = |input: &str| {
            fs::write(&path, input).unwrap();
            verify_legacy_stream(&fs::File::open(&path).unwrap())
        };
        for valid in [
            "",
            LEGACY_OP,
            LEGACY_ERROR,
            r#"{"op":{"side":"source","action":"move","path":"new","from":"old","size":5,"mtime_ms":-1,"hash":"hash","link":"target","mode":420,"reason":"moved"}}"#,
        ] {
            check(valid).unwrap();
        }
        for invalid in [
            r#"{"op":{}}"#,
            r#"{"op":{"personal":true}}"#,
            r#"{"err":{"personal":true}}"#,
            r#"{"op":{"path":"a","side":"target","action":"copy","reason":"x","extra":1}}"#,
            r#"{"op":{"path":"a","side":"target","action":"copy","reason":"x","mode":"yes"}}"#,
            r#"{"op":{"path":"a","side":"elsewhere","action":"copy","reason":"x"}}"#,
            r#"{"op":{"path":"a","side":"source","action":"erase","reason":"x"}}"#,
            r#"{"err":{"path":"a","side":"target","action":"copy","message":1}}"#,
            r#"{"err":{"path":"a","side":"target","action":"copy","message":"x","more":"y"}}"#,
        ] {
            assert!(check(invalid).is_err(), "{invalid}");
        }
    });
}

#[test]
fn destination_without_an_index_checks_summaries_without_publishing_a_migration() {
    use crate::foundation::names::RUNLOG_LEGACY_SUMMARY_FILE;
    use crate::run::history::validate_log_dir;
    with_index("", |root| {
        let path = root.display_path();
        fs::remove_file(path.join(INDEX_FILE)).unwrap();
        let dir = path.join("19700101-000000-job-apply");
        fs::create_dir(&dir).unwrap();
        let summary = dir.join(SUMMARY_FILE);
        let foreign = r#"{"personal":true}"#;
        fs::write(&summary, foreign).unwrap();
        assert!(validate_log_dir(path).is_err());
        assert_eq!(fs::read_to_string(&summary).unwrap(), foreign);
        let legacy = r#"{"ts_ms":9,"job":"job","kind":"apply","done":1,"skipped":0,"errors":0,"bytes":0,"elapsed_ms":5,"cancelled":false,"run_id":"19700101-000000-job-apply"}"#;
        fs::write(&summary, legacy).unwrap();
        validate_log_dir(path).unwrap();
        assert_eq!(fs::read_to_string(&summary).unwrap(), legacy);
        assert!(!dir.join(RUNLOG_LEGACY_SUMMARY_FILE).exists());
        assert!(!path.join(INDEX_FILE).exists());
        assert!(!path.join(RUNLOG_SCHEMA_FILE).exists());
        fs::write(path.join(RUNLOG_SCHEMA_FILE), "2\n").unwrap();
        assert!(validate_log_dir(path).is_err());
    });
}
