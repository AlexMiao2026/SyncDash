//! Only selected, authenticated conflict actions may advance the agreement.
use super::*;
use crate::model::plan::{ConflictChoice, Op};

fn resolve(hosts: &Hosts, plan: &Plan, choice: ConflictChoice) -> Vec<Op> {
    let offer = &plan.header.conflict_choices.as_ref().unwrap()[0];
    let steps = offer.selected(choice).unwrap();
    let (a, b) = hosts.roots(0);
    let (transcript, ctx) = e2e::watched();
    let result = local::apply_resolved(
        &hosts.jobs[0],
        plan,
        steps,
        &a,
        &b,
        None,
        false,
        std::time::Instant::now(),
        &ctx,
    );
    assert_eq!(result.errors, 0, "{}", transcript.text());
    assert_eq!(result.done, steps.len() as u64, "{}", transcript.text());
    steps.to_vec()
}

fn bytes(vfs: &dyn Vfs, path: &str) -> Vec<u8> {
    let mut data = Vec::new();
    std::io::Read::read_to_end(&mut vfs.open_read(path).unwrap(), &mut data).unwrap();
    data
}

#[test]
fn an_unrelated_apply_cannot_silently_overwrite_a_restore() {
    let hosts = Hosts::new();
    hosts.initial();
    hosts.b.seed_bytes("one", b"edited", 111);
    hosts.apply(1, &hosts.compare(1).unwrap(), 0);
    hosts.a.seed_bytes("one", b"original", 356);
    hosts.a.seed_bytes("other", b"approved", 355);
    let plan = hosts.compare(0).unwrap();
    assert_eq!(plan.header.conflict_count, 1);
    hosts.apply(0, &plan, 0);
    let plan = hosts.compare(0).unwrap();
    assert_eq!(plan.ops[0].reason, "possible-restored-version");
    resolve(&hosts, &plan, ConflictChoice::KeepSource);
    assert_eq!(bytes(hosts.b.as_ref(), "one"), b"original");
    assert!(hosts.compare(1).unwrap().ops.is_empty());
}

#[test]
fn a_manual_choice_converges_on_both_devices_in_one_apply() {
    use ConflictChoice::*;
    for choice in [KeepSource, KeepTarget, KeepBoth] {
        for deleted in [false, true] {
            let hosts = Hosts::new();
            hosts.initial();
            hosts.a.seed_bytes("one", b"side-A", 80);
            if deleted {
                hosts.b.remove_file("one").unwrap();
            } else {
                hosts.b.seed_bytes("one", b"side-B", 81);
            }
            let plan = hosts.compare(0).unwrap();
            let ops = resolve(&hosts, &plan, choice);
            for root in [hosts.a.as_ref(), hosts.b.as_ref()] {
                if deleted && choice != KeepSource {
                    assert!(root.stat("one").unwrap().is_none());
                } else {
                    assert_eq!(
                        bytes(root, "one"),
                        if choice == KeepTarget {
                            b"side-B"
                        } else {
                            b"side-A"
                        }
                    );
                }
                if choice == KeepBoth {
                    assert_eq!(
                        bytes(root, &ops[0].path),
                        if deleted { b"side-A" } else { b"side-B" }
                    );
                }
            }
            assert!(hosts.compare(1).unwrap().ops.is_empty());
        }
    }
}

#[test]
fn keep_both_preserves_a_verified_rounded_time_under_the_new_name() {
    use crate::store::mtimefix;
    let hosts = Hosts::new();
    hosts.initial();
    hosts.a.seed_bytes("one", b"side-A", 10000);
    hosts.b.seed_bytes("one", b"side-B", 12000);
    let key = hosts.b.identity();
    mtimefix::record_by_key(&key, &[("one".into(), 12000, 12003)]);
    let plan = hosts.compare(0).unwrap();
    let steps = resolve(&hosts, &plan, ConflictChoice::KeepBoth);
    assert_eq!(steps[0].mtime_ms, Some(12003));
    let alias = &steps[0].path;
    assert_eq!(bytes(hosts.a.as_ref(), alias), b"side-B");
    assert_eq!(
        mtimefix::load_by_key(&key)[alias],
        mtimefix::MtimeCorrection {
            ondisk_ms: 12000,
            intended_ms: 12003
        }
    );
    assert!(hosts.compare(1).unwrap().ops.is_empty());
}

#[test]
fn a_recreated_peer_blocks_an_ordinary_sync_deletion() {
    use crate::pipeline::compare::evidence::{reverse_op, RowMeta};
    let hosts = Hosts::new();
    hosts.initial();
    hosts.b.remove_file("one").unwrap();
    let plan = hosts.compare(0).unwrap();
    let op = &plan.ops[0];
    assert_eq!(op.action, Action::Delete);
    let copy = reverse_op(op, &RowMeta::default()).unwrap();
    assert_eq!(copy.action, Action::Copy);
    assert!(copy.prior.is_none());
    let delete = reverse_op(&copy, &RowMeta::default()).unwrap();
    assert_eq!(
        serde_json::to_value(&delete.prior).unwrap(),
        serde_json::to_value(&op.prior).unwrap()
    );

    hosts.b.seed_bytes("one", b"returned", 124);
    hosts.apply(0, &plan, 1);
    assert_eq!(bytes(hosts.a.as_ref(), "one"), b"original");
    assert_eq!(bytes(hosts.b.as_ref(), "one"), b"returned");
}

#[test]
fn a_late_recreation_blocks_both_removal_and_rename() {
    for choice in [ConflictChoice::KeepTarget, ConflictChoice::KeepBoth] {
        let hosts = Hosts::new();
        hosts.initial();
        hosts.a.seed_bytes("one", b"edited", 80);
        hosts.b.remove_file("one").unwrap();
        let plan = hosts.compare(0).unwrap();
        let steps = plan.header.conflict_choices.as_ref().unwrap()[0]
            .selected(choice)
            .unwrap();
        hosts.b.seed_bytes("one", b"recreated", 81);
        let (a, b) = hosts.roots(0);
        let result = local::apply_resolved(
            &hosts.jobs[0],
            &plan,
            steps,
            &a,
            &b,
            None,
            false,
            std::time::Instant::now(),
            &RunCtx::null(),
        );
        assert!(result.errors > 0);
        assert_eq!(bytes(a.as_ref(), "one"), b"edited");
        assert_eq!(bytes(b.as_ref(), "one"), b"recreated");
    }
}

#[test]
fn a_repeated_timestamp_never_displaces_a_previous_conflict_copy() {
    let hosts = Hosts::new();
    hosts.initial();
    let mut names = Vec::new();
    for n in 1..=2 {
        hosts.a.seed_bytes("one", &[n], 3000);
        hosts.b.seed_bytes("one", &[n + 10], 4000);
        let plan = hosts.compare(0).unwrap();
        let steps = resolve(&hosts, &plan, ConflictChoice::KeepBoth);
        names.push(steps[0].path.clone());
        assert!(hosts.compare(1).unwrap().ops.is_empty());
    }
    assert_ne!(names[0], names[1]);
    for root in [hosts.a.as_ref(), hosts.b.as_ref()] {
        assert_eq!(bytes(root, &names[0]), [11]);
        assert_eq!(bytes(root, &names[1]), [12]);
        assert_eq!(bytes(root, "one"), [2]);
    }
}

#[test]
fn a_late_alias_collision_or_changed_reviewed_mtime_leaves_both_versions_in_place() {
    for late in [true, false] {
        let hosts = Hosts::new();
        hosts.initial();
        hosts.a.seed_bytes("one", b"new-A", 3000);
        hosts.b.seed_bytes("one", b"new-B", 7000);
        let plan = hosts.compare(0).unwrap();
        let steps = plan.header.conflict_choices.as_ref().unwrap()[0]
            .selected(ConflictChoice::KeepBoth)
            .unwrap();
        let alias = &steps[0].path;
        if late {
            hosts.a.seed_bytes(alias, b"unrelated", 5000);
        } else {
            hosts.b.seed_bytes("one", b"new-B", 7001);
        }
        let (a, b) = hosts.roots(0);
        let result = local::apply_resolved(
            &hosts.jobs[0],
            &plan,
            steps,
            &a,
            &b,
            None,
            false,
            std::time::Instant::now(),
            &RunCtx::null(),
        );
        assert!(result.errors > 0);
        assert_eq!(bytes(a.as_ref(), "one"), b"new-A");
        assert_eq!(bytes(b.as_ref(), "one"), b"new-B");
        if late {
            assert_eq!(bytes(a.as_ref(), alias), b"unrelated");
        }
        assert!(b.stat(alias).unwrap().is_none());
    }
}
