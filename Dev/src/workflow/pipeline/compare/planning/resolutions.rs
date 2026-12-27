//! Compare owns the complete, preconditioned alternatives for each ordinary file conflict.
//! Names and operations supplied by a UI never take part in reconstruction.

use std::collections::HashSet;
use std::io;

use super::super::conflicts::{conflict_name, is_conflict_copy};
use super::super::matching::name_rules::name_rules_of;
use super::{names, CompareOptions, ComparisonIndex, PathScope};
use crate::foundation::text::{fold, norm_key};
use crate::fs::vfs::NameRules;
use crate::model::plan::{Action, ConflictOffer, Op, Plan, PriorEntry, Side};
use crate::model::table::{ObservedEntry, ObservedFile, TableArtifact};
use crate::pipeline::filter::PathFilter;

struct Version<'a> {
    file: &'a ObservedFile,
    hash: String,
}

impl Version<'_> {
    fn path(&self) -> &str {
        self.file.path.as_str()
    }

    fn operation(
        &self,
        side: Side,
        action: Action,
        path: String,
        reason: &str,
        sync_mode: bool,
    ) -> Op {
        Op {
            side,
            action,
            path,
            from: None,
            prior: None,
            size: Some(self.file.size),
            mtime_ms: Some(self.file.mtime_ms),
            mode: if sync_mode { self.file.mode } else { None },
            hash: Some(self.hash.clone()),
            link: None,
            reason: reason.to_owned(),
        }
    }

    fn previous(&self) -> Box<PriorEntry> {
        let mut prior = PriorEntry::file(self.file);
        if let PriorEntry::File { hash, .. } = &mut prior {
            *hash = Some(self.hash.clone());
        }
        Box::new(prior)
    }
}

fn keep(
    side: Side,
    winner: Option<&Version<'_>>,
    other: Option<&Version<'_>>,
    parents: &names::Parents<'_>,
    sync_mode: bool,
) -> Op {
    let destination = match side {
        Side::Source => Side::Target,
        Side::Target => Side::Source,
    };
    let reason = format!("reviewed-keep-{}", side.as_str());
    if let Some(winner) = winner {
        if let Some(prior) = other {
            let mut op = winner.operation(
                destination,
                Action::Update,
                prior.path().to_owned(),
                &reason,
                sync_mode,
            );
            op.bind_update_paths(prior.path(), winner.path());
            op.prior = Some(prior.previous());
            return op;
        }
        let path = parents.on(&destination, winner.path());
        let mut op = winner.operation(destination, Action::Copy, path, &reason, sync_mode);
        op.from = (op.path != winner.path()).then(|| winner.path().to_owned());
        return op;
    }
    // Shape validation below requires at least one readable version.
    let survivor = other.expect("reviewed survivor");
    let missing = parents.on(&side, survivor.path());
    let mut op = survivor.operation(
        destination,
        Action::Delete,
        survivor.path().to_owned(),
        &reason,
        false,
    );
    op.from = (missing != survivor.path()).then(|| missing.clone());
    op.prior = Some(Box::new(PriorEntry::absent_peer(missing)));
    op
}

/// The source stays at its original name when both copies exist. For an
/// edit-versus-delete, honor the deletion and keep the edit under a new name.
fn both(
    source: Option<&Version<'_>>,
    target: Option<&Version<'_>>,
    primary: &Op,
    parents: &names::Parents<'_>,
    filter: &PathFilter,
    occupied: &mut HashSet<String>,
    sync_mode: bool,
) -> Vec<Op> {
    let (saved, side, peer, original) = match target {
        Some(saved) => (saved, Side::Target, Side::Source, source),
        None => (
            source.expect("reviewed survivor"),
            Side::Source,
            Side::Target,
            None,
        ),
    };
    // Two conflicts can have the same rounded timestamp. Choose the first
    // available spelling during Compare, never a new one during Apply.
    let Some(alias) = (1..=1024)
        .map(|ordinal| {
            let label = if ordinal == 1 {
                side.as_str().to_owned()
            } else {
                format!("{}-{ordinal}", side.as_str())
            };
            conflict_name(saved.path(), &label, saved.file.mtime_ms.max(0) as u64)
        })
        .find(|path| !occupied.contains(&fold(path)))
    else {
        return Vec::new();
    };
    let alternate = parents.on(&peer, &alias);
    if alias.rsplit('/').next().is_none_or(|name| name.len() > 255)
        || !filter.pass_file(&alias)
        || !filter.pass_file(&alternate)
    {
        return Vec::new();
    }
    occupied.insert(fold(&alias));
    let mut rename = saved.operation(
        side,
        Action::Move,
        alias.clone(),
        "reviewed-keep-both",
        true,
    );
    rename.from = Some(saved.path().to_owned());
    rename.prior = Some(Box::new(PriorEntry::Peer {
        path: original
            .map(|v| v.path().to_owned())
            .unwrap_or_else(|| parents.on(&peer, saved.path())),
        alternate: Some(alternate.clone()),
        hash: original.map(|v| v.hash.clone()),
        size: original.map(|v| v.file.size),
    }));
    let mut copy = saved.operation(
        peer,
        Action::Copy,
        alternate,
        "reviewed-keep-both",
        sync_mode,
    );
    copy.from = (copy.path != alias).then_some(alias);
    let mut steps = vec![rename, copy];
    if original.is_some() {
        let mut update = primary.clone();
        update.reason = "reviewed-keep-both".into();
        steps.push(update);
    }
    steps
}

fn supported(reason: &str, left: Option<&ObservedEntry>, right: Option<&ObservedEntry>) -> bool {
    match (left, right) {
        (Some(ObservedEntry::File(_)), Some(ObservedEntry::File(_))) => matches!(
            reason,
            "both-changed"
                | "differs-no-archive"
                | "possible-restored-version"
                | "escalated: sampled digests equal, mtime differs, full hashes differ"
        ),
        (Some(ObservedEntry::File(_)), None) => reason == "deleted-on-target-but-changed-on-source",
        (None, Some(ObservedEntry::File(_))) => reason == "deleted-on-source-but-changed-on-target",
        _ => false,
    }
}

/// A digest contradicted by a live read requests the same uncached retry as a normal update.
pub(crate) fn offer_resolutions(
    plan: &mut Plan,
    source: &TableArtifact,
    target: &TableArtifact,
    options: &CompareOptions,
    filter: &PathFilter,
    mut proof: impl FnMut(Side, &ObservedFile) -> io::Result<Option<String>>,
    path_supported: impl Fn(&Op) -> bool,
) -> io::Result<Option<String>> {
    if plan.header.mode != "sync"
        || plan.header.conflict_count == 0
        || source.header.walk_errors != 0
        || target.header.walk_errors != 0
        || source.header.icloud_stubs != 0
        || target.header.icloud_stubs != 0
    {
        return Ok(None);
    }
    let ci = options.case_insensitive;
    let unread = PathScope::unread(source, target, ci);
    let rows = ComparisonIndex::new(source, target, &unread);
    let parents = names::Parents::for_pair(&rows);
    let sync_mode = options.sync_mode
        && [source, target]
            .iter()
            .all(|s| name_rules_of(&s.header) != NameRules::Windows);
    // A new name must be free on both volumes, including case-folding volumes.
    let mut occupied: HashSet<String> = source
        .entries
        .iter()
        .chain(&target.entries)
        .map(|entry| fold(entry.path().as_str()))
        .chain(plan.ops.iter().map(|op| fold(&op.path)))
        .collect();
    let mut offers = Vec::new();
    for (index, row) in plan.ops.iter().enumerate() {
        if row.action != Action::Conflict
            || is_conflict_copy(&row.path)
            || unread.covers(&row.path)
            || rows.ambiguous.covers(&row.path)
        {
            continue;
        }
        let key = norm_key(&row.path, ci);
        let (a, b) = (rows.source.get(&key), rows.target.get(&key));
        if !supported(&row.reason, a, b) {
            continue;
        }
        let mut versions = [None, None];
        for (slot, side, entry) in [(0, Side::Source, a), (1, Side::Target, b)] {
            if let Some(file) = entry.and_then(ObservedEntry::as_file) {
                let Some(hash) = proof(side, file)? else {
                    return Ok(Some(row.path.clone()));
                };
                versions[slot] = Some(Version { file, hash });
            }
        }
        let [left, right] = versions.each_ref().map(Option::as_ref);
        let keep_source = keep(Side::Source, left, right, &parents, sync_mode);
        let keep_target = keep(Side::Target, right, left, &parents, sync_mode);
        let keep_both = both(
            left,
            right,
            &keep_source,
            &parents,
            filter,
            &mut occupied,
            sync_mode,
        );
        let mut offer = ConflictOffer {
            index,
            keep_source: vec![keep_source],
            keep_target: vec![keep_target],
            keep_both,
        };
        for steps in [
            &mut offer.keep_source,
            &mut offer.keep_target,
            &mut offer.keep_both,
        ] {
            names::validate_backend_legality(source, target, steps);
            if steps.iter().any(|op| {
                !op.action.is_executable() || !filter.pass_file(&op.path) || !path_supported(op)
            }) {
                steps.clear();
            }
        }
        if !(offer.keep_source.is_empty()
            && offer.keep_target.is_empty()
            && offer.keep_both.is_empty())
        {
            offers.push(offer);
        }
    }
    plan.header.conflict_choices = (!offers.is_empty()).then_some(offers);
    Ok(None)
}
