//! Names a destination filesystem cannot faithfully hold.
//!
//! The rules fire on the root's *recorded* naming semantics, not on this host's — an SMB share
//! served from Windows is checked as Windows even when the compare runs on macOS. A mangled name
//! is refused for deletes as well as creates, because it can address the wrong file either way.

use super::super::*;
use super::fixtures::*;
use crate::model::plan::{Action, Side};
use crate::model::table::ObservedNameRules;

#[test]
fn distinct_spellings_survive_copy_update_delete_and_reversal() {
    use super::super::evidence::{evidence, reverse_op, side_paths};
    let source = snap(
        "linux",
        vec![
            directory("audio"),
            file("audio/track.wav", "new"),
            file("audio/sub/new.wav", "added"),
            file("cafe\u{301}.wav", "changed"),
        ],
    );
    let target = snap(
        "windows",
        vec![
            directory("Audio"),
            file("Audio/Track.wav", "old"),
            file("Audio/gone.wav", "deleted"),
            file("caf\u{e9}.wav", "prior"),
        ],
    );
    let options = CompareOptions::default();
    let plan = compare(&source, &target, "mirror", None, false, &options);
    let measurements = evidence(&source, &target, &plan, &options);
    assert_eq!(plan.ops.len(), 4);
    for (action, left, right) in [
        (Action::Update, "audio/track.wav", "Audio/Track.wav"),
        (Action::Update, "cafe\u{301}.wav", "caf\u{e9}.wav"),
        (Action::Copy, "audio/sub/new.wav", "Audio/sub/new.wav"),
        (Action::Delete, "audio/gone.wav", "Audio/gone.wav"),
    ] {
        let (i, op) = plan
            .ops
            .iter()
            .enumerate()
            .find(|(_, op)| op.path == right)
            .unwrap();
        assert_eq!(op.action, action);
        assert_eq!(op.from.as_deref(), Some(left));
        let present = (
            (action != Action::Delete).then_some(left),
            (action != Action::Copy).then_some(right),
        );
        assert_eq!(side_paths(op), present);
        let reversed = reverse_op(op, &measurements.metas[i]).unwrap();
        assert_eq!(reversed.path, left);
        assert_eq!(reversed.from.as_deref(), Some(right));
        assert_eq!(side_paths(&reversed), present);
    }
}

#[test]
fn case_sensitive_mode_flags_a_write_that_would_clobber_a_case_twin() {
    // With case_sensitive = true, Foo.txt and foo.txt are two files,
    // but on NTFS/APFS writing the former silently overwrites the latter.
    let s = snap("windows", vec![file("Foo.txt", "A"), file("foo.txt", "B")]);
    let t = snap("windows", vec![file("foo.txt", "B")]);
    let opts = CompareOptions {
        case_insensitive: false,
        ..Default::default()
    };
    let plan = compare(&s, &t, "mirror", None, false, &opts);
    let c = plan
        .ops
        .iter()
        .find(|o| o.path == "Foo.txt")
        .expect("Foo.txt must be planned somehow");
    assert_eq!(c.action, Action::Conflict, "{:?}", c.reason);
    assert!(c.reason.contains("case-collision"), "{}", c.reason);
}

/// The target holds *neither* twin, so the entry map has nothing to catch: the collision is
/// between the two planned writes themselves. On APFS/NTFS/SMB the second copy lands on the first
/// and the run reports two successes for one surviving file.
#[test]
fn two_planned_writes_that_fold_together_are_both_refused() {
    let s = snap("windows", vec![file("Foo.txt", "A"), file("foo.txt", "B")]);
    let t = snap("windows", vec![]);
    let opts = CompareOptions {
        case_insensitive: false,
        ..Default::default()
    };
    let plan = compare(&s, &t, "mirror", None, false, &opts);
    assert!(
        plan.ops.iter().all(|o| o.action != Action::Copy),
        "neither twin may be copied: {:?}",
        actions(&plan)
    );
    for path in ["Foo.txt", "foo.txt"] {
        let op = plan
            .ops
            .iter()
            .find(|o| o.path == path)
            .unwrap_or_else(|| panic!("{path} must be planned somehow"));
        assert_eq!(op.action, Action::Conflict, "{}", op.reason);
        assert!(op.reason.contains("case-collision"), "{}", op.reason);
    }
    // Both colliding names must be named, so the report says what is actually in conflict.
    let why = |p: &str| {
        plan.ops
            .iter()
            .find(|o| o.path == p)
            .unwrap()
            .reason
            .clone()
    };
    assert!(why("Foo.txt").contains("'foo.txt'"), "{}", why("Foo.txt"));
    assert!(why("foo.txt").contains("'Foo.txt'"), "{}", why("foo.txt"));
    assert_eq!(plan.header.conflict_count, 2);
}

/// Sync without an archive plans writes onto the *source* root, so the same fold applies there.
#[test]
fn planned_writes_onto_the_source_root_fold_together_too() {
    let s = snap("windows", vec![]);
    let t = snap("windows", vec![file("Bar.txt", "A"), file("bar.txt", "B")]);
    let opts = CompareOptions {
        case_insensitive: false,
        ..Default::default()
    };
    let plan = compare(&s, &t, "sync", None, false, &opts);
    for path in ["Bar.txt", "bar.txt"] {
        let op = plan
            .ops
            .iter()
            .find(|o| o.path == path)
            .unwrap_or_else(|| panic!("{path} must be planned somehow"));
        assert_eq!(op.side, Side::Source, "{:?}", actions(&plan));
        assert_eq!(op.action, Action::Conflict, "{}", op.reason);
        assert!(op.reason.contains("case-collision"), "{}", op.reason);
    }
}

/// A Move destination is a name being created just like a Copy destination, so it folds with one.
#[test]
fn a_move_destination_folding_onto_a_copy_destination_refuses_both() {
    let s = snap("windows", vec![file("New.txt", "H"), file("new.txt", "K")]);
    let t = snap("windows", vec![file("old.txt", "H")]);
    let opts = CompareOptions {
        case_insensitive: false,
        ..Default::default()
    };
    let plan = compare(&s, &t, "mirror", None, false, &opts);
    assert!(
        plan.ops
            .iter()
            .all(|o| !matches!(o.action, Action::Copy | Action::Move)),
        "the rename and the copy both land on one name: {:?}",
        actions(&plan)
    );
    for path in ["New.txt", "new.txt"] {
        let op = plan.ops.iter().find(|o| o.path == path).unwrap();
        assert_eq!(op.action, Action::Conflict, "{}", op.reason);
        assert!(op.reason.contains("case-collision"), "{}", op.reason);
    }
}

/// Three writes fold to one name. Letting any one of them through would pick an arbitrary
/// winner and lose the other two, so all three are refused.
#[test]
fn three_way_folding_refuses_every_member_of_the_group() {
    let s = snap(
        "windows",
        vec![file("A.txt", "1"), file("a.txt", "2"), file("A.TXT", "3")],
    );
    let t = snap("windows", vec![]);
    let opts = CompareOptions {
        case_insensitive: false,
        ..Default::default()
    };
    let plan = compare(&s, &t, "mirror", None, false, &opts);
    assert_eq!(
        plan.ops
            .iter()
            .filter(|o| o.action == Action::Conflict && o.reason.contains("case-collision"))
            .count(),
        3,
        "{:?}",
        actions(&plan)
    );
    let op = plan.ops.iter().find(|o| o.path == "a.txt").unwrap();
    assert!(op.reason.contains("'A.txt'"), "{}", op.reason);
    assert!(op.reason.contains("'A.TXT'"), "{}", op.reason);
}

/// A case-insensitive key can match a single spelling per side. Two files on
/// one side are separate versions even when the destination has neither.
#[test]
fn folded_twins_are_all_conflicts_in_either_direction() {
    let twins = snap_vfs(
        "sftp",
        ObservedNameRules::Unknown,
        vec![file("Foo.txt", "A"), file("foo.txt", "B")],
    );
    let empty = snap("windows", vec![]);
    for (source, target, side) in [
        (&twins, &empty, Side::Source),
        (&empty, &twins, Side::Target),
    ] {
        for mode in ["sync", "mirror", "enrich"] {
            let plan = compare(
                source,
                target,
                mode,
                None,
                false,
                &CompareOptions::default(),
            );
            assert_eq!(
                actions(&plan),
                [("conflict", "Foo.txt"), ("conflict", "foo.txt")]
            );
            assert_eq!(plan.header.conflict_count, 2);
            assert!(plan
                .ops
                .iter()
                .all(|op| op.side == side && op.reason.contains("duplicate-after-normalization")));
        }
    }
}

#[test]
fn ambiguous_subtrees_suppress_both_sides_and_keep_siblings_executable() {
    let source = snap(
        "linux",
        vec![
            directory("a/Media"),
            directory("a/media"),
            file("a/Media/one", "upload"),
            file("a/media/two", "reverse"),
            file("a/media-old/ok", "safe"),
            file("tracks", "same"),
            directory("Tracks"),
            file("Tracks/in", "child"),
        ],
    );
    let target = snap(
        "windows",
        vec![
            directory("a"),
            directory("a/media"),
            file("a/media/other", "upload"),
            file("TRACKS", "old"),
        ],
    );
    let archive = snap(
        "windows",
        vec![
            arch("a/media/other", "upload", &[]),
            arch("tracks", "old", &[]),
        ],
    );
    for policy in [
        ConflictPolicy::Report,
        ConflictPolicy::Newer,
        ConflictPolicy::Copy,
    ] {
        let options = CompareOptions {
            conflict: policy,
            sync_mode: true,
            ..Default::default()
        };
        for (mode, history) in [("sync", Some(&archive)), ("mirror", None), ("enrich", None)] {
            let plan = compare(&source, &target, mode, history, true, &options);
            assert_eq!(plan.header.conflict_count, 4, "{:?}", actions(&plan));
            assert_eq!(plan.header.source_unread_entries, 0);
            assert_eq!(plan.header.target_unread_entries, 0);
            let writes: Vec<_> = plan
                .ops
                .iter()
                .filter(|op| op.action.is_executable())
                .map(|op| (&op.action, op.path.as_str()))
                .collect();
            assert_eq!(
                writes,
                [(&Action::Copy, "a/media-old/ok")],
                "{:?}",
                actions(&plan)
            );
        }
    }
}

/// A VFS observation records its protocol in `header.os`, while `vfs.name_rules` records the
/// destination's actual naming semantics. Planning must use the latter or an SMB-backed Windows
/// root would bypass the name-safety gate.
#[test]
fn windows_name_check_fires_on_an_smb_root_not_just_a_local_windows_one() {
    let bad = vec![
        file("report:2024.pdf", "h1"),
        file("trail.", "h2"),
        file("notes/CON", "h3"),
        file("a?b.txt", "h4"),
    ];
    let s = snap("macos", bad.clone());
    let t = snap_vfs("smb", ObservedNameRules::Windows, vec![]);
    let plan = compare(&s, &t, "mirror", None, false, &CompareOptions::default());
    let refused: Vec<_> = plan
        .ops
        .iter()
        .filter(|o| o.action == Action::Conflict)
        .collect();
    assert_eq!(
        refused.len(),
        4,
        "every one must be refused, got {:?}",
        actions(&plan)
    );
    assert!(
        plan.ops.iter().all(|o| o.action != Action::Copy),
        "nothing may be copied"
    );

    // The reason must classify the failure honestly — the three modes are not the same risk
    let why = |p: &str| refused.iter().find(|o| o.path == p).unwrap().reason.clone();
    assert!(
        why("report:2024.pdf").contains("alternate data stream"),
        "{}",
        why("report:2024.pdf")
    );
    assert!(
        why("trail.").contains("truncated to 'trail'"),
        "{}",
        why("trail.")
    );
    assert!(
        why("notes/CON").contains("reserved device name"),
        "{}",
        why("notes/CON")
    );
    assert!(
        why("a?b.txt").contains("refuses the character"),
        "{}",
        why("a?b.txt")
    );
}

/// Deleting a mangled name is the worst case of all, because it *succeeds* against the
/// wrong file. Measured: applying a delete of rel `trail.` removed `trail`, returned Ok,
/// and left `trail.` standing — so the next round finds it again, forever, having eaten an
/// innocent neighbour on the way. A delete must therefore be refused too, which the
/// Copy/Move-only gate did not do.
#[test]
fn a_mangled_name_is_refused_for_deletes_as_well_as_creates() {
    // mirror: target has files the source does not → deletions on the Windows target
    let s = snap("macos", vec![]);
    let t = snap(
        "windows",
        vec![
            file("trail.", "h1"),
            file("keep:me.txt", "h2"),
            file("CON", "h3"),
        ],
    );
    let plan = compare(&s, &t, "mirror", None, false, &CompareOptions::default());

    let by_path = |p: &str| {
        plan.ops
            .iter()
            .find(|o| o.path == p)
            .map(|o| (o.action.clone(), o.reason.clone()))
    };
    let (a, why) = by_path("trail.").expect("trail. must appear");
    assert_eq!(
        a,
        Action::Conflict,
        "a delete that would hit a different file must be refused: {why}"
    );
    assert!(why.contains("truncated to 'trail'"), "{why}");
    let (a, _) = by_path("keep:me.txt").expect("the colon case must appear");
    assert_eq!(
        a,
        Action::Conflict,
        "a colon path does not address the file it names"
    );

    // A reserved device name is addressable — std deletes it cleanly, so the delete stands.
    let (a, _) = by_path("CON").expect("CON must appear");
    assert_eq!(
        a,
        Action::Delete,
        "refusing to delete a reserved name would strand it forever"
    );
}

/// The source root is the one being *read*. A mangled path there reads a different file,
/// so the copy would land the wrong bytes under the right name on a perfectly healthy target.
#[test]
fn a_mangled_name_on_the_reading_side_is_refused_too() {
    let s = snap("windows", vec![file("trail.", "h1")]);
    let t = snap("linux", vec![]);
    let plan = compare(&s, &t, "mirror", None, false, &CompareOptions::default());
    let op = plan
        .ops
        .iter()
        .find(|o| o.path == "trail.")
        .expect("the op must exist");
    assert_eq!(op.action, Action::Conflict, "reason was: {}", op.reason);
    assert!(
        op.reason.contains("reading side"),
        "the message must say which root is at fault: {}",
        op.reason
    );
}

/// SFTP/FTP cannot tell us the server's OS. Refusing a name that is perfectly legal on
/// Linux would be wrong; saying nothing would be worse. The op proceeds, with a Note.
#[test]
fn unknown_server_rules_warn_instead_of_refusing() {
    let s = snap("macos", vec![file("report:2024.pdf", "h1")]);
    let t = snap_vfs("sftp", ObservedNameRules::Unknown, vec![]);
    let plan = compare(&s, &t, "mirror", None, false, &CompareOptions::default());
    assert!(plan
        .ops
        .iter()
        .any(|o| o.action == Action::Copy && o.path == "report:2024.pdf"));
    let note = plan
        .ops
        .iter()
        .find(|o| o.action == Action::Note)
        .expect("a warning must exist");
    assert!(
        note.reason.contains("name-risk-on-unknown-server"),
        "{}",
        note.reason
    );
}

/// A posix target must not inherit any of this: colons and reserved names are ordinary
/// file names there, and the plan says so by staying silent.
#[test]
fn posix_targets_keep_names_windows_would_reject() {
    let s = snap(
        "macos",
        vec![file("report:2024.pdf", "h1"), file("CON", "h2")],
    );
    let t = snap("linux", vec![]);
    let plan = compare(&s, &t, "mirror", None, false, &CompareOptions::default());
    assert_eq!(
        plan.ops.iter().filter(|o| o.action == Action::Copy).count(),
        2
    );
    assert!(plan
        .ops
        .iter()
        .all(|o| o.action != Action::Note && o.action != Action::Conflict));
}

#[test]
fn same_side_unicode_twins_are_conflicts_even_with_a_matching_peer() {
    let s = snap(
        "linux",
        vec![
            file("caf\u{00e9}.txt", "h1"),
            file("cafe\u{0301}.txt", "h2"),
        ],
    );
    let t = snap("windows", vec![file("caf\u{00e9}.txt", "h1")]);
    let plan = compare(&s, &t, "mirror", None, false, &CompareOptions::default());
    assert_eq!(plan.header.conflict_count, 2, "{:?}", actions(&plan));
    assert!(plan.ops.iter().all(|op| op.action == Action::Conflict));
    let facts = evidence::evidence(&s, &t, &plan, &CompareOptions::default());
    assert_eq!(facts.identical_count, 0);
}
