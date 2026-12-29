//! Undo is independent of agreement compaction. Shared pairs store identical
//! immutable receipts on both roots. Other jobs keep private receipts under
//! the initiating device's data directory. No manifest contains credentials.

mod journal;

use super::{invalid, UndoRun};
use crate::foundation::{
    dirs,
    names::{APP_DIR, TEMP_PREFIX},
    path::RootRelativePath,
    time::now_ms,
};
use crate::fs::{local_root::LocalRoot, lock::ledger_id, vfs::VfsEntryKind};
use crate::model::{
    digest::is_blake3_hex,
    plan::{Plan, Side},
    undo::{Change, Receipt},
};
use crate::pipeline::apply::{ApplyOptions, UndoWriter};
use crate::run::archive::shared::{fingerprint, store, Pair};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    path::PathBuf,
};

const LIMIT: u64 = 128 * 1024 * 1024;

pub(in crate::run) struct Recorder<'a> {
    pair: Pair<'a>,
    plan: &'a Plan,
    journal: Mutex<Option<journal::Journal>>,
    failed: AtomicBool,
}

impl<'a> Recorder<'a> {
    pub(in crate::run) fn for_job(
        pair: Pair<'a>,
        plan: &'a Plan,
        opts: &ApplyOptions,
    ) -> io::Result<Option<Self>> {
        let supported = [pair.source, pair.target]
            .into_iter()
            .all(|root| root.local_root().is_some() || root.caps().protocol == "sftp");
        if !supported || opts.trash.is_some() {
            return Ok(None);
        }
        if !pair.job.shared_history {
            validate_location(pair, &dirs::data_dir().join("undo"))?;
        }
        validate_location(pair, &dirs::data_dir().join("undo-pending"))?;
        Ok(Some(Self {
            pair,
            plan,
            journal: Mutex::default(),
            failed: AtomicBool::new(false),
        }))
    }
}

pub(super) struct Scope {
    pub(super) id: String,
    pub(super) source: String,
    pub(super) target: String,
}

impl Scope {
    pub(super) fn open(pair: Pair<'_>) -> io::Result<Option<Self>> {
        let (Some(source), Some(target)) = (ledger_id(pair.source)?, ledger_id(pair.target)?)
        else {
            return Ok(None);
        };
        if source == target {
            return Err(invalid("Undo requires distinct folder identities"));
        }
        let ids = [source.as_str().min(&target), source.as_str().max(&target)];
        let id = if pair.job.shared_history {
            fingerprint(&("shared-undo-v1", ids, pair.policy()?))?
        } else {
            fingerprint(&(
                "private-undo-v1",
                ids,
                pair.policy()?,
                &pair.job.job_id,
                &pair.job.mode,
                pair.source.identity(),
                pair.target.identity(),
            ))?
        };
        Ok(Some(Self { id, source, target }))
    }

    pub(super) fn folder(&self) -> String {
        format!("{APP_DIR}/undo-v1-{}", &self.id[..24])
    }

    pub(super) fn local(&self, pair: Pair<'_>) -> io::Result<PathBuf> {
        let dir = dirs::data_dir().join("undo").join(&self.id);
        validate_location(pair, &dir)?;
        Ok(dir)
    }
}

pub(super) fn validate_location(pair: Pair<'_>, dir: &std::path::Path) -> io::Result<()> {
    let mut existing = dir;
    while !existing.try_exists()? {
        existing = existing
            .parent()
            .ok_or_else(|| invalid("Cannot locate undo storage"))?;
    }
    let ancestor = existing.canonicalize()?;
    if !ancestor.is_dir() {
        return Err(invalid("Undo storage is not a directory"));
    }
    for root in [pair.source, pair.target]
        .into_iter()
        .filter_map(|v| v.local_root())
    {
        if ancestor.starts_with(root.display_path().canonicalize()?) {
            return Err(invalid(
                "Keep SyncDash's local state outside the synchronized folders",
            ));
        }
    }
    Ok(())
}

impl UndoWriter for Recorder<'_> {
    fn begin(&self, scheduled: bool) -> io::Result<()> {
        let scope =
            Scope::open(self.pair)?.ok_or_else(|| invalid("Missing undo folder identities"))?;
        if scheduled {
            journal::check_scheduled(self.pair, &scope)?;
        }
        let receipt = Receipt {
            schema: 1,
            recorded_ms: now_ms(),
            source_ledger: scope.source.clone(),
            target_ledger: scope.target.clone(),
            scope: scope.id.clone(),
            plan: self.plan.digest(),
            changes: Vec::new(),
        };
        let root = LocalRoot::create(journal::directory(self.pair, &scope)?)?;
        *self.journal.lock().unwrap() = Some(journal::Journal::start(root, receipt)?);
        Ok(())
    }

    fn check(&self) -> io::Result<()> {
        if self.failed.load(Ordering::Acquire) {
            return Err(invalid("Undo journal failed. Further changes stopped"));
        }
        Ok(())
    }

    fn prepare(&self, change: Change, hold: Option<&str>) -> io::Result<()> {
        let mut guard = self.journal.lock().unwrap();
        self.check()?;
        guard
            .as_mut()
            .ok_or_else(|| invalid("No active undo journal"))?
            .prepare(change, hold)
            .inspect_err(|_| self.failed.store(true, Ordering::Release))
    }

    fn pending(&self) -> bool {
        self.failed.load(Ordering::Acquire)
            || self
                .journal
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(journal::Journal::pending)
    }

    fn record(&self, change: Change) -> io::Result<()> {
        let mut guard = self.journal.lock().unwrap();
        self.check()?;
        let journal = guard
            .as_mut()
            .ok_or_else(|| invalid("No active undo journal"))?;
        journal
            .append(change)
            .inspect_err(|_| self.failed.store(true, Ordering::Release))
    }

    fn save(&self, verify: &dyn Fn() -> io::Result<()>) -> io::Result<()> {
        self.check()?;
        let journal = self
            .journal
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| invalid("No active undo journal"))?;
        if journal.pending() {
            return Err(invalid(
                "Unconfirmed file changes. Review the interrupted run in Undo.",
            ));
        }
        let pair = self.pair;
        let scope = Scope::open(pair)?.ok_or_else(|| invalid("Missing undo folder identities"))?;
        let manifest = &journal.receipt;
        if manifest.scope != scope.id
            || manifest.source_ledger != scope.source
            || manifest.target_ledger != scope.target
        {
            return Err(invalid("Undo folder identities changed during Apply"));
        }
        let count = manifest.changes.len();
        if count == 0 {
            return journal.retire();
        }
        let (name, bytes) = encode(manifest)?;
        verify()?;
        if pair.job.shared_history {
            let folder = scope.folder();
            let source = store::stage(pair.source.as_ref(), &folder, &name, &bytes, verify)?;
            let target = store::stage(pair.target.as_ref(), &folder, &name, &bytes, verify)?;
            verify()?;
            source.commit_noreplace()?;
            verify()?;
            target.commit_noreplace()?;
        } else {
            let root = LocalRoot::create(scope.local(pair)?)?;
            let mut stage = root.create_staged(
                &RootRelativePath::try_from(name.as_str()).map_err(io::Error::other)?,
            )?;
            stage.write_all(&bytes)?;
            stage.seal(true)?;
            verify()?;
            stage.commit_noreplace()?;
        }
        crate::log_info!(
            "apply",
            "Undo record {name} covers {count} completed changes"
        );
        journal.retire()
    }
}

fn encode(receipt: &Receipt) -> io::Result<(String, Vec<u8>)> {
    let bytes = serde_json::to_vec(receipt)?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid("Undo manifest exceeds 128 MiB"));
    }
    let id = blake3::hash(&bytes).to_hex();
    Ok((
        format!(
            "{:016x}-{:08x}-{id}.json",
            receipt.recorded_ms,
            receipt.changes.len()
        ),
        bytes,
    ))
}

pub(super) fn parse(name: &str) -> io::Result<(u64, usize, &str)> {
    let bad = || invalid("Invalid undo record name");
    let mut parts = name.strip_suffix(".json").ok_or_else(bad)?.split('-');
    let (Some(time), Some(count), Some(hash), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad());
    };
    if time.len() != 16 || count.len() != 8 || !is_blake3_hex(hash) {
        return Err(bad());
    }
    let ms = u64::from_str_radix(time, 16).map_err(|_| bad())?;
    let n = usize::from_str_radix(count, 16).map_err(|_| bad())?;
    if n == 0 || ms > 9_007_199_254_740_991 || format!("{ms:016x}-{n:08x}-{hash}.json") != name {
        return Err(bad());
    }
    Ok((ms, n, hash))
}

pub(super) fn list(pair: Pair<'_>, offset: usize) -> io::Result<Vec<UndoRun>> {
    Ok(inventory(pair)?
        .into_iter()
        .skip(offset)
        .take(super::PAGE)
        .collect())
}

pub(in crate::run) fn inventory(pair: Pair<'_>) -> io::Result<Vec<UndoRun>> {
    let Some(scope) = Scope::open(pair)? else {
        return Ok(Vec::new());
    };
    let mut names = BTreeMap::<String, u8>::new();
    if pair.job.shared_history {
        let folder = scope.folder();
        for (i, root) in [pair.source.as_ref(), pair.target.as_ref()]
            .into_iter()
            .enumerate()
        {
            if !store::is_dir(root, APP_DIR)? || !store::is_dir(root, &folder)? {
                continue;
            }
            for entry in root.read_dir(&folder)? {
                let name = entry.name.into_string();
                if name.starts_with(TEMP_PREFIX) {
                    continue;
                }
                parse(&name)?;
                if entry.meta.kind != VfsEntryKind::File || entry.meta.size > LIMIT {
                    return Err(invalid("Invalid undo metadata"));
                }
                *names.entry(name).or_default() |= 1 << i;
            }
        }
    } else if scope.local(pair)?.try_exists()? {
        let root = LocalRoot::open(scope.local(pair)?)?;
        let dir =
            crate::foundation::path::RootRelativeDir::try_from("").map_err(io::Error::other)?;
        for entry in root.read_directory(&dir)?.entries {
            let name = entry.name.into_string();
            if name.starts_with(TEMP_PREFIX) {
                continue;
            }
            parse(&name)?;
            if !entry.metadata.is_file() || entry.metadata.len() > LIMIT {
                return Err(invalid("Invalid local undo metadata"));
            }
            names.insert(name, 3);
        }
    }
    let mut runs = journal::interrupted(pair, &scope, &names)?;
    let published = names
        .into_iter()
        .map(|(id, seen)| {
            let (recorded_ms, changes, _) = parse(&id)?;
            Ok(UndoRun {
                id,
                recorded_ms,
                changes,
                complete: seen == 3,
                interrupted: false,
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    runs.extend(published);
    runs.sort_unstable_by(|a, b| b.id.cmp(&a.id));
    Ok(runs)
}

fn read(input: impl Read, digest: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT || blake3::hash(&bytes).to_hex().as_str() != digest {
        return Err(invalid("Undo record is incomplete or changed"));
    }
    Ok(bytes)
}

pub(super) fn load(pair: Pair<'_>, run: &str) -> io::Result<Vec<Change>> {
    let scope = Scope::open(pair)?.ok_or_else(|| invalid("Missing undo folder identities"))?;
    if run.ends_with(".pending") {
        return journal::load(pair, &scope, run);
    }
    orient(pair, &scope, published(pair, &scope, run)?.0)
}

pub(super) fn reviewed(pair: Pair<'_>, scope: &Scope, run: &str) -> io::Result<(Vec<Change>, u64)> {
    let (receipt, size) = published(pair, scope, run)?;
    Ok((orient(pair, scope, receipt)?, size))
}

fn published(pair: Pair<'_>, scope: &Scope, run: &str) -> io::Result<(Receipt, u64)> {
    let (time, count, digest) = parse(run)?;
    let bytes = if pair.job.shared_history {
        let folder = scope.folder();
        let path = format!("{folder}/{run}");
        let mut first = None;
        for root in [pair.source.as_ref(), pair.target.as_ref()] {
            if !store::is_dir(root, APP_DIR)?
                || !store::is_dir(root, &folder)?
                || !root
                    .stat(&path)?
                    .is_some_and(|m| m.kind == VfsEntryKind::File && m.size <= LIMIT)
            {
                return Err(invalid("The undo record must exist on both folders"));
            }
            let stream = root.open_read(&path)?;
            if first.is_none() {
                first = Some(read(stream, digest)?);
            } else {
                let mut hash = blake3::Hasher::new();
                let n = io::copy(&mut stream.take(LIMIT + 1), &mut hash)?;
                if n > LIMIT || hash.finalize().to_hex().as_str() != digest {
                    return Err(invalid("Undo records disagree"));
                }
            }
        }
        first.ok_or_else(|| invalid("Missing undo record"))?
    } else {
        let root = LocalRoot::open(scope.local(pair)?)?;
        let path = RootRelativePath::try_from(run).map_err(io::Error::other)?;
        read(root.open_read(&path)?, digest)?
    };
    let receipt: Receipt = serde_json::from_slice(&bytes)?;
    if receipt.schema != 1
        || receipt.scope != scope.id
        || receipt.recorded_ms != time
        || !is_blake3_hex(&receipt.plan)
        || receipt.changes.len() != count
    {
        return Err(invalid("Undo record is for a different job or policy"));
    }
    Ok((receipt, bytes.len() as u64))
}

fn orient(pair: Pair<'_>, scope: &Scope, mut receipt: Receipt) -> io::Result<Vec<Change>> {
    if receipt.schema != 1 || receipt.scope != scope.id || !is_blake3_hex(&receipt.plan) {
        return Err(invalid("Undo evidence is for a different job or policy"));
    }
    if receipt.source_ledger == scope.target
        && receipt.target_ledger == scope.source
        && pair.job.shared_history
    {
        for entry in &mut receipt.changes {
            entry.side = match entry.side {
                Side::Source => Side::Target,
                Side::Target => Side::Source,
            };
        }
    } else if receipt.source_ledger != scope.source || receipt.target_ledger != scope.target {
        return Err(invalid("Undo record identifies different folders"));
    }
    receipt.changes.reverse();
    Ok(receipt.changes)
}
