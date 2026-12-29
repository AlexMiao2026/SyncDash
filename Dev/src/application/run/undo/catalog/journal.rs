//! The OS releases the writer lock on process death. Only a complete,
//! checksummed prefix can be reviewed, and only on the initiating device.
//! The normal two-copy agreement remains mandatory for published records.

use super::{encode, invalid, validate_location, Change, Pair, Receipt, Scope, UndoRun, LIMIT};
use crate::foundation::{
    dirs,
    path::{RootRelativeDir, RootRelativePath},
    token::{is_lower_hex, random_token_128, TOKEN_HEX_LEN},
};
use crate::fs::local_root::LocalRoot;
use std::{
    collections::BTreeMap,
    fs::{File, TryLockError},
    io::{self, BufRead, BufReader, Read, Write},
    path::PathBuf,
};

use super::super::content;
use crate::foundation::path::EntryName;
use crate::model::{
    plan::Side,
    undo::{Inverse, Retained},
};

const JOURNAL_LIMIT: u64 = 4 * LIMIT;
type Key = (bool, RootRelativePath);

fn key(change: &Change) -> Key {
    (change.side == Side::Source, change.path.clone())
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    intent: Change,
    hold: Option<EntryName>,
}

struct Prefix {
    id: String,
    receipt: Receipt,
    pending: BTreeMap<Key, Intent>,
}

pub(super) fn directory(pair: Pair<'_>, scope: &Scope) -> io::Result<PathBuf> {
    let path = dirs::data_dir().join("undo-pending").join(&scope.id);
    validate_location(pair, &path)?;
    Ok(path)
}

pub(super) struct Journal {
    root: LocalRoot,
    path: RootRelativePath,
    file: File,
    chain: blake3::Hash,
    length: u64,
    active: std::collections::BTreeSet<Key>,
    pub(super) receipt: Receipt,
}

fn next(previous: blake3::Hash, bytes: &[u8]) -> blake3::Hash {
    let mut h = blake3::Hasher::new();
    h.update(previous.as_bytes());
    h.update(bytes);
    h.finalize()
}

impl Journal {
    pub(super) fn start(root: LocalRoot, receipt: Receipt) -> io::Result<Self> {
        let token = random_token_128().map_err(|e| io::Error::other(e.to_string()))?;
        let path = RootRelativePath::new(format!("{:016x}-{token}.journal", receipt.recorded_ms))
            .map_err(io::Error::other)?;
        let file = root.create_regular_file_new(&path)?;
        file.try_lock().map_err(io::Error::from)?;
        let chain = blake3::hash(path.as_str().as_bytes());
        let mut journal = Self {
            root,
            path,
            file,
            chain,
            length: 0,
            active: Default::default(),
            receipt,
        };
        journal.frame(serde_json::to_vec(&journal.receipt)?)?;
        journal.file.sync_all()?;
        journal.root.sync_parent(&journal.path)?;
        Ok(journal)
    }

    fn frame(&mut self, mut bytes: Vec<u8>) -> io::Result<()> {
        let chain = next(self.chain, &bytes);
        bytes.push(b'\t');
        bytes.extend_from_slice(chain.to_hex().as_bytes());
        bytes.push(b'\n');
        self.length += bytes.len() as u64;
        if self.length > JOURNAL_LIMIT {
            return Err(invalid("Undo journal size limit reached"));
        }
        self.file.write_all(&bytes)?;
        self.chain = chain;
        Ok(())
    }

    pub(super) fn pending(&self) -> bool {
        !self.active.is_empty()
    }

    pub(super) fn prepare(&mut self, change: Change, hold: Option<&str>) -> io::Result<()> {
        let hold = hold
            .map(|h| EntryName::try_from(h.rsplit('/').next().unwrap()).map_err(io::Error::other))
            .transpose()?;
        let key = key(&change);
        self.frame(serde_json::to_vec(&Intent {
            intent: change,
            hold,
        })?)?;
        self.file.sync_data()?;
        self.active.insert(key);
        Ok(())
    }

    pub(super) fn append(&mut self, change: Change) -> io::Result<()> {
        self.frame(serde_json::to_vec(&change)?)?;
        self.file.sync_data()?;
        self.active.remove(&key(&change));
        self.receipt.changes.push(change);
        Ok(())
    }

    pub(super) fn retire(self) -> io::Result<()> {
        self.root.remove_open_file(&self.path, &self.file)?;
        self.root.sync_parent(&self.path)
    }
}

fn read(root: &LocalRoot, name: &str) -> io::Result<Option<Prefix>> {
    let bad = || invalid("Invalid interrupted undo journal");
    let stem = name.strip_suffix(".journal").ok_or_else(bad)?;
    let (time, nonce) = stem.split_once('-').ok_or_else(bad)?;
    if !is_lower_hex(time, 16) || !is_lower_hex(nonce, TOKEN_HEX_LEN) {
        return Err(bad());
    }
    let file = root.open_read(&RootRelativePath::try_from(name).map_err(io::Error::other)?)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    if file.metadata()?.len() > JOURNAL_LIMIT {
        return Err(bad());
    }
    let mut reader = BufReader::new(file.take(JOURNAL_LIMIT + 1));
    let mut chain = blake3::hash(name.as_bytes());
    let mut receipt: Option<Receipt> = None;
    let mut line = Vec::new();
    let mut size = 0;
    let mut pending = BTreeMap::new();
    loop {
        line.clear();
        size += reader.read_until(b'\n', &mut line)? as u64;
        if size > JOURNAL_LIMIT {
            return Err(bad());
        }
        // A torn final write has no terminating newline. Never skip a damaged frame.
        let Some(frame) = line.strip_suffix(b"\n") else {
            break;
        };
        let split = frame.iter().rposition(|b| *b == b'\t').ok_or_else(bad)?;
        let content = &frame[..split];
        chain = next(chain, content);
        if chain.to_hex().as_bytes() != &frame[split + 1..] {
            return Err(bad());
        }
        match &mut receipt {
            Some(r) => {
                if content.starts_with(b"{\"intent\":") {
                    let intent: Intent = serde_json::from_slice(content)?;
                    pending.insert(key(&intent.intent), intent);
                } else {
                    let change: Change = serde_json::from_slice(content)?;
                    pending.remove(&key(&change));
                    r.changes.push(change);
                }
            }
            None => {
                let header: Receipt = serde_json::from_slice(content)?;
                if !header.changes.is_empty()
                    || header.recorded_ms > 9_007_199_254_740_991
                    || format!("{:016x}", header.recorded_ms) != time
                {
                    return Err(bad());
                }
                receipt = Some(header);
            }
        }
    }
    let Some(receipt) = receipt.filter(|r| !r.changes.is_empty() || !pending.is_empty()) else {
        return Ok(None);
    };
    Ok(Some(Prefix {
        id: format!("{stem}-{chain}.pending"),
        receipt,
        pending,
    }))
}

/// A restarted schedule may retry a transfer, but must not infer that a
/// missing name in an interrupted publication was a user deletion.
pub(super) fn check_scheduled(pair: Pair<'_>, scope: &Scope) -> io::Result<()> {
    let path = directory(pair, scope)?;
    if !path.try_exists()? {
        return Ok(());
    }
    let root = LocalRoot::open(path)?;
    let dir = RootRelativeDir::try_from("").map_err(io::Error::other)?;
    for entry in root.read_directory(&dir)?.entries {
        let name = entry.name.into_string();
        if !name.ends_with(".journal") {
            continue;
        }
        if let Some(prefix) = read(&root, &name)? {
            if prefix.pending.is_empty() {
                continue;
            }
            for change in load(pair, scope, &prefix.id)?
                .into_iter()
                .take(prefix.pending.len())
            {
                if !matches!(
                    super::super::review::inspect(pair, &change, false),
                    Ok(true)
                ) {
                    return Err(invalid(
                        "Review unresolved transactions in Undo before resuming scheduled sync.",
                    ));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn interrupted(
    pair: Pair<'_>,
    scope: &Scope,
    published: &BTreeMap<String, u8>,
) -> io::Result<Vec<UndoRun>> {
    let path = directory(pair, scope)?;
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let root = LocalRoot::open(path)?;
    let dir = RootRelativeDir::try_from("").map_err(io::Error::other)?;
    let mut runs = Vec::new();
    for entry in root.read_directory(&dir)?.entries {
        let name = entry.name.into_string();
        if !entry.metadata.is_file() || !name.ends_with(".journal") {
            continue;
        }
        let Prefix {
            id,
            receipt,
            pending,
        } = match read(&root, &name) {
            Ok(Some(value)) => value,
            Ok(None) => continue,
            Err(error) => {
                crate::log_warn!("undo", "Cannot read interrupted journal {name}: {error}");
                continue;
            }
        };
        if receipt.scope != scope.id || receipt.schema != 1 || !super::is_blake3_hex(&receipt.plan)
        {
            continue;
        }
        // The process may have exited after publishing but before retiring its journal.
        if let Ok((name, _)) = encode(&receipt) {
            if pending.is_empty() && published.get(&name) == Some(&3) {
                continue;
            }
        }
        runs.push(UndoRun {
            id,
            recorded_ms: receipt.recorded_ms,
            changes: receipt.changes.len() + pending.len(),
            complete: true,
            interrupted: true,
        });
    }
    Ok(runs)
}

pub(super) fn load(pair: Pair<'_>, scope: &Scope, id: &str) -> io::Result<Vec<Change>> {
    let stale = || invalid("Interrupted undo journal changed. Review again");
    let (stem, _) = id
        .strip_suffix(".pending")
        .and_then(|s| s.rsplit_once('-'))
        .ok_or_else(stale)?;
    let root = LocalRoot::open(directory(pair, scope)?)?;
    let Prefix {
        id: actual,
        mut receipt,
        pending,
    } = read(&root, &format!("{stem}.journal"))?.ok_or_else(stale)?;
    if id != actual {
        return Err(stale());
    }
    let mut holds = Vec::new();
    for intent in pending.into_values() {
        receipt.changes.push(intent.intent);
        holds.push(intent.hold);
    }
    let mut changes = super::orient(pair, scope, receipt)?;
    // orient reverses publication order. Reconcile only open intents, never
    // interpret a later deletion of a completed publication as a crash.
    for (change, hold) in changes.iter_mut().zip(holds.into_iter().rev()) {
        reconcile(pair, change, hold)?;
    }
    Ok(changes)
}

fn reconcile(pair: Pair<'_>, change: &mut Change, hold: Option<EntryName>) -> io::Result<()> {
    let root = content::root(pair, &change.side);
    content::validate_path(root, &change.path)?;
    if content::inspect(root, change.path.as_str())?.is_some() {
        return Ok(());
    }
    match (&change.inverse, hold) {
        (
            Inverse::Replace {
                original, store, ..
            },
            None,
        ) => {
            change.inverse = Inverse::Recover {
                original: original.clone(),
                store: store.clone(),
            };
        }
        (
            Inverse::Rename {
                from, published, ..
            },
            Some(name),
        ) => {
            content::validate_path(root, from)?;
            if content::inspect(root, from.as_str())?.is_none() {
                change.path = from.clone();
                change.inverse = Inverse::Recover {
                    original: published.clone(),
                    store: Retained::MoveHold { name },
                };
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{plan::Side, undo::Inverse};

    #[test]
    fn open_intent_recovers_a_displaced_original_and_protects_a_later_edit() {
        use crate::fs::vfs::{memory::MemVfs, Vfs};
        use crate::model::{digest::Blake3Digest, undo::Image};
        use crate::run::undo::{execute, review};
        use std::sync::Arc;
        let job = crate::job::Job {
            fsync: false,
            ..Default::default()
        };
        let memory = Arc::new(MemVfs::new("interrupted"));
        let source: Arc<dyn Vfs> = Arc::new(MemVfs::new("source"));
        let target: Arc<dyn Vfs> = memory.clone();
        let pair = Pair {
            job: &job,
            source: &source,
            target: &target,
        };
        let image = |b: &[u8]| Image::File {
            size: b.len() as u64,
            digest: Blake3Digest::hash_bytes(b),
            mtime_ms: 10,
            mode: None,
        };
        let change = || Change {
            side: Side::Target,
            path: RootRelativePath::try_from("mix").unwrap(),
            inverse: Inverse::Replace {
                published: image(b"new"),
                original: image(b"old"),
                store: Retained::Trash { batch: 1 },
            },
        };
        memory.seed_bytes(".syncdash/trash/1/mix", b"old", 10);
        let mut missing = change();
        reconcile(pair, &mut missing, None).unwrap();
        assert!(!review::inspect(pair, &missing, false).unwrap());
        execute::restore(pair, &[missing], &|| Ok(())).unwrap();
        assert!(content::matches(target.as_ref(), "mix", &image(b"old")).unwrap());
        memory.seed_bytes("mix", b"new", 10);
        let mut published = change();
        reconcile(pair, &mut published, None).unwrap();
        assert!(!review::inspect(pair, &published, false).unwrap());
        memory.seed_bytes("mix", b"own", 10);
        assert!(execute::restore(pair, &[published], &|| Ok(())).is_err());
        assert!(content::matches(target.as_ref(), "mix", &image(b"own")).unwrap());
    }

    #[test]
    fn only_unlocked_verified_prefixes_are_reviewable() {
        let temp =
            std::env::temp_dir().join(format!("syncdash-journal-{}", random_token_128().unwrap()));
        let root = LocalRoot::create(temp.clone()).unwrap();
        let receipt = Receipt {
            schema: 1,
            recorded_ms: 123,
            source_ledger: "a".into(),
            target_ledger: "b".into(),
            scope: "scope".into(),
            plan: "0".repeat(64),
            changes: vec![],
        };
        let mut writer = Journal::start(root.clone(), receipt).unwrap();
        let name = writer.path.as_str().to_owned();
        for path in ["folder", "folder/nested"] {
            writer
                .prepare(
                    Change {
                        side: Side::Source,
                        path: RootRelativePath::try_from(path).unwrap(),
                        inverse: Inverse::Directory,
                    },
                    None,
                )
                .unwrap();
            writer
                .append(Change {
                    side: Side::Source,
                    path: RootRelativePath::try_from(path).unwrap(),
                    inverse: Inverse::Directory,
                })
                .unwrap();
        }
        writer
            .prepare(
                Change {
                    side: Side::Source,
                    path: RootRelativePath::try_from("in-flight").unwrap(),
                    inverse: Inverse::Directory,
                },
                None,
            )
            .unwrap();
        assert!(writer.pending());
        assert!(read(&root, &name).unwrap().is_none());
        writer.file.write_all(b"{\"side\":").unwrap();
        drop(writer);
        let Prefix {
            receipt: prefix,
            pending,
            ..
        } = read(&root, &name).unwrap().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(prefix.changes.len(), 2);
        assert_eq!(prefix.changes[1].path.as_str(), "folder/nested");
        let path = temp.join(&name);
        let mut bytes = std::fs::read(&path).unwrap();
        let pos = bytes.iter().position(|b| *b == b'\n').unwrap() + 3;
        bytes[pos] ^= 1;
        std::fs::write(&path, bytes).unwrap();
        assert!(read(&root, &name).is_err());
        assert!(read(&root, "../escape.journal").is_err());
        drop(root);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(temp).unwrap();
    }
}
