//! Only complete, authenticated receipts can repair a version index. Orphan
//! candidates are informational, including groups possibly owned by other jobs.
use super::{
    catalog, content, fingerprint, grant, invalid, inventory, scope, ticket, Pair, Scope, Side,
    SingleTargetJob,
};
use crate::foundation::names::{APP_DIR, VERSION_STORE_DIR};
use crate::fs::vfs::{Vfs, VfsEntryKind};
use crate::model::undo::{Image, Retained};
use crate::store::version::repair as version;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

#[derive(Default, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct RepairPreview {
    #[ts(type = "number")]
    pub indexes: usize,
    pub interrupted_cleanup: bool,
    #[ts(type = "number")]
    pub unreferenced: usize,
    #[ts(type = "number")]
    pub protected: usize,
    pub examples: Vec<String>,
    pub approval: Option<String>,
}
struct Review {
    preview: RepairPreview,
    indexes: BTreeMap<usize, version::Plan>,
    ticket: Option<String>,
}

#[derive(Default)]
struct Groups {
    evidence: version::Evidence,
    referenced: BTreeSet<String>,
    excluded: BTreeSet<String>,
    owners: BTreeMap<String, String>,
}

fn references(pair: Pair<'_>, preview: &mut RepairPreview) -> io::Result<[Groups; 2]> {
    let mut groups = [Groups::default(), Groups::default()];
    for run in catalog::inventory(pair)? {
        if !run.complete {
            preview.protected += 1;
            continue;
        }
        let changes = match catalog::load(pair, &run.id) {
            Ok(changes) => changes,
            Err(e) => {
                crate::log_warn!("repair", "Protected undo run {}: {e}", run.id);
                preview.protected += 1;
                continue;
            }
        };
        for change in changes {
            let Some((original, store)) = inventory::original(&change) else {
                continue;
            };
            let group = &mut groups[usize::from(change.side == Side::Target)];
            match store {
                Retained::Trash { batch } => {
                    group.referenced.insert(format!("{APP_DIR}/trash/{batch}"));
                }
                Retained::Version { id } => {
                    let key = id.as_str();
                    group
                        .referenced
                        .insert(format!("{VERSION_STORE_DIR}/{key}"));
                    let owner = group
                        .owners
                        .entry(key.to_owned())
                        .or_insert_with(|| run.id.clone());
                    if run.interrupted
                        || owner != &run.id
                        || content::validate_path(content::root(pair, &change.side), &change.path)
                            .is_err()
                    {
                        group.excluded.insert(key.to_owned());
                        continue;
                    }
                    let Image::File { size, digest, .. } = original else {
                        group.excluded.insert(key.to_owned());
                        continue;
                    };
                    let files = group.evidence.entry(key.to_owned()).or_default();
                    if files
                        .insert(
                            change.path.as_str().to_owned(),
                            (*size, digest.as_str().to_owned()),
                        )
                        .is_some()
                    {
                        group.excluded.insert(key.to_owned());
                    }
                }
                Retained::MoveHold { .. } | Retained::LocalTrash { .. } => {}
            }
        }
    }
    Ok(groups)
}

fn orphans(
    root: &dyn Vfs,
    side: &Side,
    groups: &Groups,
    preview: &mut RepairPreview,
) -> io::Result<()> {
    for dir in [VERSION_STORE_DIR.to_owned(), format!("{APP_DIR}/trash")] {
        let Some(meta) = content::inspect(root, &dir)? else {
            continue;
        };
        if meta.kind != VfsEntryKind::Directory {
            preview.protected += 1;
            continue;
        }
        for (name, kind) in root.read_dir_names(&dir)? {
            let path = format!("{dir}/{}", name.as_str());
            if kind != VfsEntryKind::Directory || groups.referenced.contains(&path) {
                continue;
            }
            // Completed cleanup leaves empty directories behind.
            let mut dirs = vec![path.clone()];
            'scan: while let Some(next) = dirs.pop() {
                for (child, kind) in root.read_dir_names(&next)? {
                    if kind == VfsEntryKind::Directory {
                        dirs.push(format!("{next}/{}", child.as_str()));
                    } else {
                        preview.unreferenced += 1;
                        if preview.examples.len() < 8 {
                            preview.examples.push(format!("{} / {path}", side.as_str()));
                        }
                        break 'scan;
                    }
                }
            }
        }
    }
    Ok(())
}

fn review(pair: Pair<'_>, scope: &Scope) -> io::Result<Review> {
    let ticket = ticket::pending(scope)?;
    let mut preview = RepairPreview {
        interrupted_cleanup: ticket.is_some(),
        ..Default::default()
    };
    let groups = references(pair, &mut preview)?;
    let mut indexes = BTreeMap::new();
    for (i, (side, mut group)) in [Side::Source, Side::Target]
        .into_iter()
        .zip(groups)
        .enumerate()
    {
        let root = content::root(pair, &side);
        orphans(root, &side, &group, &mut preview)?;
        for id in &group.excluded {
            group.evidence.remove(id);
        }
        preview.protected += group.excluded.len();
        let Some(local) = root.local_root() else {
            preview.protected += group.evidence.len();
            continue;
        };
        match version::inspect(local, &group.evidence) {
            Ok(plan) => {
                preview.protected += plan.protected;
                preview.indexes += plan.changes.len();
                for id in plan.changes.keys().take(8) {
                    preview
                        .examples
                        .push(format!("Repair {} / {id}", side.as_str()));
                }
                indexes.insert(i, plan);
            }
            Err(error) => {
                crate::log_warn!("repair", "Protected {} index: {error}", side.as_str());
                preview.protected += 1;
            }
        }
    }
    preview.examples.sort();
    if preview.indexes > 0 || ticket.is_some() {
        preview.approval = Some(fingerprint(&(
            "storage-repair-v1",
            grant::binding(pair, scope)?,
            &indexes,
            &ticket,
            &preview,
        ))?);
    }
    Ok(Review {
        preview,
        indexes,
        ticket,
    })
}

pub fn preview(job: &SingleTargetJob) -> io::Result<RepairPreview> {
    crate::run::roots::with_pair(job, |pair| Ok(review(pair, &scope(pair)?)?.preview))
}

pub fn apply(job: &SingleTargetJob, approval: &str) -> io::Result<RepairPreview> {
    crate::run::roots::with_pair(job, |pair| {
        let before = scope(pair)?;
        let (_root, _lock) = grant::lock(pair.job)?;
        let stale = || invalid("Recovery storage changed. Inspect the files again.");
        if review(pair, &before)?.preview.approval.as_deref() != Some(approval) {
            return Err(stale());
        }
        crate::pipeline::apply::with_history_leases(pair.source, pair.target, |_, check| {
            let scope = scope(pair)?;
            let reviewed = review(pair, &scope)?;
            if reviewed.preview.approval.as_deref() != Some(approval) {
                return Err(stale());
            }
            for (i, plan) in &reviewed.indexes {
                let root = [pair.source, pair.target][*i]
                    .local_root()
                    .ok_or_else(stale)?;
                version::publish(root, plan, check)?;
            }
            if let Some(hash) = reviewed.ticket {
                ticket::archive(&scope, &hash, check)?;
            }
            Ok(RepairPreview {
                approval: None,
                ..reviewed.preview
            })
        })
    })
}
