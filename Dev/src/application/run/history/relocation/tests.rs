use super::*;
use crate::foundation::names::{
    APP_LOG_FILE, RUNLOG_INDEX_FILE as INDEX, RUNLOG_LEGACY_INDEX_FILE, RUNLOG_LEGACY_SUMMARY_FILE,
    RUNLOG_RUN_FILE, RUNLOG_SCHEMA_FILE, RUNLOG_SUMMARY_FILE,
};
use crate::model::event::{LogLevel, ProgressEvent};
use crate::run::history::migration::migrate_current_schema_locked;
use crate::run::history::model::{RunKind, RunSubject, RUN_RECORD_SCHEMA};
use crate::run::history::paths::{random_record_id, run_directory_stem};
use crate::run::history::recording::pending_record;
use crate::run::history::repository::{history_at, history_merged_at};
use std::fs;

fn with_roots(test: impl FnOnce(&Path, &Path)) {
    let parent = std::env::temp_dir().canonicalize().unwrap();
    let root = parent.join(format!("syncdash-mig-{}", random_record_id().unwrap()));
    let (old, new) = (root.join("old"), root.join("new"));
    fs::create_dir(&root).unwrap();
    for dir in [&old, &new] {
        fs::create_dir(dir).unwrap();
        fs::write(
            dir.join(RUNLOG_SCHEMA_FILE),
            format!("{RUN_RECORD_SCHEMA}\n"),
        )
        .unwrap();
    }
    test(&old, &new);
    assert_eq!(root.canonicalize().unwrap(), root);
    fs::remove_dir_all(root).unwrap();
}

fn record(ts: i64, job: &str) -> RunRecord {
    let subject = RunSubject::registered(job, &format!("{:032x}", 1), 0);
    let id = format!("{}-1-1", run_directory_stem(ts, job, "apply"));
    let mut record = pending_record(&format!("{ts:032x}"), &subject, RunKind::Apply, ts, &id, 0);
    record.finished = true;
    record
}

fn write_details(dir: &Path, record: &RunRecord) {
    let folder = dir.join(record.artifacts.run_id().unwrap());
    fs::create_dir(&folder).unwrap();
    fs::write(
        folder.join(RUNLOG_SUMMARY_FILE),
        serde_json::to_vec(record).unwrap(),
    )
    .unwrap();
    fs::write(folder.join(RUNLOG_RUN_FILE), b"details\n").unwrap();
}

fn write_index(dir: &Path, records: &[RunRecord]) {
    let text = records
        .iter()
        .map(|r| format!("{}\n", serde_json::to_string(r).unwrap()))
        .collect::<String>();
    fs::write(dir.join(INDEX), text).unwrap();
}

fn app_event(ts_ms: u64) -> ProgressEvent {
    ProgressEvent::Log {
        ts_ms,
        level: LogLevel::Info,
        scope: "test".into(),
        message: "started".into(),
    }
}

fn event(ts_ms: u64) -> String {
    format!("{}\n", serde_json::to_string(&app_event(ts_ms)).unwrap())
}

#[test]
fn migrate_moves_dirs_and_skips_collisions() {
    with_roots(|old, new| {
        let a = record(10, "a");
        let b = record(20, "b");
        write_details(old, &a);
        write_details(old, &b);
        write_index(old, &[a.clone(), b.clone()]);
        let collision = new.join(b.artifacts.run_id().unwrap());
        fs::create_dir(&collision).unwrap();
        fs::write(collision.join("keep"), "mine").unwrap();
        fs::create_dir(old.join("notes")).unwrap();
        fs::write(old.join("notes/private"), "private").unwrap();
        fs::write(old.join("other.jsonl"), "private").unwrap();
        fs::create_dir(old.join("20260101-000000-a-apply")).unwrap();

        let report = migrate_log_dir(old, new);
        assert_eq!(
            (report.moved, report.skipped, report.failed),
            (2, 1, 0),
            "{report:?}"
        );
        assert_eq!(fs::read_to_string(collision.join("keep")).unwrap(), "mine");
        assert!(old.join(b.artifacts.run_id().unwrap()).is_dir());
        assert!(!old.join(a.artifacts.run_id().unwrap()).exists());
        assert_eq!(
            fs::read(
                new.join(a.artifacts.run_id().unwrap())
                    .join(RUNLOG_RUN_FILE)
            )
            .unwrap(),
            b"details\n"
        );
        let root = LocalRoot::open(new.to_owned()).unwrap();
        let runs = history_merged_at(&root, None, 10).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].record_id, a.record_id);
        assert!(runs[0].finished);
        let retained = history_at(&LocalRoot::open(old.to_owned()).unwrap(), None, 10).unwrap();
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].record_id, b.record_id);
        for name in ["notes/private", "other.jsonl", "20260101-000000-a-apply"] {
            assert!(old.join(name).exists());
            assert!(!new.join(name).exists());
        }
    });
}

#[test]
fn migrate_merges_index_in_time_order() {
    with_roots(|old, new| {
        let mut records = [record(10, "a"), record(30, "a"), record(20, "b")];
        for r in &mut records {
            r.artifacts = RunArtifacts::Unavailable;
        }
        write_index(old, &records[..2]);
        write_index(new, &records[2..]);
        let report = migrate_log_dir(old, new);
        assert_eq!((report.moved, report.failed), (1, 0), "{report:?}");
        let root = LocalRoot::open(new.to_owned()).unwrap();
        let records = history_at(&root, None, 10).unwrap();
        assert_eq!(
            records.iter().map(|r| r.ts_ms).collect::<Vec<_>>(),
            [30, 20, 10]
        );
        assert!(!old.join(INDEX).exists());
    });
}

#[test]
fn duplicate_record_identity_cannot_rebind_an_existing_run() {
    with_roots(|old, new| {
        let source = record(10, "a");
        let destination = record(10, "b");
        write_details(old, &source);
        write_index(old, std::slice::from_ref(&source));
        write_index(new, &[destination]);
        let original = fs::read(new.join(INDEX)).unwrap();
        let report = migrate_log_dir(old, new);
        assert_eq!(
            (report.moved, report.skipped, report.failed),
            (0, 1, 0),
            "{report:?}"
        );
        assert_eq!(fs::read(new.join(INDEX)).unwrap(), original);
        assert!(old.join(INDEX).is_file());
        assert!(old.join(source.artifacts.run_id().unwrap()).is_dir());
        assert!(!new.join(source.artifacts.run_id().unwrap()).exists());
    });
}

#[test]
fn migration_merges_the_opened_application_log_in_timestamp_order() {
    with_roots(|old, new| {
        let sink = crate::obs::logging::AppLogSink::open(old, LogLevel::Info);
        fs::write(old.join(APP_LOG_FILE), event(30) + &event(10)).unwrap();
        fs::write(new.join(APP_LOG_FILE), event(20)).unwrap();
        let report = sink
            .reconfigure_after(new, LogLevel::Info, || migrate_log_dir(old, new))
            .unwrap();
        assert_eq!((report.moved, report.failed), (1, 0), "{report:?}");
        assert_eq!(
            fs::read_to_string(new.join(APP_LOG_FILE)).unwrap(),
            event(10) + &event(20) + &event(30)
        );
        assert!(!old.join(APP_LOG_FILE).exists());
    });
}

#[test]
fn either_unreadable_or_invalid_stream_preserves_both_copies_and_source_details() {
    for name in [INDEX, APP_LOG_FILE] {
        for bad_source in [true, false] {
            for invalid in [b"\xff".as_slice(), br#"{"ts_ms":8,"unrelated":true}"#] {
                with_roots(|old, new| {
                    let (bad, good) = if bad_source { (old, new) } else { (new, old) };
                    let r = record(10, "a");
                    write_details(old, &r);
                    if name == INDEX {
                        write_index(good, std::slice::from_ref(&r));
                    } else {
                        fs::write(good.join(name), event(20)).unwrap();
                    }
                    fs::write(bad.join(name), invalid).unwrap();
                    let original = fs::read(good.join(name)).unwrap();
                    let report = migrate_log_dir(old, new);
                    assert_eq!(report.failed, 1, "{report:?}");
                    assert_eq!(fs::read(good.join(name)).unwrap(), original);
                    assert_eq!(fs::read(bad.join(name)).unwrap(), invalid);
                    assert!(old
                        .join(r.artifacts.run_id().unwrap())
                        .join(RUNLOG_RUN_FILE)
                        .is_file());
                });
            }
        }
    }
}

#[test]
fn unknown_files_and_mismatched_summaries_prevent_relocation() {
    with_roots(|old, new| {
        let r = record(10, "a");
        write_details(old, &r);
        write_index(old, std::slice::from_ref(&r));
        let name = r.artifacts.run_id().unwrap();
        let dir = old.join(name);
        fs::write(dir.join("private"), "keep").unwrap();
        assert_eq!(migrate_log_dir(old, new).failed, 1);
        assert_eq!(fs::read(dir.join("private")).unwrap(), b"keep");
        fs::remove_file(dir.join("private")).unwrap();
        let mut other = r.clone();
        other.record_id = format!("{:032x}", 99);
        fs::write(
            dir.join(RUNLOG_SUMMARY_FILE),
            serde_json::to_vec(&other).unwrap(),
        )
        .unwrap();
        assert_eq!(migrate_log_dir(old, new).failed, 1);
        assert!(old.join(INDEX).is_file());
        assert!(!new.join(INDEX).exists());
        assert!(!new.join(name).exists());
    });
}

#[test]
fn migrated_legacy_files_and_summary_backups_survive_relocation() {
    with_roots(|old, new| {
        let id = "19700101-000000-job-apply";
        let flat = r#"{"ts_ms":9,"job":"j","kind":"apply","done":1,"skipped":0,"errors":0,"bytes":0,"elapsed_ms":5,"cancelled":false,"detail":"9-j.jsonl"}"#;
        let summary = r#"{"ts_ms":10,"job":"job","kind":"apply","done":1,"skipped":0,"errors":0,"bytes":0,"elapsed_ms":5,"cancelled":false,"run_id":"19700101-000000-job-apply"}"#;
        let legacy = format!("{flat}\n{summary}\n");
        let detail = r#"{"op":{"path":"a","side":"target","action":"copy","reason":"new"}}"#;
        fs::remove_file(old.join(RUNLOG_SCHEMA_FILE)).unwrap();
        fs::write(old.join(INDEX), &legacy).unwrap();
        fs::write(old.join("9-j.jsonl"), detail.as_bytes()).unwrap();
        fs::create_dir(old.join(id)).unwrap();
        fs::write(old.join(id).join(RUNLOG_SUMMARY_FILE), summary).unwrap();
        let root = LocalRoot::open(old.to_owned()).unwrap();
        migrate_current_schema_locked(&root, &Default::default()).unwrap();

        let report = migrate_log_dir(old, new);
        assert_eq!((report.moved, report.failed), (3, 0), "{report:?}");
        assert_eq!(
            fs::read_to_string(old.join(RUNLOG_LEGACY_INDEX_FILE)).unwrap(),
            legacy
        );
        assert_eq!(
            fs::read_to_string(new.join(id).join(RUNLOG_LEGACY_SUMMARY_FILE)).unwrap(),
            summary
        );
        assert_eq!(fs::read(new.join("9-j.jsonl")).unwrap(), detail.as_bytes());
        assert_eq!(
            history_at(&LocalRoot::open(new.to_owned()).unwrap(), None, 10)
                .unwrap()
                .len(),
            2
        );
    });
}

#[test]
fn migrate_same_dir_is_noop_and_nested_roots_are_rejected_before_creation() {
    with_roots(|old, _| {
        fs::write(old.join(APP_LOG_FILE), event(10)).unwrap();
        let report = migrate_log_dir(old, old);
        assert_eq!((report.moved, report.skipped, report.failed), (0, 0, 0));
        assert_eq!(migrate_log_dir(old, &old.join("logs/new")).failed, 1);
        assert!(!old.join("logs").exists());
        assert_eq!(migrate_log_dir(old, old.parent().unwrap()).failed, 1);
        assert_eq!(
            fs::read_to_string(old.join(APP_LOG_FILE)).unwrap(),
            event(10)
        );
    });
}

#[cfg(unix)]
#[test]
fn aliases_and_linked_entries_do_not_redirect_log_writes() {
    use std::os::unix::fs::symlink;
    with_roots(|old, new| {
        fs::write(old.join(APP_LOG_FILE), event(10)).unwrap();
        let alias = new.join("alias");
        symlink(old, &alias).unwrap();
        assert_eq!(migrate_log_dir(old, &alias).moved, 0);
        let outside = new.join("other");
        fs::write(&outside, event(20)).unwrap();
        symlink(&outside, new.join(APP_LOG_FILE)).unwrap();
        let report = migrate_log_dir(old, new);
        assert_eq!(report.failed, 1, "{report:?}");
        assert_eq!(fs::read_to_string(&outside).unwrap(), event(20));
        assert_eq!(
            fs::read_to_string(old.join(APP_LOG_FILE)).unwrap(),
            event(10)
        );
        assert!(new.join(APP_LOG_FILE).is_symlink());
    });
}

#[test]
fn unfinished_and_unindexed_runs_remain_writable_in_the_old_root() {
    with_roots(|old, new| {
        let mut active = record(1, "open");
        active.finished = false;
        let mut pending = record(2, "pending");
        pending.finished = false;
        write_details(old, &active);
        write_details(old, &pending);
        pending.finished = true;
        write_index(old, std::slice::from_ref(&pending));
        let log = old
            .join(active.artifacts.run_id().unwrap())
            .join(RUNLOG_RUN_FILE);
        let mut writer = fs::OpenOptions::new().append(true).open(&log).unwrap();
        let report = migrate_log_dir(old, new);
        assert_eq!((report.moved, report.failed), (0, 0), "{report:?}");
        writer.write_all(b"more").unwrap();
        assert_eq!(fs::read(&log).unwrap(), b"details\nmore");
        assert!(!new.join(INDEX).exists());
        assert!(old.join(INDEX).is_file());
        assert!(!new.join(active.artifacts.run_id().unwrap()).exists());
        assert!(!new.join(pending.artifacts.run_id().unwrap()).exists());
    });
}

#[test]
fn a_stale_stream_or_late_target_cannot_overwrite_a_newer_file() {
    with_roots(|old, new| {
        let path = RootRelativePath::try_from(APP_LOG_FILE).unwrap();
        fs::write(old.join(APP_LOG_FILE), event(1)).unwrap();
        let source = LocalRoot::open(old.to_owned()).unwrap();
        let target = LocalRoot::open(new.to_owned()).unwrap();
        let original = Stream::read(&source, &path).unwrap();
        let absent = Stream::read(&target, &path).unwrap();
        for dir in [old, new] {
            fs::write(dir.join(APP_LOG_FILE), event(2)).unwrap();
        }
        assert!(original.retire(&source, &path).is_err());
        assert!(original.publish(&source, &path, &[]).is_err());
        assert!(absent.publish(&target, &path, &[]).is_err());
        for dir in [old, new] {
            assert_eq!(
                fs::read_to_string(dir.join(APP_LOG_FILE)).unwrap(),
                event(2)
            );
        }
    });
}

#[test]
fn detail_verification_detects_a_changed_copy_before_retiring_anything() {
    with_roots(|old, new| {
        let record = record(10, "a");
        write_details(old, &record);
        write_index(old, std::slice::from_ref(&record));
        let source = LocalRoot::open(old.to_owned()).unwrap();
        let target = LocalRoot::open(new.to_owned()).unwrap();
        let name = owned_run_directory(&record).unwrap();
        let detail = Detail::inspect(&source, &name, &record).unwrap().unwrap();
        detail
            .copy(&source, &target, &mut NewCopies::default())
            .unwrap();
        fs::write(new.join(name.as_str()).join(RUNLOG_SUMMARY_FILE), "changed").unwrap();
        assert!(detail.verify(&source, &target).is_err());
        assert!(old.join(INDEX).is_file());
        assert!(old.join(name.as_str()).join(RUNLOG_SUMMARY_FILE).is_file());
        assert!(old.join(name.as_str()).join(RUNLOG_RUN_FILE).is_file());
    });
}

#[test]
fn a_busy_destination_index_preserves_the_old_stream() {
    with_roots(|old, new| {
        write_index(old, &[record(10, "a")]);
        let target = LocalRoot::open(new.to_owned()).unwrap();
        let lock = target.open_lock_file(&index_lock_relative_path()).unwrap();
        lock.lock().unwrap();
        assert_eq!(migrate_log_dir(old, new).failed, 1);
        assert!(old.join(INDEX).is_file());
        assert!(!new.join(INDEX).exists());
    });
}

#[test]
fn live_app_log_writers_on_either_side_block_relocation_until_released() {
    use crate::obs::logging::AppLogSink;
    for active_source in [true, false] {
        with_roots(|old, new| {
            fs::write(old.join(APP_LOG_FILE), event(10)).unwrap();
            fs::write(new.join(APP_LOG_FILE), event(20)).unwrap();
            let active = if active_source { old } else { new };
            let writer = AppLogSink::open(active, LogLevel::Info);
            AppLogSink::validate_target(active, LogLevel::Info).unwrap();
            let report = migrate_log_dir(old, new);
            assert_eq!((report.moved, report.failed), (0, 1), "{report:?}");
            assert_eq!(
                fs::read_to_string(old.join(APP_LOG_FILE)).unwrap(),
                event(10)
            );
            assert_eq!(
                fs::read_to_string(new.join(APP_LOG_FILE)).unwrap(),
                event(20)
            );
            drop(writer);
            assert_eq!(migrate_log_dir(old, new).failed, 0);
            assert_eq!(
                fs::read_to_string(new.join(APP_LOG_FILE)).unwrap(),
                event(10) + &event(20)
            );
        });
    }
}

#[test]
fn invalid_app_log_target_does_not_switch_or_modify_the_existing_sink() {
    use crate::obs::logging::AppLogSink;
    use crate::obs::progress::ProgressSink;
    with_roots(|old, new| {
        let sink = AppLogSink::open(old, LogLevel::Info);
        let target = new.join(APP_LOG_FILE);
        let content = event(3) + "{\"ts_ms\":4,\"personal\":true}\n";
        fs::write(&target, &content).unwrap();
        assert!(AppLogSink::validate_target(new, LogLevel::Info).is_err());
        assert!(sink
            .reconfigure_after(new, LogLevel::Info, || panic!("must not start migration"))
            .is_err());
        sink.emit(app_event(10));
        assert_eq!(
            fs::read_to_string(old.join(APP_LOG_FILE)).unwrap(),
            event(10)
        );
        assert_eq!(fs::read_to_string(target).unwrap(), content);
    });
}

#[test]
fn an_exclusive_migration_lock_prevents_reopening_a_removed_log() {
    with_roots(|old, _| {
        let root = LocalRoot::open(old.to_owned()).unwrap();
        let lock = open_app_log_lock(&root).unwrap();
        lock.try_lock().unwrap();
        assert!(crate::obs::logging::AppLogSink::validate_target(old, LogLevel::Info).is_err());
        assert!(!old.join(APP_LOG_FILE).exists());
    });
}

#[test]
fn a_complete_final_event_without_a_newline_survives_the_next_append() {
    use crate::obs::logging::AppLogSink;
    use crate::obs::progress::ProgressSink;
    with_roots(|old, _| {
        fs::write(old.join(APP_LOG_FILE), event(1).trim_end()).unwrap();
        let sink = AppLogSink::open(old, LogLevel::Info);
        sink.emit(app_event(2));
        sink.emit(app_event(3));
        assert_eq!(
            fs::read_to_string(old.join(APP_LOG_FILE)).unwrap(),
            event(1) + &event(2) + &event(3)
        );
    });
}

#[test]
fn a_late_collision_keeps_the_conflict_and_releases_earlier_copies_for_retry() {
    with_roots(|old, new| {
        let source = LocalRoot::open(old.to_owned()).unwrap();
        let target = LocalRoot::open(new.to_owned()).unwrap();
        let mut rows = Vec::new();
        let mut details = Vec::new();
        for ts in [1, 2] {
            let name = format!("{ts}-job.jsonl");
            let mut run = record(ts, "job");
            run.artifacts = RunArtifacts::LegacyFile {
                file_name: name.clone(),
            };
            fs::write(old.join(&name), b"").unwrap();
            let name = owned_legacy_detail(&run, &name).unwrap();
            details.push(Detail::inspect(&source, &name, &run).unwrap().unwrap());
            rows.push(run);
        }
        write_index(old, &rows);
        let original = fs::read(old.join(INDEX)).unwrap();
        let index = Stream::read(&target, &index_relative_path()).unwrap();
        fs::write(new.join("2-job.jsonl"), "another file").unwrap();
        assert!(publish_history(&source, &target, &details, &index, &[]).is_err());
        assert_eq!(fs::read(old.join(INDEX)).unwrap(), original);
        assert!(!new.join(INDEX).exists());
        assert!(!new.join("1-job.jsonl").exists());
        assert_eq!(fs::read(new.join("2-job.jsonl")).unwrap(), b"another file");
        fs::rename(new.join("2-job.jsonl"), new.join("keep")).unwrap();
        let report = migrate_log_dir(old, new);
        assert_eq!((report.moved, report.failed), (3, 0), "{report:?}");
        assert_eq!(fs::read(new.join(INDEX)).unwrap(), original);
        assert_eq!(fs::read(new.join("keep")).unwrap(), b"another file");
    });
}

#[test]
fn rollback_keeps_a_replacement_even_if_its_bytes_match() {
    with_roots(|old, new| {
        let source = LocalRoot::open(old.to_owned()).unwrap();
        let target = LocalRoot::open(new.to_owned()).unwrap();
        let name = "1-job.jsonl";
        fs::write(old.join(name), b"").unwrap();
        let detail = Detail {
            directory: None,
            files: vec![RootRelativePath::try_from(name).unwrap()],
        };
        let mut copies = NewCopies::default();
        detail.copy(&source, &target, &mut copies).unwrap();
        fs::rename(new.join(name), new.join("previous")).unwrap();
        fs::write(new.join(name), b"").unwrap();
        assert!(copies.discard(&source, &target).is_err());
        assert!(new.join(name).exists());
        assert!(new.join("previous").exists());
        assert!(old.join(name).exists());
    });
}

#[test]
fn a_changed_target_index_blocks_rollback_of_potentially_referenced_details() {
    with_roots(|old, new| {
        let source = LocalRoot::open(old.to_owned()).unwrap();
        let target = LocalRoot::open(new.to_owned()).unwrap();
        let record = record(10, "job");
        let name = owned_run_directory(&record).unwrap();
        write_details(old, &record);
        let detail = Detail::inspect(&source, &name, &record).unwrap().unwrap();
        let index = Stream::read(&target, &index_relative_path()).unwrap();
        write_index(new, std::slice::from_ref(&record));
        let error = publish_history(&source, &target, &[detail], &index, &[]).unwrap_err();
        assert!(error.to_string().contains("Check the destination"));
        for dir in [old, new] {
            assert!(dir.join(name.as_str()).join(RUNLOG_SUMMARY_FILE).is_file());
        }
        assert_eq!(
            history_at(&target, None, 10).unwrap()[0].record_id,
            record.record_id
        );
    });
}
