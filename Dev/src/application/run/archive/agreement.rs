//! Advance a path's history only when the two post-Apply observations agree. Unselected
//! differences, late edits and edit-versus-delete conflicts keep their last common generation.

use std::collections::HashMap;

use crate::foundation::text::norm_key;
use crate::job::Job;
use crate::model::plan::{Action, Plan};
use crate::model::table::{roll_generations, ObservedEntry, TableArtifact, TableKind};
use crate::pipeline::compare::{files_equal, matches_archive, PathScope};

fn agreed(source: &ObservedEntry, target: &ObservedEntry, window: i64, escalate: bool) -> bool {
    match (source, target) {
        (ObservedEntry::File(_), ObservedEntry::File(_)) => {
            // The ordinary comparison escalates a disputed sample. Refresh cannot consider
            // those samples proof of agreement without the additional full reads.
            if escalate {
                matches_archive(source, target, window)
            } else {
                files_equal(source, target, window)
            }
        }
        (ObservedEntry::Directory(_), ObservedEntry::Directory(_)) => true,
        (ObservedEntry::Symlink(left), ObservedEntry::Symlink(right)) => {
            left.target == right.target
        }
        _ => false,
    }
}

#[derive(Default)]
struct Pair<'a> {
    source: Option<&'a ObservedEntry>,
    target: Option<&'a ObservedEntry>,
}

pub(super) fn reconcile(
    job: &Job,
    plan: &Plan,
    source: &mut TableArtifact,
    target: &TableArtifact,
    previous: Option<&TableArtifact>,
    published: &crate::pipeline::apply::PublishedCopies,
) {
    let options = job.compare_opts();
    let ci = options.case_insensitive;
    let window = [&source.header, &target.header]
        .into_iter()
        .filter_map(|h| h.vfs.as_ref())
        .fold(options.mtime_window_ms, |w, vfs| {
            w.max(i64::from(vfs.mtime_precision_ms))
        });
    let escalate = job.rigor_resolved().escalate;
    let conflicts = PathScope::from_paths(
        plan.ops
            .iter()
            .filter(|op| op.action == Action::Conflict)
            .map(|op| op.path.as_str()),
        ci,
    );
    let restores = PathScope::from_paths(
        plan.ops
            .iter()
            .filter(|op| op.action == Action::Conflict && op.reason == "possible-restored-version")
            .map(|op| op.path.as_str()),
        ci,
    );
    let unread = PathScope::from_paths(
        source
            .header
            .unread_paths
            .iter()
            .chain(&target.header.unread_paths)
            .map(|path| path.as_str())
            .chain(
                plan.header
                    .source_unread_paths
                    .iter()
                    .chain(&plan.header.target_unread_paths)
                    .map(String::as_str),
            ),
        ci,
    );

    // Detect collisions across kinds too. No spelling gets to stand in for its twin.
    let mut pairs = HashMap::<String, Pair>::with_capacity(source.entries.len());
    let mut collisions = Vec::new();
    for (left, entries) in [(true, &source.entries), (false, &target.entries)] {
        for entry in entries {
            let pair = pairs
                .entry(norm_key(entry.path().as_str(), ci))
                .or_default();
            let slot = if left {
                &mut pair.source
            } else {
                &mut pair.target
            };
            if slot.replace(entry).is_some() {
                collisions.push(entry.path().as_str());
            }
        }
    }
    // A folder can gain a twin after Compare. Its children may still have
    // unique keys, but their common parent is no longer unambiguous.
    let ambiguous = PathScope::from_paths(collisions.into_iter(), ci);
    let mut rows = Vec::with_capacity(source.entries.len());
    pairs.retain(|key, pair| {
        if ambiguous.covers_key(key) {
            return false;
        }
        if let (Some(left), Some(right)) = (pair.source, pair.target) {
            // Two conflicting versions must be judged afresh. A lone survivor instead needs
            // its old baseline, or the next Compare mistakes it for a new file to copy back.
            if conflicts.covers_key(key)
                && !published.contains_key(left.path().as_str())
                && !published.contains_key(right.path().as_str())
            {
                // A skipped restore still needs the old generation chain, or the next
                // Compare could feed it to an automatic newer-wins policy.
                return restores.covers_key(key);
            }
            if !unread.covers_key(key) && agreed(left, right, window, escalate) {
                let mut entry = left.clone();
                if let Some(file) = entry.as_file_mut() {
                    use crate::model::table::FileIdentityObservation;
                    let transfer = published
                        .get(file.path.as_str())
                        .or_else(|| published.get(right.path().as_str()));
                    if let Some((size, mtime, hash)) = transfer {
                        if matches!(
                            file.identity,
                            FileIdentityObservation::SizeAndMtime
                                | FileIdentityObservation::SampledBlake3 { .. }
                        ) && *size == file.size
                            && mtime.is_none_or(|t| t == file.mtime_ms || t == right.mtime_ms())
                        {
                            file.transferred_digest = Some(hash.clone());
                        }
                    }
                }
                rows.push(entry);
                return false;
            }
        }
        true
    });
    if let Some(old) = previous {
        roll_generations(&mut rows, &old.entries);
        for entry in &old.entries {
            let key = norm_key(entry.path().as_str(), ci);
            if pairs.contains_key(&key) || unread.covers_key(&key) {
                rows.push(entry.clone());
            }
        }
    }
    rows.sort_unstable_by(|a, b| a.path().as_str().cmp(b.path().as_str()));
    source.entries = rows;
    source.header.kind = TableKind::Archive;
    source.header.entry_count = source.entries.len() as u64;
}
