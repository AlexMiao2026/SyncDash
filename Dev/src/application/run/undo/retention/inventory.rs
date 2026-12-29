//! Treat a receipt and all of its originals as one retention unit. Never
//! infer ownership from a trash timestamp, version name or temporary prefix.

use super::{
    catalog, content,
    files::{File, Location},
    invalid, Pair, Scope, Side,
};
use crate::foundation::names::APP_DIR;
use crate::model::undo::{Change, Image, Inverse, Retained};
use crate::pipeline::apply::recovery;
use crate::store::version;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

#[derive(serde::Serialize)]
pub(super) struct Batch {
    pub id: String,
    pub time: u64,
    pub records: Vec<File>,
    pub payloads: Vec<File>,
    pub trash: usize,
    pub versions: Vec<(Location, String, String)>,
    pub stage: bool,
    pub protected: bool,
}

impl Batch {
    pub fn files(&self) -> impl Iterator<Item = &File> {
        self.records.iter().chain(&self.payloads)
    }

    pub fn bytes(&self) -> io::Result<u64> {
        self.files().try_fold(0u64, |total, file| {
            total
                .checked_add(file.size)
                .filter(|v| *v <= super::MAX_BYTES)
                .ok_or_else(|| invalid("Oversized recovery batch"))
        })
    }
}

pub(super) fn original(change: &Change) -> Option<(&Image, &Retained)> {
    match &change.inverse {
        Inverse::Replace {
            original, store, ..
        }
        | Inverse::Recover { original, store } => Some((original, store)),
        _ => None,
    }
}

/// A verified interrupted run can share a preservation group with another
/// receipt. Reserve the entire group even if its version was never indexed.
fn dependency(side: &Side, store: &Retained) -> (Location, String) {
    let key = match store {
        Retained::MoveHold { name } => format!("hold/{}", name.as_str()),
        Retained::Trash { batch } => format!("trash/{batch}"),
        Retained::LocalTrash { batch } => format!("local/{batch}"),
        Retained::Version { id } => format!("version/{}", id.as_str()),
    };
    (Location::side(side), key)
}

fn receipt(
    pair: Pair<'_>,
    scope: &Scope,
    run: &super::super::UndoRun,
    protected: bool,
    reserved: &BTreeSet<(Location, String)>,
) -> io::Result<Batch> {
    let (changes, size) = catalog::reviewed(pair, scope, &run.id)?;
    let (_, _, digest) = catalog::parse(&run.id)?;
    let records = if pair.job.shared_history {
        let path = format!("{}/{}", scope.folder(), run.id);
        vec![
            File::new(Location::Source, path.clone(), size, digest.into())?,
            File::new(Location::Target, path, size, digest.into())?,
        ]
    } else {
        vec![File::new(
            Location::Private,
            run.id.clone(),
            size,
            digest.into(),
        )?]
    };
    let mut batch = Batch {
        id: run.id.clone(),
        time: run.recorded_ms,
        records,
        payloads: Vec::new(),
        trash: 0,
        versions: Vec::new(),
        stage: false,
        protected,
    };
    let mut versions = BTreeMap::<(Location, String), BTreeMap<String, (u64, String)>>::new();
    for change in changes {
        let root = content::root(pair, &change.side);
        content::validate_path(root, &change.path)?;
        let Some((original, store)) = original(&change) else {
            continue;
        };
        if !reserved.is_empty() && reserved.contains(&dependency(&change.side, store)) {
            batch.protected = true;
        }
        let Image::File { digest, size, .. } = original else {
            return Err(invalid("A retained link needs manual review."));
        };
        let location = Location::side(&change.side);
        let rel = change.path.as_str();
        let (location, path) = match store {
            Retained::MoveHold { .. } => return Err(invalid("Pending move needs review.")),
            Retained::Trash { batch } => (location, format!("{APP_DIR}/trash/{batch}/{rel}")),
            Retained::LocalTrash { batch }
                if !pair.job.shared_history && root.local_root().is_some() =>
            {
                (
                    Location::Trash,
                    format!("{batch}/{}/{rel}", change.side.as_str()),
                )
            }
            Retained::LocalTrash { .. } => {
                return Err(invalid("Private trash belongs to another device."))
            }
            Retained::Version { id } => {
                let paths = versions
                    .entry((location, id.as_str().to_owned()))
                    .or_default();
                if paths
                    .insert(rel.to_owned(), (*size, digest.as_str().to_owned()))
                    .is_some()
                {
                    return Err(invalid("Ambiguous version reference."));
                }
                continue;
            }
        };
        batch.trash += 1;
        batch.payloads.push(File::new(
            location,
            path,
            *size,
            digest.as_str().to_owned(),
        )?);
    }
    for ((location, id), expected) in versions {
        let local = location
            .root(pair)
            .and_then(|r| r.local_root())
            .ok_or_else(|| invalid("Review this version from its original device."))?;
        let reviewed = version::review_owned(local, &id, &expected)?;
        batch.versions.push((location, id, reviewed.index_digest));
        for (name, size, hash) in reviewed.files {
            batch.payloads.push(File::new(location, name, size, hash)?);
        }
    }
    Ok(batch)
}

pub(super) fn read(pair: Pair<'_>, scope: &Scope, keep: usize) -> io::Result<(Vec<Batch>, usize)> {
    let mut batches = Vec::new();
    let mut excluded = 0;
    let mut complete = 0;
    let mut dependencies = BTreeSet::new();
    let mut shared = BTreeSet::new();
    let mut uncertain = false;
    let runs = catalog::inventory(pair)?;
    let mut reserved = BTreeSet::new();
    for run in runs.iter().filter(|r| r.interrupted) {
        for change in catalog::load(pair, &run.id)? {
            if let Some((_, store)) = original(&change) {
                reserved.insert(dependency(&change.side, store));
            }
        }
        excluded += 1;
    }
    for run in runs.into_iter().filter(|r| !r.interrupted) {
        if !run.complete {
            excluded += 1;
            uncertain = true;
            continue;
        }
        complete += 1;
        let batch = match receipt(pair, scope, &run, complete <= keep, &reserved) {
            Ok(batch) => batch,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                crate::log_warn!("retention", "Protected undo run {}: {error}", run.id);
                excluded += 1;
                uncertain = true;
                continue;
            }
            Err(error) => return Err(error),
        };
        batches.push(batch);
    }
    let probe = recovery::Probe {
        source: pair.source.as_ref(),
        target: pair.target.as_ref(),
        left: scope.source.clone(),
        right: scope.target.clone(),
    };
    for stage in recovery::rejected_stages(&probe, &pair.job.job_id)? {
        let id = stage.receipt.as_str().to_owned();
        batches.push(Batch {
            records: vec![File::new(
                Location::Checkpoints,
                id.clone(),
                stage.receipt_size,
                stage.receipt_digest,
            )?],
            payloads: vec![File::new(
                Location::side(&stage.side),
                stage.path.as_str().to_owned(),
                stage.size,
                stage.digest,
            )?],
            id,
            time: stage.modified,
            stage: true,
            protected: false,
            trash: 0,
            versions: Vec::new(),
        });
    }
    for batch in &batches {
        for file in &batch.payloads {
            if !dependencies.insert(file.key()) {
                shared.insert(file.key());
            }
        }
    }
    for batch in &mut batches {
        if (uncertain && !batch.stage && !batch.payloads.is_empty())
            || batch.payloads.iter().any(|f| shared.contains(&f.key()))
        {
            batch.protected = true;
        }
    }
    batches.sort_unstable_by(|a, b| (a.time, &a.id).cmp(&(b.time, &b.id)));
    Ok((batches, excluded))
}

pub(super) fn remove(
    pair: Pair<'_>,
    scope: &Scope,
    batches: &[Batch],
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    if batches.is_empty() {
        return Ok(());
    }
    let ticket = super::ticket::start(pair, scope, batches, check)?;
    // Invalidate logical references first. A crash can leave an orphan, never
    // an apparently restorable run pointing at intentionally deleted files.
    for batch in batches {
        for record in &batch.records {
            record.remove(pair, scope, check)?;
        }
    }
    for side in [Side::Source, Side::Target] {
        let indexes = batches
            .iter()
            .flat_map(|batch| &batch.versions)
            .filter(|(location, _, _)| *location == Location::side(&side))
            .map(|(_, id, digest)| (id.clone(), digest.clone()))
            .collect::<BTreeMap<_, _>>();
        if !indexes.is_empty() {
            let local = content::root(pair, &side)
                .local_root()
                .ok_or_else(|| invalid("Version root changed."))?;
            version::unlist_verified(local, &indexes, check)?;
        }
    }
    for batch in batches {
        for payload in &batch.payloads {
            payload.remove(pair, scope, check)?;
        }
    }
    check()?;
    ticket.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::path::RootRelativePath;
    use crate::fs::vfs::{memory::MemVfs, Vfs};
    use crate::model::{digest::Blake3Digest, undo::Receipt};
    use crate::run::undo::UndoRun;
    use std::sync::Arc;

    #[test]
    fn an_interrupted_journal_protects_only_its_matching_storage_groups() {
        let job = crate::job::Job {
            shared_history: true,
            ..Default::default()
        };
        let scope = Scope {
            id: "b".repeat(64),
            source: "left".into(),
            target: "right".into(),
        };
        let receipt_data = Receipt {
            schema: 1,
            recorded_ms: 1,
            plan: "a".repeat(64),
            scope: scope.id.clone(),
            source_ledger: scope.source.clone(),
            target_ledger: scope.target.clone(),
            changes: vec![Change {
                path: RootRelativePath::try_from("report").unwrap(),
                side: Side::Target,
                inverse: Inverse::Recover {
                    original: Image::File {
                        digest: Blake3Digest::hash_bytes(b"old"),
                        size: 3,
                        mode: None,
                        mtime_ms: 1,
                    },
                    store: Retained::Trash { batch: 4 },
                },
            }],
        };
        let bytes = serde_json::to_vec(&receipt_data).unwrap();
        let run = UndoRun {
            id: format!("{:016x}-00000001-{}.json", 1, blake3::hash(&bytes)),
            recorded_ms: 1,
            changes: 1,
            complete: true,
            interrupted: false,
        };
        let root = |id: &str| -> Arc<dyn Vfs> {
            let root = MemVfs::new(id);
            root.seed_bytes(&format!("{}/{}", scope.folder(), run.id), &bytes, 1);
            Arc::new(root)
        };
        let source = root("left");
        let target = root("right");
        let pair = Pair {
            job: &job,
            source: &source,
            target: &target,
        };
        let protected = |side, batch| {
            let reserved = BTreeSet::from([dependency(&side, &Retained::Trash { batch })]);
            receipt(pair, &scope, &run, false, &reserved)
                .unwrap()
                .protected
        };
        assert!(protected(Side::Target, 4));
        assert!(!protected(Side::Target, 5));
        assert!(!protected(Side::Source, 4));
    }
}
