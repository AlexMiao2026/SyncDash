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

const JOURNAL_LIMIT: u64 = 2 * LIMIT;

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

    pub(super) fn append(&mut self, change: Change) -> io::Result<()> {
        self.frame(serde_json::to_vec(&change)?)?;
        self.file.sync_data()?;
        self.receipt.changes.push(change);
        Ok(())
    }

    pub(super) fn retire(self) -> io::Result<()> {
        self.root.remove_open_file(&self.path, &self.file)?;
        self.root.sync_parent(&self.path)
    }
}

fn read(root: &LocalRoot, name: &str) -> io::Result<Option<(String, Receipt)>> {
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
            Some(r) => r.changes.push(serde_json::from_slice(content)?),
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
    let Some(receipt) = receipt.filter(|r| !r.changes.is_empty()) else {
        return Ok(None);
    };
    Ok(Some((format!("{stem}-{chain}.pending"), receipt)))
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
        let (id, receipt) = match read(&root, &name) {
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
            if published.get(&name) == Some(&3) {
                continue;
            }
        }
        runs.push(UndoRun {
            id,
            recorded_ms: receipt.recorded_ms,
            changes: receipt.changes.len(),
            complete: true,
            interrupted: true,
        });
    }
    Ok(runs)
}

pub(super) fn load(pair: Pair<'_>, scope: &Scope, id: &str) -> io::Result<Receipt> {
    let stale = || invalid("Interrupted undo journal changed. Review again");
    let (stem, _) = id
        .strip_suffix(".pending")
        .and_then(|s| s.rsplit_once('-'))
        .ok_or_else(stale)?;
    let root = LocalRoot::open(directory(pair, scope)?)?;
    let (actual, receipt) = read(&root, &format!("{stem}.journal"))?.ok_or_else(stale)?;
    if id != actual {
        return Err(stale());
    }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{plan::Side, undo::Inverse};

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
                .append(Change {
                    side: Side::Source,
                    path: RootRelativePath::try_from(path).unwrap(),
                    inverse: Inverse::Directory,
                })
                .unwrap();
        }
        assert!(read(&root, &name).unwrap().is_none());
        writer.file.write_all(b"{\"side\":").unwrap();
        drop(writer);
        let (_, prefix) = read(&root, &name).unwrap().unwrap();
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
