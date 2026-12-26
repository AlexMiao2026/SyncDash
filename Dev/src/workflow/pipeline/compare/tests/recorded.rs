//! Replay observations and decisions saved by the desktop. Never use these plans for Apply.

use std::collections::HashMap;

use serde::Deserialize;

use super::super::evidence::{evidence_with_identical_rows, identical_page, row_meta, RowMeta};
use super::super::{compare, CompareOptions};
use crate::model::plan::{Action, Op, PlanHeader, PriorEntry, Side};
use crate::model::table::{ObservedEntry, TableArtifact, TableHeader};
use crate::pipeline::guard::stats::{stat_plan, PlanStats};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    header: TableHeader,
    entries: Vec<ObservedEntry>,
}

impl Snapshot {
    fn validated(self) -> TableArtifact {
        TableArtifact::new(self.header, self.entries).unwrap()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedPlan {
    header: PlanHeader,
    ops: Vec<Op>,
    metas: Vec<Option<RowMeta>>,
    identical_count: u64,
    identical_bytes: u64,
    mtime_window_ms: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    source: Snapshot,
    target: Snapshot,
    compare_options: CompareOptions,
    plan: RecordedPlan,
}

fn fixture(name: &str) -> Case {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/recorded")
        .join(name);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn replay(name: &str, newly_blocked: u64) -> PlanStats {
    let case = fixture(name);
    let source = case.source.validated();
    let target = case.target.validated();
    let mut saved = case.plan;
    let options = case.compare_options;
    assert_eq!(options.mtime_window_ms, saved.mtime_window_ms);
    let plan = compare(&source, &target, &saved.header.mode, None, false, &options);
    let (facts, index) = evidence_with_identical_rows(&source, &target, &plan.ops, &options);

    saved.header.generated_at_ms = plan.header.generated_at_ms;
    saved.header.conflict_count += newly_blocked;
    assert_eq!(
        serde_json::to_value(&plan.header).unwrap(),
        serde_json::to_value(&saved.header).unwrap()
    );
    assert_eq!(facts.identical_count, saved.identical_count);
    assert_eq!(facts.identical_bytes, saved.identical_bytes);
    for offset in [0, 3, saved.identical_count as usize] {
        assert_eq!(
            index.page("", offset, 3),
            identical_page(&source, &target, &options, "", offset, 3)
        );
    }

    // Aliasing changes lexical ties. Match by path and check execution order independently.
    assert_eq!(saved.ops.len(), saved.metas.len());
    let mut expected: HashMap<_, _> = saved
        .ops
        .into_iter()
        .zip(saved.metas)
        .map(|(op, meta)| (op.path.clone(), (op, meta)))
        .collect();
    assert_eq!(expected.len(), plan.ops.len());
    assert_eq!(facts.metas.len(), plan.ops.len());
    let mut blocked = 0;
    for (op, measured) in plan.ops.iter().zip(facts.metas) {
        let (mut original, meta) = expected
            .remove(&op.path)
            .expect("unexpected or duplicate path");
        assert_eq!(measured, row_meta(&original, meta.as_ref()), "{}", op.path);
        match original.action {
            Action::Copy if original.hash.is_none() => {
                // This build must never repeat the historical blind copy.
                let file = file_at(&source, &op.path);
                assert!(file.identity.is_unreadable());
                assert!(!op.action.is_executable());
                original.action = Action::Conflict;
                original.reason = "evidence-unavailable (content unreadable on one side)".into();
                blocked += 1;
            }
            Action::Update | Action::Chmod => {
                // The old plan lacks the predecessor. Check every new field
                // against the saved losing-side snapshot, never the new plan.
                assert!(original.prior.is_none());
                let observed = match original.side {
                    Side::Source => &source,
                    Side::Target => &target,
                };
                let file = file_at(observed, &original.path);
                original.prior = Some(Box::new(PriorEntry::File {
                    size: file.size,
                    mtime_ms: file.mtime_ms,
                    hash: file.identity.plan_hash(),
                    file_id: file.file_system_id.clone(),
                    mode: file.mode,
                }));
            }
            Action::Delete => {
                // These older plans omitted the digest guarding the removal.
                assert!(original.hash.is_none());
                original.hash = file_at(&target, &op.path).identity.plan_hash();
                assert!(original.hash.is_some());
            }
            _ => {}
        }
        assert_eq!(
            serde_json::to_value(op).unwrap(),
            serde_json::to_value(original).unwrap()
        );
    }
    assert!(expected.is_empty());
    assert_eq!(blocked, newly_blocked);
    for pair in plan.ops.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        assert!(a.action.plan_rank() <= b.action.plan_rank());
        if a.action == Action::DeleteDir && b.action == Action::DeleteDir {
            assert!(a.path.matches('/').count() >= b.path.matches('/').count());
        } else if a.action.plan_rank() == b.action.plan_rank() {
            assert!(a.path < b.path);
        }
    }
    stat_plan(&plan.ops)
}

fn file_at<'a>(table: &'a TableArtifact, path: &str) -> &'a crate::model::table::ObservedFile {
    table
        .entries
        .iter()
        .filter_map(ObservedEntry::as_file)
        .find(|f| f.path.as_str() == path)
        .unwrap()
}

#[test]
fn windows_mirror_moves_and_deletes_do_not_inflate_transfer_bytes() {
    let stats = replay("windows-mirror.json", 0);
    assert_eq!(stats.source.write_bytes, 0);
    let side = stats.target;
    assert_eq!((side.moves, side.copies, side.updates), (2, 27, 30));
    assert_eq!((side.deletes, side.delete_dirs), (11, 10));
    assert_eq!(side.write_bytes, 712_263_085);
}

#[test]
fn windows_unreadable_source_copies_are_now_report_only() {
    let stats = replay("windows-unreadable.json", 9);
    assert_eq!(stats.conflicts, 9);
    assert_eq!(stats.target.copies, 26);
    assert_eq!(stats.target.write_bytes, 702_742_574);
}

#[test]
fn macos_unreadable_twins_stay_out_of_writes_and_identical_pages() {
    let stats = replay("macos-conflicts.json", 0);
    assert_eq!(stats.conflicts, 503);
    assert_eq!(stats.target.write_bytes, 0);
    assert_eq!(stats.source.write_bytes, 0);
}
