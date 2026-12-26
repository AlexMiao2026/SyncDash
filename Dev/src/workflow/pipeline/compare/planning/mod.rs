//! Plan construction and ordered safety-policy passes.

mod conflict_policy;
mod names;
mod permissions;
mod symlinks;

use std::collections::HashMap;

use crate::foundation::time::now_ms;
use crate::model::plan::{Action, Op, Plan, PlanHeader, Side};
use crate::model::table::{
    FileIdentityObservation, ObservedEntry, ObservedEntryKind, TableArtifact,
};

use super::entries::{observed_file, observed_path, push_unpaired_file};
use super::matching::moves::{detect_moves, move_reason};
use super::matching::Generation::{Known, New};
use super::matching::{
    evidence_missing, files_equal, generation_of, map_of, matches_archive, UnreadScope,
};
use super::policy::CompareOptions;

fn unread_paths(snapshot: &TableArtifact) -> Vec<String> {
    snapshot
        .header
        .unread_paths
        .iter()
        .map(|path| path.as_str().to_owned())
        .collect()
}

/// How many of this side's entries the unread scope kept out of the comparison.
///
/// Counted against the union of both sides, which is why it is not simply "entries under this
/// side's own unread paths": a subtree only the *other* side could not read is suppressed here
/// too, and that is exactly the count worth showing — those are the entries that would otherwise
/// have been planned away.
fn suppressed_entries(snapshot: &TableArtifact, unread: &UnreadScope) -> u64 {
    if unread.is_empty() {
        return 0;
    }
    snapshot
        .entries
        .iter()
        .filter(|entry| unread.covers(entry.path().as_str()))
        .count() as u64
}

pub fn compare(
    source: &TableArtifact,
    target: &TableArtifact,
    mode: &str,
    archive: Option<&TableArtifact>,
    resolve_newer: bool,
    copts: &CompareOptions,
) -> Plan {
    let ci = copts.case_insensitive;
    let win = copts.mtime_window_ms;
    let unread = UnreadScope::of(source, target, ci);
    let (s_files, s_dups) = map_of(source, ObservedEntryKind::File, &unread);
    let (t_files, t_dups) = map_of(target, ObservedEntryKind::File, &unread);
    let mut ops: Vec<Op> = Vec::new();

    for d in s_dups {
        ops.push(Op {
            prior: None,
            side: Side::Source,
            action: Action::Note,
            path: d,
            from: None,
            size: None,
            mtime_ms: None,
            hash: None,
            link: None,
            mode: None,
            reason: "duplicate-after-normalization (kept first; NFC/case twin)".into(),
        });
    }
    for d in t_dups {
        ops.push(Op {
            prior: None,
            side: Side::Target,
            action: Action::Note,
            path: d,
            from: None,
            size: None,
            mtime_ms: None,
            hash: None,
            link: None,
            mode: None,
            reason: "duplicate-after-normalization (kept first; NFC/case twin)".into(),
        });
    }

    match mode {
        "mirror" | "enrich" => {
            let mut adds: Vec<&ObservedEntry> = Vec::new();
            let mut dels: Vec<&ObservedEntry> = Vec::new();
            for (se, target_entry) in s_files.paired(&t_files) {
                match target_entry {
                    None => adds.push(se),
                    Some(te) => {
                        // One side's content could not be read, so there is no evidence to judge on.
                        // Not an Update: that would re-copy this file on every run for as long as
                        // the read keeps failing, and would silently overwrite the other side on the
                        // strength of a size-and-mtime guess. Conflicts are never auto-arbitrated
                        // here, and "I could not look" is exactly that case.
                        if evidence_missing(se, te) {
                            ops.push(Op {
                                prior: None,
                                side: Side::Target,
                                action: Action::Conflict,
                                path: observed_path(te),
                                from: None,
                                size: None,
                                mtime_ms: None,
                                hash: None,
                                link: None,
                                mode: None,
                                reason: "evidence-unavailable (content unreadable on one side)"
                                    .into(),
                            });
                        } else if !files_equal(se, te, win)
                            && (mode == "mirror"
                                || observed_file(se).mtime_ms
                                    > observed_file(te).mtime_ms.saturating_add(win))
                        {
                            let reason = if mode == "mirror" {
                                "differs-master-wins"
                            } else {
                                "source-newer"
                            };
                            // The update writes onto a file that already exists on target: open it with target's own spelling, don't rewrite the other side's form
                            ops.push(Op {
                                prior: None,
                                side: Side::Target,
                                action: Action::Update,
                                path: observed_path(te),
                                from: None,
                                size: Some(observed_file(se).size),
                                mtime_ms: Some(observed_file(se).mtime_ms),
                                hash: observed_file(se).identity.plan_hash(),
                                link: None,
                                mode: None,
                                reason: reason.into(),
                            });
                        }
                    }
                }
            }
            if mode == "mirror" {
                for (te, source_entry) in t_files.paired(&s_files) {
                    if source_entry.is_none() {
                        dels.push(te);
                    }
                }
                let (moves, rest_adds, rest_dels) = detect_moves(adds, dels);
                for m in moves {
                    let base = if m.rename_in_place {
                        "rename-detected-by-hash"
                    } else {
                        "move-detected-by-hash"
                    };
                    let reason = move_reason(base, &m);
                    ops.push(Op {
                        prior: None,
                        side: Side::Target,
                        action: Action::Move,
                        path: m.to,
                        from: Some(m.from),
                        size: Some(m.size),
                        mtime_ms: Some(m.mtime_ms),
                        hash: Some(m.hash),
                        link: None,
                        mode: m.mode,
                        reason,
                    });
                }
                for a in rest_adds {
                    push_unpaired_file(&mut ops, Action::Copy, Side::Target, a, "only-in-source");
                }
                for d in rest_dels {
                    push_unpaired_file(
                        &mut ops,
                        Action::Delete,
                        Side::Target,
                        d,
                        "gone-from-source",
                    );
                }
                let (s_dirs, _) = map_of(source, ObservedEntryKind::Directory, &unread);
                let (t_dirs, _) = map_of(target, ObservedEntryKind::Directory, &unread);
                for (te, source_entry) in t_dirs.paired(&s_dirs) {
                    // An ancestor of an unread subtree stays: removing it would remove the subtree
                    // too, which is the loss the suppression exists to prevent arriving one level
                    // up. The directory outliving its contents is the safe half of that trade.
                    if source_entry.is_none() && !unread.encloses_unread(te.path().as_str()) {
                        ops.push(Op {
                            prior: None,
                            side: Side::Target,
                            action: Action::DeleteDir,
                            path: observed_path(te),
                            from: None,
                            size: None,
                            mtime_ms: None,
                            hash: None,
                            link: None,
                            mode: None,
                            reason: "dir-gone-from-source".into(),
                        });
                    }
                }
            } else {
                for a in adds {
                    push_unpaired_file(&mut ops, Action::Copy, Side::Target, a, "only-in-source");
                }
            }
        }
        "sync" => {
            let arch_files = archive.map(|a| map_of(a, ObservedEntryKind::File, &unread).0);
            let archive_entry = |entry: &ObservedEntry| {
                let key = crate::foundation::text::norm_key(entry.path().as_str(), ci);
                arch_files.as_ref()?.get(&key)
            };
            let has_archive = archive.is_some();
            let mut s_adds: Vec<&ObservedEntry> = Vec::new();
            let mut t_adds: Vec<&ObservedEntry> = Vec::new();
            let mut del_on_target: Vec<&ObservedEntry> = Vec::new();
            let mut del_on_source: Vec<&ObservedEntry> = Vec::new();

            for (se, target_entry) in s_files.paired(&t_files) {
                match target_entry {
                    Some(te) => {
                        if evidence_missing(se, te) {
                            // Same reasoning as the mirror lane: with one side unreadable, neither
                            // the archive generations nor the mtime tiebreak below are standing on
                            // anything.
                            ops.push(Op {
                                prior: None,
                                side: Side::Target,
                                action: Action::Conflict,
                                path: observed_path(se),
                                from: None,
                                size: None,
                                mtime_ms: None,
                                hash: None,
                                link: None,
                                mode: None,
                                reason: "evidence-unavailable (content unreadable on one side)"
                                    .into(),
                            });
                            continue;
                        }
                        if files_equal(se, te, win) {
                            continue;
                        }
                        if has_archive {
                            // Historic generations distinguish a lagging side from a concurrent edit.
                            // One side merely being **behind** (stuck on some old version) is not a concurrent edit —
                            // syncthing achieves the same thing with PreviousBlocksHash
                            // (`lib/protocol/bep_fileinfo.go:200-207`).
                            let r = archive_entry(se);
                            let sg = generation_of(se, r, win);
                            let tg = generation_of(te, r, win);
                            let push_to_source = |ops: &mut Vec<Op>, why: &str| {
                                ops.push(Op {
                                    prior: None,
                                    side: Side::Source,
                                    action: Action::Update,
                                    path: observed_path(se),
                                    from: None,
                                    size: Some(observed_file(te).size),
                                    mtime_ms: Some(observed_file(te).mtime_ms),
                                    hash: observed_file(te).identity.plan_hash(),
                                    link: None,
                                    mode: None,
                                    reason: why.into(),
                                });
                            };
                            let push_to_target = |ops: &mut Vec<Op>, why: &str| {
                                ops.push(Op {
                                    prior: None,
                                    side: Side::Target,
                                    action: Action::Update,
                                    path: observed_path(te),
                                    from: None,
                                    size: Some(observed_file(se).size),
                                    mtime_ms: Some(observed_file(se).mtime_ms),
                                    hash: observed_file(se).identity.plan_hash(),
                                    link: None,
                                    mode: None,
                                    reason: why.into(),
                                });
                            };
                            match (sg, tg) {
                                // source sits on a known version, target has new content → target changed it
                                (Known(_), New) => push_to_source(&mut ops, "target-changed"),
                                (New, Known(_)) => push_to_target(&mut ops, "source-changed"),
                                // Both sides sit on known versions but at different generations → the newer generation wins; not a conflict
                                (Known(a), Known(b)) if a < b => {
                                    push_to_target(&mut ops, "target-behind-by-generations")
                                }
                                (Known(a), Known(b)) if a > b => {
                                    push_to_source(&mut ops, "source-behind-by-generations")
                                }
                                // Concurrent edits and disputed samples both need conflict handling.
                                _ => ops.push(Op {
                                    prior: None,
                                    side: Side::Target,
                                    action: Action::Conflict,
                                    path: observed_path(se),
                                    from: None,
                                    size: None,
                                    mtime_ms: None,
                                    hash: None,
                                    link: None,
                                    mode: None,
                                    reason: "both-changed".into(),
                                }),
                            }
                        } else if resolve_newer {
                            if observed_file(se).mtime_ms >= observed_file(te).mtime_ms {
                                ops.push(Op {
                                    prior: None,
                                    side: Side::Target,
                                    action: Action::Update,
                                    path: observed_path(te),
                                    from: None,
                                    size: Some(observed_file(se).size),
                                    mtime_ms: Some(observed_file(se).mtime_ms),
                                    hash: observed_file(se).identity.plan_hash(),
                                    link: None,
                                    mode: None,
                                    reason: "differs-newer-wins".into(),
                                });
                            } else {
                                ops.push(Op {
                                    prior: None,
                                    side: Side::Source,
                                    action: Action::Update,
                                    path: observed_path(se),
                                    from: None,
                                    size: Some(observed_file(te).size),
                                    mtime_ms: Some(observed_file(te).mtime_ms),
                                    hash: observed_file(te).identity.plan_hash(),
                                    link: None,
                                    mode: None,
                                    reason: "differs-newer-wins".into(),
                                });
                            }
                        } else {
                            ops.push(Op {
                                prior: None,
                                side: Side::Target,
                                action: Action::Conflict,
                                path: observed_path(se),
                                from: None,
                                size: None,
                                mtime_ms: None,
                                hash: None,
                                link: None,
                                mode: None,
                                reason: "differs-no-archive".into(),
                            });
                        }
                    }
                    None => {
                        if has_archive {
                            if let Some(r) = archive_entry(se) {
                                if matches_archive(se, r, win) {
                                    del_on_source.push(se);
                                } else {
                                    ops.push(Op {
                                        prior: None,
                                        side: Side::Target,
                                        action: Action::Conflict,
                                        path: observed_path(se),
                                        from: None,
                                        size: None,
                                        mtime_ms: None,
                                        hash: None,
                                        link: None,
                                        mode: None,
                                        reason: "deleted-on-target-but-changed-on-source".into(),
                                    });
                                }
                                continue;
                            }
                        }
                        s_adds.push(se);
                    }
                }
            }
            for (te, source_entry) in t_files.paired(&s_files) {
                if source_entry.is_some() {
                    continue;
                }
                if has_archive {
                    if let Some(r) = archive_entry(te) {
                        if matches_archive(te, r, win) {
                            del_on_target.push(te);
                        } else {
                            ops.push(Op {
                                prior: None,
                                side: Side::Target,
                                action: Action::Conflict,
                                path: observed_path(te),
                                from: None,
                                size: None,
                                mtime_ms: None,
                                hash: None,
                                link: None,
                                mode: None,
                                reason: "deleted-on-source-but-changed-on-target".into(),
                            });
                        }
                        continue;
                    }
                }
                t_adds.push(te);
            }

            if has_archive {
                let (mv_on_target, rest_s_adds, rest_del_t) = detect_moves(s_adds, del_on_target);
                for m in mv_on_target {
                    let base = if m.rename_in_place {
                        "rename-on-source-replayed"
                    } else {
                        "move-on-source-replayed"
                    };
                    let reason = move_reason(base, &m);
                    ops.push(Op {
                        prior: None,
                        side: Side::Target,
                        action: Action::Move,
                        path: m.to,
                        from: Some(m.from),
                        size: Some(m.size),
                        mtime_ms: Some(m.mtime_ms),
                        hash: Some(m.hash),
                        link: None,
                        mode: m.mode,
                        reason,
                    });
                }
                let (mv_on_source, rest_t_adds, rest_del_s) = detect_moves(t_adds, del_on_source);
                for m in mv_on_source {
                    let base = if m.rename_in_place {
                        "rename-on-target-replayed"
                    } else {
                        "move-on-target-replayed"
                    };
                    let reason = move_reason(base, &m);
                    ops.push(Op {
                        prior: None,
                        side: Side::Source,
                        action: Action::Move,
                        path: m.to,
                        from: Some(m.from),
                        size: Some(m.size),
                        mtime_ms: Some(m.mtime_ms),
                        hash: Some(m.hash),
                        link: None,
                        mode: m.mode,
                        reason,
                    });
                }
                for a in rest_s_adds {
                    push_unpaired_file(&mut ops, Action::Copy, Side::Target, a, "added-on-source");
                }
                for a in rest_t_adds {
                    push_unpaired_file(&mut ops, Action::Copy, Side::Source, a, "added-on-target");
                }
                for d in rest_del_t {
                    push_unpaired_file(
                        &mut ops,
                        Action::Delete,
                        Side::Target,
                        d,
                        "deleted-on-source",
                    );
                }
                for d in rest_del_s {
                    push_unpaired_file(
                        &mut ops,
                        Action::Delete,
                        Side::Source,
                        d,
                        "deleted-on-target",
                    );
                }
            } else {
                let t_only: HashMap<&str, &str> = t_adds
                    .iter()
                    .filter_map(|entry| {
                        let file = observed_file(entry);
                        match &file.identity {
                            FileIdentityObservation::FullBlake3 { digest } => {
                                Some((digest.as_str(), file.path.as_str()))
                            }
                            FileIdentityObservation::SizeAndMtime
                            | FileIdentityObservation::SampledBlake3 { .. }
                            | FileIdentityObservation::Unreadable => None,
                        }
                    })
                    .collect();
                for a in &s_adds {
                    let file = observed_file(a);
                    if let FileIdentityObservation::FullBlake3 { digest } = &file.identity {
                        if let Some(&other) = t_only.get(digest.as_str()) {
                            ops.push(Op {
                                prior: None,
                                side: Side::Target,
                                action: Action::Note,
                                path: file.path.as_str().to_owned(),
                                from: Some(other.to_string()),
                                size: Some(file.size),
                                mtime_ms: None,
                                hash: None,
                                link: None,
                                mode: None,
                                reason: "possible-move-needs-archive".into(),
                            });
                        }
                    }
                }
                for a in s_adds {
                    push_unpaired_file(&mut ops, Action::Copy, Side::Target, a, "only-in-source");
                }
                for a in t_adds {
                    push_unpaired_file(&mut ops, Action::Copy, Side::Source, a, "only-in-target");
                }
                for d in del_on_target {
                    push_unpaired_file(
                        &mut ops,
                        Action::Delete,
                        Side::Target,
                        d,
                        "deleted-on-source",
                    );
                }
                for d in del_on_source {
                    push_unpaired_file(
                        &mut ops,
                        Action::Delete,
                        Side::Source,
                        d,
                        "deleted-on-target",
                    );
                }
            }
        }
        other => panic!("unknown mode: {other}"),
    }

    symlinks::plan(source, target, mode, &unread, &mut ops);

    permissions::apply(source, target, mode, copts, &s_files, &t_files, &mut ops);

    names::reject_case_collisions(source, target, ci, &mut ops);

    conflict_policy::resolve(source, target, copts, &s_files, &t_files, &mut ops);

    // Bind the losing entry to the immutable plan, including operations
    // introduced by conflict resolution and retention.
    for op in &mut ops {
        if op.link.is_some()
            || !matches!(op.action, Action::Update | Action::Chmod | Action::Delete)
        {
            continue;
        }
        let files = match op.side {
            Side::Source => &s_files,
            Side::Target => &t_files,
        };
        let key = crate::foundation::text::norm_key(&op.path, ci);
        if let Some(entry) = files.get(&key) {
            let file = observed_file(entry);
            if op.action == Action::Delete {
                op.hash = file.identity.plan_hash();
                op.size = Some(file.size);
            } else {
                op.prior = Some(Box::new(crate::model::plan::PriorEntry::file(file)));
            }
        }
    }
    drop((s_files, t_files));
    names::validate_backend_legality(source, target, &mut ops);

    order_operations(&mut ops);
    let conflict_count = ops.iter().filter(|o| o.action == Action::Conflict).count() as u64;
    Plan {
        header: PlanHeader {
            schema: crate::model::plan::PLAN_SCHEMA,
            kind: "plan".into(),
            mode: mode.into(),
            generated_at_ms: now_ms(),
            source_root: source.header.root.clone(),
            source_host: source.header.host.clone(),
            target_root: target.header.root.clone(),
            target_host: target.header.host.clone(),
            op_count: ops.len() as u64,
            conflict_count,
            source_entries: source.entries.len() as u64,
            target_entries: target.entries.len() as u64,
            source_excluded: source.header.excluded_dirs + source.header.excluded_files,
            target_excluded: target.header.excluded_dirs + target.header.excluded_files,
            source_walk_errors: source.header.walk_errors,
            target_walk_errors: target.header.walk_errors,
            source_walk_err_samples: source.header.walk_err_samples.clone(),
            target_walk_err_samples: target.header.walk_err_samples.clone(),
            source_icloud_stubs: source.header.icloud_stubs,
            target_icloud_stubs: target.header.icloud_stubs,
            source_icloud_stub_samples: source.header.icloud_stub_samples.clone(),
            target_icloud_stub_samples: target.header.icloud_stub_samples.clone(),
            source_unread_paths: unread_paths(source),
            target_unread_paths: unread_paths(target),
            source_unread_entries: suppressed_entries(source, &unread),
            target_unread_entries: suppressed_entries(target, &unread),
        },
        ops,
    }
}

pub(crate) fn order_operations(ops: &mut [Op]) {
    ops.sort_by(|a, b| {
        a.action
            .plan_rank()
            .cmp(&b.action.plan_rank())
            .then_with(|| {
                if a.action == Action::DeleteDir {
                    b.path
                        .matches('/')
                        .count()
                        .cmp(&a.path.matches('/').count())
                } else {
                    a.path.cmp(&b.path)
                }
            })
    });
}
