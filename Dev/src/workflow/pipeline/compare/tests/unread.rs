//! Suppress unread subtrees on both sides. An apparent empty directory could otherwise trigger
//! mirror deletions.

use super::super::*;
use super::fixtures::*;

#[test]
fn a_subtree_the_source_could_not_read_produces_no_deletions_on_the_target() {
    let source = snap_unread(
        "windows",
        vec![directory("locked"), file("keep.txt", "A")],
        &["locked"],
    );
    let target = snap(
        "windows",
        vec![
            directory("locked"),
            file("locked/secret.txt", "B"),
            file("locked/deep/other.txt", "C"),
            file("keep.txt", "A"),
        ],
    );

    let plan = compare(
        &source,
        &target,
        "mirror",
        None,
        false,
        &CompareOptions::default(),
    );
    assert!(
        actions(&plan).is_empty(),
        "nothing under an unread subtree may be planned: {:?}",
        actions(&plan)
    );
}

#[test]
fn suppression_applies_to_the_side_that_could_read_the_subtree() {
    let source = snap(
        "windows",
        vec![directory("locked"), file("locked/secret.txt", "B")],
    );
    let target = snap_unread("windows", vec![directory("locked")], &["locked"]);

    let plan = compare(
        &source,
        &target,
        "mirror",
        None,
        false,
        &CompareOptions::default(),
    );
    assert!(
        actions(&plan).is_empty(),
        "a subtree only the target could not read is still unjudgeable: {:?}",
        actions(&plan)
    );
}

/// Suppression is scoped, not a blanket amnesty — the rest of the tree still compares.
#[test]
fn differences_outside_the_unread_subtree_are_still_planned() {
    let source = snap_unread(
        "windows",
        vec![directory("locked"), file("new.txt", "A")],
        &["locked"],
    );
    let target = snap(
        "windows",
        vec![directory("locked"), file("locked/x.txt", "B")],
    );

    let plan = compare(
        &source,
        &target,
        "mirror",
        None,
        false,
        &CompareOptions::default(),
    );
    assert_eq!(
        actions(&plan),
        vec![("copy", "new.txt")],
        "only the unread subtree is out of scope"
    );
}

#[test]
fn a_name_that_merely_starts_with_an_unread_path_is_not_suppressed() {
    let source = snap_unread("windows", vec![directory("locked")], &["locked"]);
    let target = snap(
        "windows",
        vec![directory("locked"), file("locked-old/x.txt", "B")],
    );

    let plan = compare(
        &source,
        &target,
        "mirror",
        None,
        false,
        &CompareOptions::default(),
    );
    assert_eq!(
        actions(&plan),
        vec![("delete", "locked-old/x.txt")],
        "'locked-old' is not inside 'locked'"
    );
}

/// An ancestor deletion can bypass per-path suppression of unread descendants.
#[test]
fn a_directory_enclosing_an_unread_subtree_is_never_deleted() {
    let source = snap_unread("windows", vec![], &["keep/locked"]);
    let target = snap(
        "windows",
        vec![
            directory("keep"),
            directory("keep/locked"),
            file("keep/locked/secret.txt", "B"),
            directory("gone"),
        ],
    );

    let plan = compare(
        &source,
        &target,
        "mirror",
        None,
        false,
        &CompareOptions::default(),
    );
    assert_eq!(
        actions(&plan),
        vec![("deletedir", "gone")],
        "'keep' encloses an unread subtree and must survive; 'gone' encloses nothing"
    );
}

/// The plan has to carry the paths, because preflight and the webview both run long after the
/// snapshots are gone.
#[test]
fn the_plan_header_names_the_unread_subtrees_and_counts_what_they_hid() {
    let source = snap_unread("windows", vec![directory("locked")], &["locked"]);
    let target = snap(
        "windows",
        vec![directory("locked"), file("locked/secret.txt", "B")],
    );

    let plan = compare(
        &source,
        &target,
        "mirror",
        None,
        false,
        &CompareOptions::default(),
    );
    assert_eq!(plan.header.source_unread_paths, vec!["locked".to_string()]);
    assert!(plan.header.target_unread_paths.is_empty());
    // Counted against the union, so the side that *could* read the subtree reports what it holds
    // there — those are exactly the entries that would otherwise have been planned away.
    assert_eq!(plan.header.source_unread_entries, 1);
    assert_eq!(plan.header.target_unread_entries, 2);
}

#[test]
fn unread_ancestors_are_protected_even_when_punctuation_sorts_before_the_slash() {
    let source = snap_unread("macos", vec![], &["Docs-old", "Docs/Locked", "Elsewhere"]);
    let target = snap(
        "macos",
        vec![
            directory("docs"),
            directory("docs-neighbor"),
            file("DOCS/locked/keep", "A"),
            file("docs/Locked-neighbor", "B"),
        ],
    );
    let plan = compare(
        &source,
        &target,
        "mirror",
        None,
        false,
        &CompareOptions::default(),
    );
    assert_eq!(
        actions(&plan),
        [
            ("delete", "docs/Locked-neighbor"),
            ("deletedir", "docs-neighbor")
        ]
    );
    assert_eq!(plan.header.target_unread_entries, 1);
}
