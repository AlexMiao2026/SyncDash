//! Exercise archive publication through the same Compare and selected Apply used by the desktop.

use super::*;
use crate::model::plan::{Action, Op, Plan, Side};
use crate::model::table::TableKind;
use crate::run::{e2e, local};

mod protection;

struct Fixture {
    job: Job,
    source: Arc<MemVfs>,
    target: Arc<MemVfs>,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        // Hash-cache keys survive a test process, including for in-memory roots.
        let tag = format!("{tag}-{}", getrandom::u64().unwrap());
        let directory = std::env::temp_dir().join(format!("syncdash-refresh-{tag}"));
        std::fs::create_dir(&directory).unwrap();
        Self {
            job: Job {
                mode: "sync".into(),
                archive: Some(directory.join("archive.jsonl")),
                ..e2e::bare_job()
            },
            source: Arc::new(MemVfs::new(&format!("{tag}-source"))),
            target: Arc::new(MemVfs::new(&format!("{tag}-target"))),
        }
    }

    fn path(&self) -> &std::path::Path {
        self.job.archive.as_deref().unwrap()
    }

    fn compare(&self) -> crate::run::CompareOutcome {
        local::compare_resolved(
            &self.job,
            &(self.source.clone() as Arc<dyn Vfs>),
            &(self.target.clone() as Arc<dyn Vfs>),
            &RunCtx::null(),
        )
        .unwrap()
    }

    fn apply(&self, plan: &Plan, selected: &[Op]) {
        let (transcript, context) = e2e::watched();
        let result = local::apply_resolved(
            &self.job,
            plan,
            selected,
            &(self.source.clone() as Arc<dyn Vfs>),
            &(self.target.clone() as Arc<dyn Vfs>),
            None,
            false,
            std::time::Instant::now(),
            &context,
        );
        assert_eq!(result.errors, 0, "{}", transcript.text());
        assert_eq!(result.done, selected.len() as u64);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let directory = self.path().parent().unwrap();
        for file in std::fs::read_dir(directory).unwrap().flatten() {
            let _ = std::fs::remove_file(file.path());
        }
        let _ = std::fs::remove_dir(directory);
    }
}

#[test]
fn a_partial_apply_never_makes_a_deferred_or_late_addition_a_deletion() {
    let fixture = Fixture::new("partial");
    fixture.source.seed_bytes("a", b"selected", 10);
    fixture.source.seed_bytes("b", b"deferred", 20);
    let initial = fixture.compare().plan;
    assert_eq!(initial.ops.len(), 2);
    fixture.source.seed_bytes("c", b"late", 30);
    fixture.apply(&initial, &initial.ops[..1]);

    let archive = load_archive(fixture.path()).unwrap().unwrap();
    assert_eq!(archive.entries.len(), 1);
    assert_eq!(archive.entries[0].path().as_str(), "a");
    let next = fixture.compare();
    assert_eq!(next.plan.ops.len(), 2);
    assert!(next
        .plan
        .ops
        .iter()
        .all(|op| op.action == Action::Copy && op.side == Side::Target));
    assert!(matches_snapshots(
        &archive.header,
        &next.source.header,
        &next.target.header,
        false
    )
    .unwrap());
    assert!(!matches_snapshots(
        &archive.header,
        &next.target.header,
        &next.source.header,
        false
    )
    .unwrap());
}

#[test]
fn a_deferred_update_keeps_its_baseline_and_two_sided_conflicts_stay_out() {
    let fixture = Fixture::new("old");
    for root in [&fixture.source, &fixture.target] {
        root.seed_bytes("pending", b"old", 10);
        root.seed_bytes("conflict", b"agreed", 10);
    }
    fixture.apply(&fixture.compare().plan, &[]);
    fixture.source.seed_bytes("pending", b"edit", 30);
    fixture.source.seed_bytes("conflict", b"ours", 30);
    fixture.target.seed_bytes("conflict", b"theirs", 30);
    fixture.source.seed_bytes("active", b"selected", 20);
    let plan = fixture.compare().plan;
    let active = plan.ops.iter().find(|op| op.path == "active").unwrap();
    fixture.apply(&plan, std::slice::from_ref(active));
    let next = fixture.compare().plan;
    let update = next.ops.iter().find(|op| op.path == "pending").unwrap();
    assert_eq!(update.action, Action::Update);
    assert_eq!(update.side, Side::Target);
    let archive = load_archive(fixture.path()).unwrap().unwrap();
    assert!(archive
        .entries
        .iter()
        .all(|entry| entry.path().as_str() != "conflict"));
    let conflict = next.ops.iter().find(|op| op.path == "conflict").unwrap();
    assert_eq!(conflict.action, Action::Conflict);
    assert_eq!(conflict.reason, "both-changed");
}

#[test]
fn edit_vs_delete_stays_a_conflict_across_repeated_partial_applies() {
    let fixture = Fixture::new("edit-delete");
    for root in [&fixture.source, &fixture.target] {
        root.seed_bytes("left", b"agreed", 10);
        root.seed_bytes("right", b"agreed", 10);
    }
    fixture.apply(&fixture.compare().plan, &[]);
    let baseline = load_archive(fixture.path()).unwrap().unwrap().entries;
    fixture.source.seed_bytes("left", b"ours", 30);
    fixture.target.remove_file("left").unwrap();
    fixture.target.seed_bytes("right", b"theirs", 30);
    fixture.source.remove_file("right").unwrap();
    fixture.source.seed_bytes("deferred", b"pending", 20);

    for selected in ["first", "second"] {
        fixture.source.seed_bytes(selected, b"active", 20);
        let plan = fixture.compare().plan;
        let active = plan.ops.iter().find(|op| op.path == selected).unwrap();
        fixture.apply(&plan, std::slice::from_ref(active));
        let next = fixture.compare().plan;
        assert_eq!(next.header.conflict_count, 2);
        assert_eq!(next.ops.len(), 3);
        let archive = load_archive(fixture.path()).unwrap().unwrap();
        for old in &baseline {
            assert!(archive.entries.contains(old));
            let path = old.path().as_str();
            assert!(next
                .ops
                .iter()
                .any(|op| op.path == path && op.action == Action::Conflict));
        }
        assert!(fixture.target.stat("left").unwrap().is_none());
        assert!(fixture.source.stat("right").unwrap().is_none());
    }

    // Once the remaining edits are deleted too, the old baseline must expire.
    fixture.source.remove_file("left").unwrap();
    fixture.target.remove_file("right").unwrap();
    let resolved = fixture.compare().plan;
    assert_eq!(resolved.ops.len(), 1);
    assert_eq!(resolved.ops[0].path, "deferred");
    fixture.apply(&resolved, &resolved.ops);
    let archive = load_archive(fixture.path()).unwrap().unwrap();
    assert!(!archive.entries.iter().any(|row| baseline.contains(row)));
}

#[test]
fn an_edit_outside_the_sample_windows_cannot_be_deleted_or_overwritten() {
    let fixture = Fixture::new("sampled");
    let mut bytes = vec![1u8; 8 * 1024 * 1024];
    for root in [&fixture.source, &fixture.target] {
        root.seed_bytes("large", &bytes, 10);
    }
    fixture.apply(&fixture.compare().plan, &[]);
    bytes[1024 * 1024] = 2;
    fixture.source.seed_bytes("large", &bytes, 5_010);
    fixture.target.remove_file("large").unwrap();
    let deleted = fixture.compare().plan;
    assert_eq!(deleted.ops.len(), 1);
    assert_eq!(deleted.ops[0].action, Action::Conflict);

    bytes[1024 * 1024] = 1;
    bytes[0] = 3;
    fixture.target.seed_bytes("large", &bytes, 6_010);
    let changed = fixture.compare().plan;
    assert_eq!(changed.ops.len(), 1);
    assert_eq!(changed.ops[0].action, Action::Conflict);
}

#[test]
fn changing_target_refuses_the_previous_pairs_archive() {
    let fixture = Fixture::new("retarget");
    fixture.source.seed_bytes("new", b"agreed", 10);
    let plan = fixture.compare().plan;
    fixture.apply(&plan, &plan.ops);
    let before = std::fs::read(fixture.path()).unwrap();
    let other = Arc::new(MemVfs::new("empty")) as Arc<dyn Vfs>;
    let error = local::compare_resolved(
        &fixture.job,
        &(fixture.source.clone() as Arc<dyn Vfs>),
        &other,
        &RunCtx::null(),
    )
    .err()
    .expect("must refuse deletion attribution against a new root");
    assert!(error.to_string().contains("different root pair"));
    assert_eq!(std::fs::read(fixture.path()).unwrap(), before);
}

#[test]
fn an_unbound_archive_is_ignored_then_preserved_byte_for_byte() {
    let fixture = Fixture::new("legacy");
    fixture.source.seed_bytes("new", b"only here", 10);
    let mut old = fixture.compare().source;
    old.header.kind = TableKind::Archive;
    let mut bytes = Vec::new();
    old.write_to(&mut bytes).unwrap();
    std::fs::write(fixture.path(), &bytes).unwrap();
    let compare = fixture.compare();
    assert!(!matches_snapshots(
        &old.header,
        &compare.source.header,
        &compare.target.header,
        false
    )
    .unwrap());
    assert_eq!(compare.plan.ops.len(), 1);
    assert_eq!(compare.plan.ops[0].action, Action::Copy);
    assert_eq!(std::fs::read(fixture.path()).unwrap(), bytes);
    fixture.apply(&compare.plan, &compare.plan.ops);
    let backup = std::fs::read_dir(fixture.path().parent().unwrap())
        .unwrap()
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .ends_with(".unbound.backup")
        })
        .unwrap();
    assert_eq!(std::fs::read(backup.path()).unwrap(), bytes);
    fixture.target.remove_file("new").unwrap();
    assert_eq!(fixture.compare().plan.ops[0].action, Action::Delete);
}

#[test]
fn unread_subtrees_and_name_collisions_cannot_establish_agreement() {
    let fixture = Fixture::new("unread");
    for root in [&fixture.source, &fixture.target] {
        root.seed_bytes("docs/a", b"keep out", 10);
        root.seed_bytes("docs-old/b", b"agreed", 10);
        root.seed_bytes("twin", b"one", 10);
        root.seed_bytes("music/agreed", b"under a late collision", 10);
    }
    fixture.source.seed_bytes("TWIN", b"two", 10);
    let mut compared = fixture.compare();
    // A second spelling can appear between Compare and the post-Apply scans.
    fixture.source.seed_bytes("MUSIC/other", b"late", 10);
    compared.source = fixture.compare().source;
    compared
        .target
        .header
        .unread_paths
        .push(crate::foundation::path::RootRelativePath::try_from("DOCS").unwrap());
    agreement::reconcile(
        &fixture.job,
        &compared.plan,
        &mut compared.source,
        &compared.target,
        None,
        &Default::default(),
    );
    let rows: Vec<_> = compared
        .source
        .entries
        .iter()
        .map(|entry| entry.path().as_str())
        .collect();
    assert_eq!(rows, ["docs-old", "docs-old/b"]);
}

#[test]
fn failed_target_refresh_leaves_the_archive_unchanged_and_reports_the_side() {
    let fixture = Fixture::new("disconnect");
    let plan = fixture.compare().plan;
    fixture.apply(&plan, &[]);
    let before = std::fs::read(fixture.path()).unwrap();
    fixture.source.seed_bytes("late", b"unverified", 10);
    let (ctx, events) = RunCtx::collecting();
    assert!(!refresh_archive_with(
        &fixture.job,
        &plan,
        &(fixture.source.clone() as Arc<dyn Vfs>),
        &crate::run::scan_opts(&fixture.job),
        &ctx,
        &Default::default(),
        |_| Err(io::Error::new(
            io::ErrorKind::ConnectionReset,
            "disconnected"
        )),
    ));
    assert_eq!(std::fs::read(fixture.path()).unwrap(), before);
    assert!(events
        .lock()
        .unwrap()
        .iter()
        .any(|ev| matches!(ev, ProgressEvent::Error {
        action, side, ..
    } if action == "archive-scan" && side == "target")));
}
