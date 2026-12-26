//! Surviving a process restart.
//!
//! After a restart an immutable result is still viewable but its execution authority is expired,
//! because the filesystem evidence it was proven against is no longer known to be current. These
//! also pin that the random 128-bit result_id prevents a run-number collision across restarts, and
//! that a stored result this build cannot validate is set aside at startup: never restored, never
//! deleted, reported with its reason, and without keeping the results that do validate from opening.

mod performance;

use std::io::Write as _;
use std::path::PathBuf;

use crate::contracts::compare::{
    CompareExecutionExpiryReasonDto, CompareIdentity, CompareScopeExecutionStatusDto,
    CompareWorkspaceLookupDto,
};

use super::super::super::model::set_aside::SetAsideCompareResult;
use super::super::super::persistence::{INDEX_CHECKSUM_DOMAIN, RESULT_CHECKSUM_DOMAIN};
use super::super::super::state::HOT_RESULT_CACHE_CAPACITY;
use super::super::*;
use super::fixtures::*;

struct TestDirectory(std::path::PathBuf);

impl TestDirectory {
    fn new(label: &str) -> Self {
        let token = crate::secure_random::random_hex::<8>("test directory").unwrap();
        let path = std::env::temp_dir().join(format!(
            "syncdash-compare-results-{label}-{}-{token}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Opens a store this build wrote and left intact, which must open whole.
fn open(directory: &TestDirectory) -> CompareResultRepository {
    let (repository, set_aside) = CompareResultRepository::open_at(directory.0.clone()).unwrap();
    assert!(set_aside.is_empty(), "nothing is set aside: {set_aside:?}");
    repository
}

/// Opens a store a test damaged, which must still open.
fn open_after_damage(
    directory: &TestDirectory,
) -> (CompareResultRepository, Vec<SetAsideCompareResult>) {
    CompareResultRepository::open_at(directory.0.clone())
        .expect("a stored result that fails validation must not stop the repository from opening")
}

fn artifact_path(directory: &TestDirectory, result: &CompareIdentity) -> PathBuf {
    directory
        .0
        .join("results")
        .join(format!("{}.jsonl", result.result_id))
}

fn set_aside_path(directory: &TestDirectory, result_id: &str) -> PathBuf {
    directory
        .0
        .join("set-aside")
        .join(format!("{result_id}.jsonl"))
}

/// Rewrites an artifact's manifest line, then re-seals the artifact's footer and the index record,
/// so the store reads as one another build wrote whole rather than as a damaged one.
fn rewrite_manifest(
    directory: &TestDirectory,
    result: &CompareIdentity,
    rewrite: impl FnOnce(&str) -> String,
) {
    const FOOTER_PREFIX: &str = r#"{"record":"checksum","checksum":""#;
    const FOOTER_SUFFIX: &str = r#""}"#;
    let artifact = artifact_path(directory, result);
    let text = std::fs::read_to_string(&artifact).unwrap();
    let mut lines = text.lines().map(str::to_owned).collect::<Vec<_>>();
    let footer = lines.pop().unwrap();
    let previous_checksum = footer
        .strip_prefix(FOOTER_PREFIX)
        .and_then(|rest| rest.strip_suffix(FOOTER_SUFFIX))
        .unwrap()
        .to_owned();
    lines[0] = rewrite(&lines[0]);
    let body = lines
        .iter()
        .map(|line| format!("{line}\n"))
        .collect::<String>();
    let mut hasher = blake3::Hasher::new();
    hasher.update(RESULT_CHECKSUM_DOMAIN);
    hasher.update(body.as_bytes());
    let checksum = hasher.finalize().to_hex().to_string();
    std::fs::write(
        &artifact,
        format!("{body}{FOOTER_PREFIX}{checksum}{FOOTER_SUFFIX}\n"),
    )
    .unwrap();

    let index_path = directory.0.join("index.json");
    let index = std::fs::read_to_string(&index_path).unwrap();
    let index = index.replacen(&previous_checksum, &checksum, 1);
    let (head, state) = index.split_once(r#","state":"#).unwrap();
    let schema = head.split_once(r#","checksum":"#).unwrap().0;
    let state = state.strip_suffix("}\n").unwrap();
    let mut hasher = blake3::Hasher::new();
    hasher.update(INDEX_CHECKSUM_DOMAIN);
    hasher.update(state.as_bytes());
    let index_checksum = hasher.finalize().to_hex();
    std::fs::write(
        &index_path,
        format!("{schema},\"checksum\":\"{index_checksum}\",\"state\":{state}}}\n"),
    )
    .unwrap();
}

#[test]
fn identical_review_and_plan_survive_hot_reads_and_cold_restore() {
    let directory = TestDirectory::new("identical-review");
    let repository = open(&directory);
    let result = recordings(110);
    let identity = result.owner.identity.clone();
    let review = |repository: &CompareResultRepository| {
        let page = repository
            .identical_page(&identity, "  SESSION 001  ", 2, 3)
            .unwrap();
        assert_eq!(page.total, 8);
        assert_eq!(page.rows.len(), 3);
        for (row, index) in page.rows.iter().zip([103_u64, 104, 106]) {
            assert_eq!(
                row.path,
                format!("Recordings/Session 001/Track {index:05}.wav")
            );
            assert_eq!(row.size, 65_536 + index);
            assert_eq!(row.source_mtime_ms, 1_700_000_000_000 + index as i64);
            assert_eq!(row.target_mtime_ms, row.source_mtime_ms);
            assert!(!row.mtime_outside_window);
        }
        let retained = repository.require_exact(&identity).unwrap();
        let plan = serde_json::to_value(retained.plan()).unwrap();
        assert_eq!(plan["ops"].as_array().unwrap().len(), 22);
        assert_eq!(plan["metas"].as_array().unwrap().len(), 22);
        assert_eq!(plan["identical_count"], 88);
        plan
    };
    publish(&repository, result);
    let hot = review(&repository);
    drop(repository);
    assert_eq!(review(&open(&directory)), hot);
}

#[test]
fn current_and_legacy_update_proofs_restore_for_review_only() {
    use syncdash::model::plan::{Action, Plan, PriorEntry};

    for legacy in [false, true] {
        let directory = TestDirectory::new("stored-update");
        let mut result = recordings(1);
        let identity = result.owner.identity.clone();
        let op = &mut std::sync::Arc::make_mut(&mut result.plan.operations)[0];
        assert_eq!(op.action, Action::Update);
        if legacy {
            op.prior = None;
        } else {
            let Some(PriorEntry::File { hash, .. }) = op.prior.as_deref_mut() else {
                panic!("missing predecessor");
            };
            *hash = Some("a".repeat(64));
            op.hash = Some("b".repeat(64));
        }
        let expected = serde_json::to_value(&*op).unwrap();
        result.plan_digest = Plan::digest_parts(&result.plan.header, &result.plan.operations);
        publish(&open(&directory), result);

        let repository = open(&directory);
        let retained = repository.require_exact(&identity).unwrap();
        assert_eq!(
            serde_json::to_value(&retained.plan().ops[0]).unwrap(),
            expected
        );
        assert!(repository.get_fresh_exact(&identity).is_err());
    }
}

#[test]
fn durable_result_restores_after_restart_but_execution_is_expired() {
    let directory = TestDirectory::new("restart");
    let result = identity("job-a", 0, "revision-a", 1);
    {
        let repository = open(&directory);
        publish(&repository, version("job-a", "A", 0, "revision-a", 1));
    }

    let repository = open(&directory);
    assert!(repository.store.lock().unwrap().versions_by_id.is_empty());
    let restored = repository
        .restore_workspace("job-a", 0, "revision-a")
        .unwrap();
    assert!(matches!(
        restored,
        CompareWorkspaceLookupDto::Found { workspace }
            if workspace.plan.owner.identity == result
                && matches!(
                    workspace.execution_status,
                    CompareScopeExecutionStatusDto::Expired {
                        reason: CompareExecutionExpiryReasonDto::ApplicationRestarted,
                        ..
                    }
                )
    ));
    assert!(repository.get_fresh_exact(&result).is_err());
}

#[test]
fn stable_result_id_prevents_run_number_collision_after_restart() {
    let directory = TestDirectory::new("run-id-collision");
    let older = identity("job-a", 0, "revision-a", 1);
    {
        let repository = open(&directory);
        publish(&repository, version("job-a", "A", 0, "revision-a", 1));
    }

    let repository = open(&directory);
    let mut newer_version = version("job-a", "A", 0, "revision-a", 1);
    newer_version.owner.identity.result_id = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee".into();
    let newer = newer_version.owner.identity.clone();
    publish(&repository, newer_version);

    assert_eq!(older.compare_run_id, newer.compare_run_id);
    assert_ne!(older.result_id, newer.result_id);
    assert!(repository.get_exact(&older).unwrap().is_some());
    assert_eq!(
        repository
            .latest_for("job-a", 0, "revision-a")
            .unwrap()
            .unwrap()
            .identity(),
        &newer
    );
}

#[test]
fn hot_cache_eviction_never_changes_durable_retention() {
    let directory = TestDirectory::new("hot-cache");
    let repository = open(&directory);
    for run_id in 1..=6 {
        publish(
            &repository,
            version(
                &format!("job-{run_id}"),
                &format!("Job {run_id}"),
                0,
                &format!("revision-{run_id}"),
                run_id,
            ),
        );
    }
    {
        let store = repository.store.lock().unwrap();
        assert_eq!(store.retained_identities_by_id.len(), 6);
        assert_eq!(store.versions_by_id.len(), HOT_RESULT_CACHE_CAPACITY);
    }
    assert!(repository
        .get_exact(&identity("job-1", 0, "revision-1", 1))
        .unwrap()
        .is_some());
    assert_eq!(
        repository
            .store
            .lock()
            .unwrap()
            .retained_identities_by_id
            .len(),
        6
    );
}

#[test]
fn durable_forget_survives_restart_without_resurrecting_an_older_latest() {
    let directory = TestDirectory::new("forget");
    let older = identity("job-a", 0, "revision-a", 1);
    let latest = identity("job-a", 0, "revision-a", 2);
    {
        let repository = open(&directory);
        publish(&repository, version("job-a", "A", 0, "revision-a", 1));
        publish(&repository, version("job-a", "A", 0, "revision-a", 2));
        assert!(matches!(
            repository.forget(&latest).unwrap(),
            CompareResultForgetOutcome::Forgotten {
                cleanup_warning: None
            }
        ));
    }

    let repository = open(&directory);
    assert!(repository.get_exact(&older).unwrap().is_some());
    assert!(repository.get_exact(&latest).unwrap().is_none());
    assert!(matches!(
        repository
            .restore_workspace("job-a", 0, "revision-a")
            .unwrap(),
        CompareWorkspaceLookupDto::Missing { .. }
    ));
}

#[test]
fn corrupt_artifact_is_set_aside_and_never_restored() {
    let directory = TestDirectory::new("corrupt");
    let corrupt = identity("job-a", 0, "revision-a", 1);
    let intact = identity("job-b", 0, "revision-b", 2);
    {
        let repository = open(&directory);
        publish(&repository, version("job-a", "A", 0, "revision-a", 1));
        publish(&repository, version("job-b", "B", 0, "revision-b", 2));
    }
    let artifact = artifact_path(&directory, &corrupt);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&artifact)
        .unwrap()
        .write_all(b"{}\n")
        .unwrap();
    let damaged = std::fs::read(&artifact).unwrap();

    let (repository, set_aside) = open_after_damage(&directory);
    let [entry] = set_aside.as_slice() else {
        panic!("exactly the damaged result is set aside: {set_aside:?}");
    };
    assert_eq!(entry.result_id, corrupt.result_id);
    assert_eq!(entry.job_name.as_deref(), Some("A"));
    assert!(
        entry.reason.contains("after its checksum footer"),
        "{}",
        entry.reason
    );
    let moved_to = set_aside_path(&directory, &corrupt.result_id);
    assert_eq!(entry.moved_to.as_deref(), Some(moved_to.as_path()));
    assert_eq!(
        std::fs::read(&moved_to).unwrap(),
        damaged,
        "the bytes are moved, not rewritten"
    );
    assert!(!artifact.exists());
    assert!(repository.get_exact(&corrupt).unwrap().is_none());
    assert!(repository.get_fresh_exact(&corrupt).is_err());
    assert!(matches!(
        repository
            .restore_workspace("job-a", 0, "revision-a")
            .unwrap(),
        CompareWorkspaceLookupDto::Missing { .. }
    ));
    assert!(matches!(
        repository
            .restore_workspace("job-b", 0, "revision-b")
            .unwrap(),
        CompareWorkspaceLookupDto::Found { .. }
    ));
    drop(repository);

    let repository = open(&directory);
    assert!(repository.get_exact(&corrupt).unwrap().is_none());
    assert!(repository.get_exact(&intact).unwrap().is_some());
}

/// The stored results that stopped SyncDash on 2026-11-17 were intact artifacts written before
/// the unread-subtree fields existed (bf58826, 2026-08-07). Their manifests lack exactly these
/// fields, which this build fills with defaults, so re-encoding cannot reproduce the stored bytes
/// and the plan digest no longer covers the header a reader sees.
#[test]
fn result_written_before_the_unread_fields_is_set_aside_naming_them() {
    const PLAN_HEADER_UNREAD_FIELDS: &str = r#","source_unread_paths":[],"target_unread_paths":[],"source_unread_entries":0,"target_unread_entries":0"#;
    const TABLE_HEADER_UNREAD_FIELD: &str = r#","unread_paths":[]"#;
    let directory = TestDirectory::new("before-unread");
    let result = identity("job-a", 0, "revision-a", 1);
    {
        let repository = open(&directory);
        publish(&repository, version("job-a", "A", 0, "revision-a", 1));
    }
    // Re-sealing an unchanged manifest leaves a store that opens whole, so the rewrite below
    // changes nothing but the manifest's shape, as on the stores that failed.
    rewrite_manifest(&directory, &result, str::to_owned);
    drop(open(&directory));
    rewrite_manifest(&directory, &result, |manifest| {
        assert_eq!(manifest.matches(PLAN_HEADER_UNREAD_FIELDS).count(), 1);
        assert_eq!(manifest.matches(TABLE_HEADER_UNREAD_FIELD).count(), 2);
        manifest
            .replacen(PLAN_HEADER_UNREAD_FIELDS, "", 1)
            .replace(TABLE_HEADER_UNREAD_FIELD, "")
    });

    let (repository, set_aside) = open_after_damage(&directory);
    let [entry] = set_aside.as_slice() else {
        panic!("the older result is set aside: {set_aside:?}");
    };
    for field in [
        "plan_header.source_unread_paths",
        "plan_header.target_unread_paths",
        "plan_header.source_unread_entries",
        "plan_header.target_unread_entries",
        "source_header.unread_paths",
        "target_header.unread_paths",
    ] {
        assert!(entry.reason.contains(field), "{}", entry.reason);
    }
    assert!(
        entry.reason.contains("older SyncDash build"),
        "{}",
        entry.reason
    );
    assert!(repository.get_exact(&result).unwrap().is_none());
}

#[test]
fn field_this_build_does_not_read_is_named_when_its_result_is_set_aside() {
    let directory = TestDirectory::new("unknown-field");
    let result = identity("job-a", 0, "revision-a", 1);
    {
        let repository = open(&directory);
        publish(&repository, version("job-a", "A", 0, "revision-a", 1));
    }
    rewrite_manifest(&directory, &result, |manifest| {
        let revision = r#""config_revision":"revision-a""#;
        assert_eq!(manifest.matches(revision).count(), 1);
        manifest.replacen(revision, &format!(r#"{revision},"written_by":"later""#), 1)
    });

    let (repository, set_aside) = open_after_damage(&directory);
    let [entry] = set_aside.as_slice() else {
        panic!("the result is set aside: {set_aside:?}");
    };
    assert!(
        entry
            .reason
            .contains("has the field(s) identity.written_by that this build does not read"),
        "{}",
        entry.reason
    );
    assert!(repository.get_exact(&result).unwrap().is_none());
}

#[test]
fn indexed_result_whose_artifact_is_missing_is_dropped_at_startup() {
    let directory = TestDirectory::new("missing");
    let result = identity("job-a", 0, "revision-a", 1);
    {
        let repository = open(&directory);
        publish(&repository, version("job-a", "A", 0, "revision-a", 1));
    }
    std::fs::remove_file(artifact_path(&directory, &result)).unwrap();

    let (repository, set_aside) = open_after_damage(&directory);
    let [entry] = set_aside.as_slice() else {
        panic!("the missing result is reported: {set_aside:?}");
    };
    assert_eq!(entry.result_id, result.result_id);
    assert!(entry.moved_to.is_none());
    assert!(entry.reason.contains("is missing"), "{}", entry.reason);
    assert!(repository.get_exact(&result).unwrap().is_none());
    drop(repository);
    open(&directory);
}

/// An interrupted set-aside leaves the index already rewritten and the artifact not yet moved. The
/// next startup must finish the move, not delete the bytes as an uncommitted publication, and not
/// refuse to open.
#[test]
fn unindexed_artifact_that_fails_validation_is_set_aside_rather_than_deleted() {
    let directory = TestDirectory::new("unindexed");
    let intact = identity("job-a", 0, "revision-a", 1);
    {
        let repository = open(&directory);
        publish(&repository, version("job-a", "A", 0, "revision-a", 1));
    }
    let stray_id = "0123456789abcdef0123456789abcdef";
    let stray = directory
        .0
        .join("results")
        .join(format!("{stray_id}.jsonl"));
    let stray_bytes = b"{\"record\":\"manifest\"}\n";
    std::fs::write(&stray, stray_bytes).unwrap();

    let (repository, set_aside) = open_after_damage(&directory);
    let [entry] = set_aside.as_slice() else {
        panic!("exactly the stray artifact is set aside: {set_aside:?}");
    };
    assert_eq!(entry.result_id, stray_id);
    assert_eq!(entry.job_name, None);
    let moved_to = set_aside_path(&directory, stray_id);
    assert_eq!(entry.moved_to.as_deref(), Some(moved_to.as_path()));
    assert_eq!(std::fs::read(&moved_to).unwrap(), stray_bytes);
    assert!(!stray.exists());
    assert!(repository.get_exact(&intact).unwrap().is_some());
}

/// The equality window a comparison used is part of its evidence, not a constant the window can
/// look up. `run` widens it for a backend whose timestamps are coarser than the policy floor — an
/// FTP LIST root reports whole minutes — and every surface that draws a "newer" or "drifted" cue
/// has to be told that number, or it will contradict the verdict the same result carries. It must
/// therefore survive the artifact round trip as faithfully as the operations do.
#[test]
fn the_effective_mtime_window_is_published_and_survives_a_restart() {
    let directory = TestDirectory::new("mtime-window");
    let widened = syncdash::pipeline::compare::CompareOptions {
        mtime_window_ms: 60_000,
        ..Default::default()
    };
    {
        let repository = open(&directory);
        publish(
            &repository,
            version_with_compare_options("job-a", "A", 0, "revision-a", 1, widened),
        );
        let retained = repository
            .get_exact(&identity("job-a", 0, "revision-a", 1))
            .unwrap()
            .unwrap();
        assert_eq!(
            retained.plan().mtime_window_ms,
            60_000,
            "a live result publishes the window its comparison applied"
        );
    }

    let repository = open(&directory);
    let restored = repository
        .restore_workspace("job-a", 0, "revision-a")
        .unwrap();
    let CompareWorkspaceLookupDto::Found { workspace } = restored else {
        panic!("the published result must restore");
    };
    assert_eq!(
        workspace.plan.mtime_window_ms, 60_000,
        "the widened window must not decay to the policy floor across a restart"
    );
}
