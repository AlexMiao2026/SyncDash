//! Last-boundary validation for imported and locally generated plans.

use crate::foundation::names::windows_name_fault;
use crate::fs::vfs::NameRules;
use crate::model::plan::{Action, Op, Side};

/// Plans can come from files or another process, so every executable relative path is validated at
/// the last common boundary before any backend is opened. The same boundary rejects traversal,
/// platform prefixes, and SyncDash's reserved metadata namespace for every backend.
fn mutates_path(op: &Op) -> bool {
    matches!(
        op.action,
        Action::Copy | Action::Update | Action::Move | Action::Delete | Action::Chmod
    )
}

fn is_valid_move_identity_digest(hash: &str) -> bool {
    // A move may be identified by a sampled digest, so the sigil is stripped rather than rejected.
    crate::model::digest::is_blake3_hex(crate::model::digest::digest_body(hash))
}

/// An Update may recreate the name consumed by exactly one Move. Match by side and
/// path in either serialization order. Reasons in an imported plan confer no authority.
pub(super) fn validate_operation_paths(
    ops: &[Op],
) -> Result<std::collections::HashSet<(bool, &str)>, String> {
    let mut mutations = std::collections::HashMap::new();
    let mut move_sources = std::collections::HashSet::new();
    for op in ops.iter().filter(|op| op.action.is_executable()) {
        let operation_path = crate::foundation::path::RootRelativePath::try_from(op.path.as_str())
            .map_err(|_| format!("unsafe operation path: {}", op.path))?;
        if crate::foundation::names::is_internal_artifact_path(&operation_path) {
            return Err(format!(
                "operation path is reserved for SyncDash metadata: {}",
                op.path
            ));
        }
        crate::pipeline::name_safety::validate_other_path(op)?;
        if let Some(crate::model::plan::PriorEntry::Peer {
            path,
            alternate,
            hash,
            size,
        }) = op.prior.as_deref()
        {
            let consistent = match op.action {
                Action::Move => alternate.is_some() && hash.is_some() == size.is_some(),
                Action::Delete => {
                    path == op.other_path()
                        && alternate.is_none()
                        && hash.is_none()
                        && size.is_none()
                }
                _ => false,
            };
            if !consistent
                || hash
                    .as_deref()
                    .is_some_and(|h| !crate::model::digest::is_blake3_hex(h))
            {
                return Err(format!("invalid conflict evidence for {}", op.path));
            }
            for name in [Some(path), alternate.as_ref()].into_iter().flatten() {
                let checked = crate::foundation::path::RootRelativePath::try_from(name.as_str())
                    .map_err(|_| format!("unsafe conflict path: {name}"))?;
                if crate::foundation::names::is_internal_artifact_path(&checked) {
                    return Err(format!("reserved conflict path: {name}"));
                }
            }
        }
        if matches!(op.action, Action::Move) {
            let from = op
                .from
                .as_deref()
                .ok_or_else(|| format!("move operation is missing its source path: {}", op.path))?;
            let source_path = crate::foundation::path::RootRelativePath::try_from(from)
                .map_err(|_| format!("unsafe move source path: {from}"))?;
            if crate::foundation::names::is_internal_artifact_path(&source_path) {
                return Err(format!(
                    "move source path is reserved for SyncDash metadata: {from}"
                ));
            }
            if from == op.path {
                return Err(format!("move source and destination are identical: {from}"));
            }
            if op.size.is_none() {
                return Err(format!(
                    "move operation has no source-size evidence: {from}"
                ));
            }
            if op.hash.is_none() && op.mtime_ms.is_none() && op.link.is_none() {
                return Err(format!(
                    "move operation has neither content, mtime, nor symlink-target evidence: {from}"
                ));
            }
            if op
                .hash
                .as_deref()
                .is_some_and(|hash| !is_valid_move_identity_digest(hash))
            {
                return Err(format!(
                    "move operation has an invalid content digest: {from}"
                ));
            }
            if op.link.is_some() && op.hash.is_some() {
                return Err(format!(
                    "move operation ambiguously carries both file and symlink evidence: {from}"
                ));
            }
            let source_key = (op.side == Side::Source, from);
            if !move_sources.insert(source_key) {
                return Err(format!(
                    "duplicate move source for {} path: {from}",
                    op.side.as_str()
                ));
            }
        }
        if mutates_path(op) {
            let mutation_key = (op.side == Side::Source, op.path.as_str());
            let can_recreate = op.action == Action::Update;
            if mutations.insert(mutation_key, can_recreate).is_some() {
                return Err(format!(
                    "duplicate mutation for {} path: {}",
                    op.side.as_str(),
                    op.path
                ));
            }
        }
    }
    for key in &move_sources {
        if mutations.get(key) == Some(&false) {
            return Err(format!(
                "move source is also mutated by another operation on the same side: {}",
                key.1
            ));
        }
    }
    move_sources.retain(|key| mutations.contains_key(key));
    Ok(move_sources)
}

/// Imported plans can bypass comparison, so known Windows naming semantics are enforced again at
/// the last boundary that sees both the operation and the actual backends it will touch.
pub(super) fn validate_operation_name_rules(
    ops: &[Op],
    source_rules: NameRules,
    target_rules: NameRules,
) -> Result<(), String> {
    for operation in ops
        .iter()
        .filter(|operation| operation.action.is_executable())
    {
        let (executing_rules, reading_rules) = match operation.side {
            Side::Source => (source_rules, target_rules),
            Side::Target => (target_rules, source_rules),
        };
        if reading_rules == NameRules::Windows {
            if let Some(crate::model::plan::PriorEntry::Peer {
                path, alternate, ..
            }) = operation.prior.as_deref()
            {
                for name in [Some(path), alternate.as_ref()].into_iter().flatten() {
                    if windows_name_fault(name).is_some() {
                        return Err(format!("invalid conflict path on Windows: {name}"));
                    }
                }
            }
        }
        let roles = crate::pipeline::name_safety::NameRoles::of(&operation.action);

        for path in [Some(operation.path.as_str()), operation.from.as_deref()]
            .into_iter()
            .flatten()
        {
            let Some((fault, reason)) = windows_name_fault(path) else {
                continue;
            };
            let hazard = crate::pipeline::name_safety::hazard_sides(
                fault,
                roles,
                executing_rules,
                reading_rules,
                NameRules::Windows,
            );
            if hazard.any() {
                let affected_root = match (hazard.executing, hazard.reading) {
                    (true, true) => "executing and reading",
                    (true, false) => "executing",
                    (false, true) => "reading",
                    (false, false) => unreachable!(),
                };
                return Err(format!(
                    "operation path {path:?} is unsafe on the {affected_root} root: {reason}"
                ));
            }
        }
    }
    Ok(())
}
