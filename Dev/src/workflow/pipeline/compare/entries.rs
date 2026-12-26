//! Typed snapshot-entry access used by the planning engine.

use crate::model::plan::{Action, Op, Side};
use crate::model::table::{ObservedEntry, ObservedFile, ObservedSymlink};

/// Copy and Delete each have one observed file. Preserve its digest for Apply to recheck,
/// and keep a failed content read distinct from a deliberately metadata-only comparison.
pub(super) fn push_unpaired_file(
    operations: &mut Vec<Op>,
    action: Action,
    side: Side,
    entry: &ObservedEntry,
    reason: &str,
) {
    let file = observed_file(entry);
    let mtime_ms = (action == Action::Copy).then_some(file.mtime_ms);
    let (action, reason) = if file.identity.is_unreadable() {
        (
            Action::Conflict,
            "evidence-unavailable (content unreadable on one side)",
        )
    } else {
        (action, reason)
    };
    operations.push(Op {
        prior: None,
        side,
        action,
        path: file.path.as_str().to_owned(),
        from: None,
        size: Some(file.size),
        mtime_ms,
        hash: file.identity.plan_hash(),
        link: None,
        mode: None,
        reason: reason.into(),
    });
}

pub(super) fn observed_file(entry: &ObservedEntry) -> &ObservedFile {
    entry
        .as_file()
        .expect("the file observation map contains only files")
}

pub(super) fn observed_symlink(entry: &ObservedEntry) -> &ObservedSymlink {
    entry
        .as_symlink()
        .expect("the symlink observation map contains only symlinks")
}

pub(super) fn observed_path(entry: &ObservedEntry) -> String {
    entry.path().as_str().to_owned()
}
