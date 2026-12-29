use super::*;

#[test]
fn an_untrusted_plan_cannot_escape_either_root() {
    let base = tmproot("traversal");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    let outside = base.join("outside.txt");
    std::fs::write(&outside, b"must survive").unwrap();

    let out = apply::apply_with(
        &[op(Action::Delete, "../outside.txt")],
        &s,
        &t,
        &opts(base.join("trash")),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(std::fs::read(&outside).unwrap(), b"must survive");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn duplicate_mutations_are_rejected_before_any_original_is_moved() {
    let base = tmproot("trash-duplicate");
    let (s, t, tr) = (base.join("s"), base.join("t"), base.join("trash"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("same.txt"), b"must survive").unwrap();

    let out = apply::apply_with(
        &[
            op(Action::Delete, "same.txt"),
            op(Action::Delete, "same.txt"),
        ],
        &s,
        &t,
        &opts(tr.clone()),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(std::fs::read(t.join("same.txt")).unwrap(), b"must survive");
    assert!(!tr.exists());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn duplicate_move_sources_are_rejected_before_the_first_source_is_claimed() {
    let base = tmproot("duplicate-move-source");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("old.txt"), b"planned source").unwrap();

    let out = apply::apply_with(
        &[
            move_op("one.txt", "old.txt", b"planned source"),
            move_op("two.txt", "old.txt", b"planned source"),
        ],
        &s,
        &t,
        &opts(base.join("trash")),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(std::fs::read(t.join("old.txt")).unwrap(), b"planned source");
    assert!(!t.join("one.txt").exists());
    assert!(!t.join("two.txt").exists());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn move_without_source_evidence_is_rejected_before_claiming_the_name() {
    let base = tmproot("move-missing-evidence");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("old.txt"), b"must survive").unwrap();
    let mut moving = op(Action::Move, "new.txt");
    moving.from = Some("old.txt".into());

    let out = apply::apply_with(
        &[moving],
        &s,
        &t,
        &opts(base.join("trash")),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(std::fs::read(t.join("old.txt")).unwrap(), b"must survive");
    assert!(!t.join("new.txt").exists());
    assert!(move_temp_files(&t).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn mutation_of_a_move_source_is_rejected_independent_of_plan_order() {
    for reverse in [false, true] {
        let base = tmproot(if reverse {
            "move-source-mutation-reverse"
        } else {
            "move-source-mutation"
        });
        let (s, t) = (base.join("s"), base.join("t"));
        std::fs::create_dir_all(&s).unwrap();
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join("old.txt"), b"planned source").unwrap();
        let mut moving = move_op("new.txt", "old.txt", b"planned source");
        moving.reason = "conflict-loser-kept-as-copy (spoofed)".into();
        let mut deleting = op(Action::Delete, "old.txt");
        deleting.reason = "conflict-resolved-newer-wins (loser kept as .sync-conflict copy)".into();
        let ops = if reverse {
            vec![deleting, moving]
        } else {
            vec![moving, deleting]
        };

        let out = apply::apply_with(&ops, &s, &t, &opts(base.join("trash")), &RunCtx::null());
        assert_eq!((out.done, out.errors), (0, 1));
        assert_eq!(std::fs::read(t.join("old.txt")).unwrap(), b"planned source");
        assert!(!t.join("new.txt").exists());
        let _ = std::fs::remove_dir_all(base);
    }
}

#[test]
fn planner_conflict_copy_may_move_the_loser_then_recreate_its_old_name() {
    let base = tmproot("conflict-move-recreate");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(s.join("doc.txt"), b"winner").unwrap();
    std::fs::write(t.join("doc.txt"), b"loser").unwrap();

    let mut keep = move_op("doc.sync-conflict-host.txt", "doc.txt", b"loser");
    keep.reason = "conflict-loser-kept-as-copy (both-changed)".into();
    let mut recreate = op(Action::Update, "doc.txt");
    recreate.size = Some(6);
    recreate.reason = "conflict-resolved-newer-wins (loser kept as .sync-conflict copy)".into();

    let out = apply::apply_with(
        // Serialized in the hostile order to pin the scheduler's class ordering: Move still
        // consumes the loser before Update reads the opposite root and recreates this name.
        &[recreate, keep],
        &s,
        &t,
        &opts(base.join("trash")),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (2, 0));
    assert_eq!(std::fs::read(t.join("doc.txt")).unwrap(), b"winner");
    assert_eq!(
        std::fs::read(t.join("doc.sync-conflict-host.txt")).unwrap(),
        b"loser"
    );
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn move_cycles_are_rejected_before_any_name_changes() {
    let base = tmproot("move-cycle");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("a.txt"), b"a").unwrap();
    std::fs::write(t.join("b.txt"), b"b").unwrap();

    let out = apply::apply_with(
        &[
            move_op("b.txt", "a.txt", b"a"),
            move_op("a.txt", "b.txt", b"b"),
        ],
        &s,
        &t,
        &opts(base.join("trash")),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(std::fs::read(t.join("a.txt")).unwrap(), b"a");
    assert_eq!(std::fs::read(t.join("b.txt")).unwrap(), b"b");
    assert!(move_temp_files(&t).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn move_refuses_a_destination_that_appeared_after_compare() {
    let base = tmproot("move-destination-drift");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("old.txt"), b"planned source").unwrap();
    std::fs::write(t.join("new.txt"), b"post-compare occupant").unwrap();
    let moving = move_op("new.txt", "old.txt", b"planned source");

    let out = apply::apply_with(
        &[moving],
        &s,
        &t,
        &opts(base.join("trash")),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(std::fs::read(t.join("old.txt")).unwrap(), b"planned source");
    assert_eq!(
        std::fs::read(t.join("new.txt")).unwrap(),
        b"post-compare occupant"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn durable_same_volume_move_syncs_both_parent_directories() {
    let base = tmproot("move-parent-fsync");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(t.join("before")).unwrap();
    std::fs::create_dir_all(t.join("after")).unwrap();
    std::fs::write(t.join("before/old.txt"), b"planned source").unwrap();
    let mut options = opts(base.join("trash"));
    options.fsync = true;

    let out = apply::apply_with(
        &[move_op(
            "after/new.txt",
            "before/old.txt",
            b"planned source",
        )],
        &s,
        &t,
        &options,
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (1, 0));
    assert!(!t.join("before/old.txt").exists());
    assert_eq!(
        std::fs::read(t.join("after/new.txt")).unwrap(),
        b"planned source"
    );
    assert!(move_temp_files(&t.join("before")).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn near_name_max_move_source_uses_a_bounded_hold_name() {
    let base = tmproot("move-long-basename");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    let from = "a".repeat(240);
    let to = "b".repeat(240);
    std::fs::write(t.join(&from), b"planned source").unwrap();

    let out = apply::apply_with(
        &[move_op(&to, &from, b"planned source")],
        &s,
        &t,
        &opts(base.join("trash")),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (1, 0));
    assert!(!t.join(from).exists());
    assert_eq!(std::fs::read(t.join(to)).unwrap(), b"planned source");
    assert!(move_temp_files(&t).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[cfg(unix)]
#[test]
fn same_volume_symlink_move_verifies_the_link_itself() {
    let base = tmproot("move-symlink");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::os::unix::fs::symlink("relative-target", t.join("old-link")).unwrap();
    let mut moving = op(Action::Move, "new-link");
    moving.from = Some("old-link".into());
    moving.size = Some(0);
    moving.link = Some("relative-target".into());

    let out = apply::apply_with(
        &[moving],
        &s,
        &t,
        &opts(base.join("trash")),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (1, 0));
    assert!(std::fs::symlink_metadata(t.join("old-link")).is_err());
    assert_eq!(
        std::fs::read_link(t.join("new-link")).unwrap(),
        std::path::PathBuf::from("relative-target")
    );
    assert!(move_temp_files(&t).is_empty());
    let _ = std::fs::remove_dir_all(base);
}
