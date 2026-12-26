//! Destination-name collision and backend-legality safeguards.

use std::collections::HashMap;

use crate::foundation::names::windows_name_fault;
use crate::foundation::text::{append_norm_key, fold};
use crate::fs::vfs::NameRules;
use crate::model::plan::{Action, Op, Side};
use crate::model::table::TableArtifact;

use super::super::super::name_safety::{hazard_sides, NameRoles};
use super::super::matching::name_rules::name_rules_of;

/// Copy and Move are the actions that bring a *new* name into existence on the side they run on.
/// Update writes a name the destination snapshot already holds, so it is covered by the existing-
/// entry branch below rather than by the planned-write grouping.
fn creates_a_destination_name(operation: &Op) -> bool {
    matches!(operation.action, Action::Copy | Action::Move)
}

pub(super) fn reject_case_collisions(
    source: &TableArtifact,
    target: &TableArtifact,
    case_insensitive: bool,
    operations: &mut [Op],
) {
    if case_insensitive {
        return;
    }
    #[derive(Default)]
    struct Destination<'a> {
        writes: Vec<usize>,
        existing: Vec<&'a str>,
    }

    // Only a planned destination can collide. Keep existing spellings in snapshot order for
    // those keys alone, including names a scan could not inspect below an unread directory.
    for (side, snapshot) in [(Side::Source, source), (Side::Target, target)] {
        let mut groups: HashMap<String, Destination<'_>> = HashMap::new();
        for (index, operation) in operations.iter().enumerate() {
            if operation.side == side && creates_a_destination_name(operation) {
                groups
                    .entry(fold(&operation.path))
                    .or_default()
                    .writes
                    .push(index);
            }
        }
        if groups.is_empty() {
            continue;
        }
        let mut key = String::new();
        for entry in &snapshot.entries {
            let path = entry.path().as_str();
            key.clear();
            append_norm_key(&mut key, path, true);
            if let Some(group) = groups.get_mut(&key) {
                group.existing.push(path);
            }
        }
        // Every colliding write is refused. An existing spelling takes precedence in the
        // diagnostic. A rename may use its own old spelling but cannot claim a third one.
        for group in groups.into_values() {
            for &index in &group.writes {
                let op = &operations[index];
                let reason = if let Some(other) = group
                    .existing
                    .iter()
                    .find(|path| **path != op.path && Some(**path) != op.from.as_deref())
                {
                    format!(
                        "case-collision: writing '{}' would overwrite existing '{other}' on a \
                         case-insensitive filesystem (set case_sensitive = false, or rename one side)",
                        op.path
                    )
                } else if group.writes.len() > 1 {
                    let others = group
                        .writes
                        .iter()
                        .filter(|&&other| other != index)
                        .map(|&other| format!("'{}'", operations[other].path))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!(
                        "case-collision: writing '{}' and {others} would leave a single file on a \
                         case-insensitive filesystem, so every one of them is refused rather than \
                         picking a winner (set case_sensitive = false, or rename one side)",
                        op.path
                    )
                } else {
                    continue;
                };
                operations[index].action = Action::Conflict;
                operations[index].reason = reason;
            }
        }
    }
}

pub(super) fn validate_backend_legality(
    source: &TableArtifact,
    target: &TableArtifact,
    operations: &mut Vec<Op>,
) {
    let source_rules = name_rules_of(&source.header);
    let target_rules = name_rules_of(&target.header);
    if source_rules == NameRules::Posix && target_rules == NameRules::Posix {
        return;
    }
    let mut unknown_rule_notes: Vec<(Side, String, String)> = Vec::new();
    for operation in operations.iter_mut() {
        let (executing_rules, reading_rules) = match operation.side {
            Side::Target => (target_rules, source_rules),
            Side::Source => (source_rules, target_rules),
        };
        let roles = NameRoles::of(&operation.action);
        let candidates = [Some(operation.path.as_str()), operation.from.as_deref()];
        let mut verdict: Option<(bool, String)> = None;

        for path in candidates.into_iter().flatten() {
            let Some((fault, reason)) = windows_name_fault(path) else {
                continue;
            };
            let windows = hazard_sides(
                fault,
                roles,
                executing_rules,
                reading_rules,
                NameRules::Windows,
            );
            if windows.any() {
                let location = if windows.reading && !windows.executing {
                    "reading side"
                } else {
                    "executing side"
                };
                verdict = Some((true, format!("{reason} ({location})")));
                break;
            }

            let unknown = hazard_sides(
                fault,
                roles,
                executing_rules,
                reading_rules,
                NameRules::Unknown,
            );
            if unknown.any() && verdict.is_none() {
                verdict = Some((false, reason));
            }
        }

        match verdict {
            Some((true, reason)) => {
                operation.action = Action::Conflict;
                operation.reason = format!("illegal-on-windows: {reason}");
            }
            Some((false, reason)) => {
                unknown_rule_notes.push((operation.side.clone(), operation.path.clone(), reason))
            }
            None => {}
        }
    }

    for (side, path, reason) in unknown_rule_notes {
        operations.push(Op {
            prior: None,
            side,
            action: Action::Note,
            path,
            from: None,
            size: None,
            mtime_ms: None,
            hash: None,
            link: None,
            mode: None,
            reason: format!(
                "name-risk-on-unknown-server: {reason} — this root's OS cannot be determined over its protocol, so the operation is attempted as planned"
            ),
        });
    }
}
