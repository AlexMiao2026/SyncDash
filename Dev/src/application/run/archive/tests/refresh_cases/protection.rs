//! Exercise the entire Compare → selected Apply → archive path at weak scan tiers.

use super::*;

const MB: usize = 1024 * 1024;
const PATH: &str = "large.bin";
const TIME: i64 = 40_000;

fn populated(tag: &str, rigor: &str, reverse: bool) -> Fixture {
    let mut fixture = Fixture::new(tag);
    fixture.job.rigor = rigor.into();
    let (from, _) = roots(&fixture, reverse);
    let bytes = vec![42; 5 * MB];
    from.seed_bytes(PATH, &bytes, TIME);
    let plan = fixture.compare().plan;
    fixture.apply(&plan, &plan.ops);
    assert!(fixture.compare().plan.ops.is_empty());
    let archive = load_archive(fixture.path()).unwrap().unwrap();
    let entry = archive.entries[0].as_file().unwrap();
    assert_eq!(
        entry.transferred_digest,
        Some(Blake3Digest::hash_bytes(&bytes))
    );
    fixture
}

fn roots(fixture: &Fixture, reverse: bool) -> (&Arc<MemVfs>, &Arc<MemVfs>) {
    if reverse {
        (&fixture.target, &fixture.source)
    } else {
        (&fixture.source, &fixture.target)
    }
}

fn edit_outside_sample(to: &MemVfs) {
    let mut bytes = vec![42; 5 * MB];
    bytes[MB] ^= 1;
    to.seed_bytes(PATH, &bytes, TIME);
}

fn assert_conflict(plan: &Plan) {
    assert_eq!(plan.header.conflict_count, 1, "{:?}", plan.ops);
    assert!(plan
        .ops
        .iter()
        .any(|row| row.path == PATH && row.action == Action::Conflict));
    assert!(!plan
        .ops
        .iter()
        .any(|row| row.path == PATH && row.action.is_executable()));
}

#[test]
fn unpublished_edits_cannot_be_reclassified_as_safe_updates_after_a_failed_apply() {
    for (rigor, reverse) in [("standard", false), ("quick", true)] {
        let fixture = populated(&format!("stale-{rigor}"), rigor, reverse);
        let (from, to) = roots(&fixture, reverse);
        from.seed_bytes(PATH, b"new origin", TIME + 30_000);
        let plan = fixture.compare().plan;
        assert_eq!(plan.ops[0].action, Action::Update);
        let mut missing = plan.ops[0].clone();
        missing.prior = None;
        let source = fixture.source.clone() as Arc<dyn Vfs>;
        let target = fixture.target.clone() as Arc<dyn Vfs>;
        let refused = local::preflight_resolved(&fixture.job, &plan, &[missing], &source, &target);
        assert!(refused
            .blockers
            .iter()
            .any(|e| e.contains("replacement evidence")));
        edit_outside_sample(to);
        let old = std::fs::read(fixture.path()).unwrap();
        let (messages, ctx) = e2e::watched();
        let outcome = local::apply_resolved(
            &fixture.job,
            &plan,
            &plan.ops,
            &source,
            &target,
            None,
            false,
            std::time::Instant::now(),
            &ctx,
        );
        assert_eq!(outcome.errors, 1, "{}", messages.text());
        assert!(
            messages
                .text()
                .contains("destination changed after Compare"),
            "{}",
            messages.text()
        );
        assert_eq!(to.read_range(PATH, MB as u64, 1).unwrap(), [43]);
        assert_eq!(from.read_range(PATH, 0, 10).unwrap(), b"new origin");
        assert_eq!(old, std::fs::read(fixture.path()).unwrap());
        let next = fixture.compare().plan;
        assert_conflict(&next);
        assert_eq!(next.ops[0].reason, "content-changed-outside-sample");
    }
}

#[test]
fn a_surviving_edit_is_guarded_across_unrelated_applies_and_deletion() {
    for (rigor, reverse) in [("quick", false), ("standard", true)] {
        let fixture = populated(&format!("delete-{rigor}"), rigor, reverse);
        let (from, to) = roots(&fixture, reverse);
        from.seed_bytes("unrelated", b"other", TIME);
        let plan = fixture.compare().plan;
        fixture.apply(&plan, &plan.ops);
        edit_outside_sample(to);
        from.remove_file(PATH).unwrap();
        from.seed_bytes("later", b"other", TIME);
        let plan = fixture.compare().plan;
        assert_conflict(&plan);
        let row = plan.ops.iter().find(|op| op.path == "later").unwrap();
        fixture.apply(&plan, std::slice::from_ref(row));
        assert_conflict(&fixture.compare().plan);
        assert_eq!(to.read_range(PATH, MB as u64, 1).unwrap(), [43]);
        assert!(from.stat(PATH).unwrap().is_none());
    }
}

#[test]
fn a_late_destination_edit_during_copy_keeps_both_versions() {
    let fixture = populated("late", "standard", false);
    let (from, to) = roots(&fixture, false);
    from.seed_bytes(PATH, b"changed", TIME + 20_000);
    let plan = fixture.compare().plan;
    let destination = to.clone();
    from.set_read_hook(move |path, _| {
        if path == PATH {
            edit_outside_sample(&destination);
        }
    });
    let (messages, ctx) = e2e::watched();
    let result = local::apply_resolved(
        &fixture.job,
        &plan,
        &plan.ops,
        &(from.clone() as Arc<dyn Vfs>),
        &(to.clone() as Arc<dyn Vfs>),
        None,
        false,
        std::time::Instant::now(),
        &ctx,
    );
    assert_eq!(result.errors, 1, "{}", messages.text());
    assert!(
        messages
            .text()
            .contains("destination changed after Compare"),
        "{}",
        messages.text()
    );
    assert_eq!(to.read_range(PATH, MB as u64, 1).unwrap(), [43]);
    assert_eq!(from.read_range(PATH, 0, 7).unwrap(), b"changed");
}

#[test]
fn reversing_a_quick_copy_cannot_remove_a_later_same_size_edit() {
    use crate::pipeline::compare::evidence::{reverse_op, RowMeta};
    let mut fixture = Fixture::new("reversed-delete");
    fixture.job.rigor = "quick".into();
    fixture.source.seed_bytes(PATH, b"one", TIME);
    let plan = fixture.compare().plan;
    let remove = reverse_op(&plan.ops[0], &RowMeta::default()).unwrap();
    assert_eq!(remove.action, Action::Delete);
    assert_eq!(remove.mtime_ms, Some(TIME));
    fixture.source.seed_bytes(PATH, b"two", TIME + 1);
    let (messages, ctx) = e2e::watched();
    let result = local::apply_resolved(
        &fixture.job,
        &plan,
        &[remove],
        &(fixture.source.clone() as Arc<dyn Vfs>),
        &(fixture.target.clone() as Arc<dyn Vfs>),
        None,
        false,
        std::time::Instant::now(),
        &ctx,
    );
    assert_eq!(result.errors, 1, "{}", messages.text());
    assert!(
        messages
            .text()
            .contains("destination changed after Compare"),
        "{}",
        messages.text()
    );
    assert_eq!(fixture.source.read_range(PATH, 0, 3).unwrap(), b"two");
}

#[test]
fn reversed_content_updates_guard_the_new_losing_side() {
    use crate::pipeline::compare::evidence::{evidence, reverse_op};
    let fixture = populated("reversed-update", "standard", false);
    fixture
        .source
        .seed_bytes(PATH, &vec![21; 5 * MB], TIME + 50_000);
    let compared = fixture.compare();
    let facts = evidence(
        &compared.source,
        &compared.target,
        &compared.plan,
        &compared.compare_options,
    );
    let reverse = reverse_op(&compared.plan.ops[0], &facts.metas[0]).unwrap();
    assert_eq!(reverse.side, Side::Source);
    let mut changed = vec![21; 5 * MB];
    changed[MB] = 20;
    fixture.source.seed_bytes(PATH, &changed, TIME + 50_000);
    let (messages, ctx) = e2e::watched();
    let result = local::apply_resolved(
        &fixture.job,
        &compared.plan,
        &[reverse],
        &(fixture.source.clone() as Arc<dyn Vfs>),
        &(fixture.target.clone() as Arc<dyn Vfs>),
        None,
        false,
        std::time::Instant::now(),
        &ctx,
    );
    assert_eq!(result.errors, 1, "{}", messages.text());
    assert!(
        messages
            .text()
            .contains("destination changed after Compare"),
        "{}",
        messages.text()
    );
    assert_eq!(fixture.source.read_range(PATH, MB as u64, 1).unwrap(), [20]);
    assert_eq!(fixture.target.read_range(PATH, MB as u64, 1).unwrap(), [42]);
}

#[test]
fn stale_cached_samples_and_full_hashes_are_refreshed_before_replacement() {
    for (size, reverse) in [(5 * MB, false), (32, true)] {
        let mut fixture = Fixture::new(&format!("cached-{size}"));
        fixture.job.rigor = "balanced".into();
        let (from, to) = roots(&fixture, reverse);
        let mut original = vec![42; size];
        to.seed_bytes(PATH, &original, TIME);
        let plan = fixture.compare().plan;
        fixture.apply(&plan, &plan.ops);
        assert!(fixture.compare().plan.ops.is_empty());

        original[0] ^= 1;
        to.seed_bytes(PATH, &original, TIME);
        from.seed_bytes(PATH, b"competing change", TIME + 30_000);
        let (messages, ctx) = e2e::watched();
        let outcome = local::compare_resolved(
            &fixture.job,
            &(fixture.source.clone() as Arc<dyn Vfs>),
            &(fixture.target.clone() as Arc<dyn Vfs>),
            &ctx,
        )
        .unwrap();
        assert_eq!(
            messages.text().matches("Repeating Compare").count(),
            1,
            "{}",
            messages.text()
        );
        assert_conflict(&outcome.plan);
        assert_conflict(&fixture.compare().plan);
        assert_eq!(to.read_range(PATH, 0, 1).unwrap(), [43]);
    }
}

#[test]
fn a_rejected_first_copy_discards_only_the_disproved_cache_row() {
    for size in [32, 5 * MB] {
        let mut fixture = Fixture::new(&format!("cache-copy-{size}"));
        fixture.job.rigor = "fast".into();
        fixture.source.seed_bytes(PATH, &vec![42; size], TIME);
        fixture.source.seed_bytes("other", b"keep", TIME);
        let plan = fixture.compare().plan;
        let copy = plan.ops.iter().find(|op| op.path == PATH).unwrap();
        fixture.source.seed_bytes(PATH, &vec![43; size], TIME);
        let outcome = local::apply_resolved(
            &fixture.job,
            &plan,
            std::slice::from_ref(copy),
            &(fixture.source.clone() as Arc<dyn Vfs>),
            &(fixture.target.clone() as Arc<dyn Vfs>),
            None,
            false,
            std::time::Instant::now(),
            &RunCtx::null(),
        );
        assert_eq!(outcome.errors, 1);
        assert!(fixture.target.stat(PATH).unwrap().is_none());
        let cache = crate::store::hashcache::load_by_key(&fixture.source.identity());
        assert!(!cache.contains_key(PATH));
        assert!(cache.contains_key("other"));
        let next = fixture.compare().plan;
        fixture.apply(&next, &next.ops);
        assert_eq!(fixture.target.read_range(PATH, 0, 1).unwrap(), [43]);
    }
}
