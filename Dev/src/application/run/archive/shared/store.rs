//! Two immutable copies of each agreed generation. Directory entries carry
//! content IDs, never paths supplied by the other client. A lone publication
//! is ambiguous and cannot supersede the last witnessed agreement.

use crate::foundation::names::APP_DIR;
use crate::fs::vfs::{Vfs, VfsEntryKind, WriteHint, WriteStaged};
use crate::model::table::TableArtifact;
use std::io::{self, Read};

use super::timeline::Origin;
use super::{catalog, invalid, publication, Pair};

pub(super) const MAX_BYTES: u64 = 128 * 1024 * 1024;
pub(super) const MAX_GENERATIONS: usize = 100_000;

pub(super) struct Directory {
    pub path: String,
    pub names: Vec<String>,
    pub policy: String,
    pub slots: Vec<[catalog::Slot; 2]>,
    pub compacted: usize,
    pub pending: Option<publication::Pending>,
}

pub(in crate::run) fn is_dir(root: &dyn Vfs, path: &str) -> io::Result<bool> {
    match root.stat(path)? {
        None => Ok(false),
        Some(m) if m.kind == VfsEntryKind::Directory => Ok(true),
        Some(_) => Err(invalid("Shared history directory is not a plain folder")),
    }
}

pub(in crate::run) fn stage(
    root: &dyn Vfs,
    folder: &str,
    name: &str,
    bytes: &[u8],
    verify: &dyn Fn() -> io::Result<()>,
) -> io::Result<Box<dyn WriteStaged>> {
    verify()?;
    if !is_dir(root, APP_DIR)? {
        root.mkdir_all(APP_DIR)?;
    }
    if !is_dir(root, folder)? {
        root.mkdir_all(folder)?;
    }
    if !is_dir(root, APP_DIR)? || !is_dir(root, folder)? {
        return Err(invalid("Shared history folder is missing"));
    }
    if bytes.is_empty() {
        return Err(invalid("Unexpected empty shared history record"));
    }
    let hint = WriteHint {
        mode: root.caps().unix_mode.yes().then_some(0o600),
        mtime_ms: None,
    };
    let mut stage = root.open_write(&format!("{folder}/{name}"), &hint)?;
    for chunk in bytes.chunks(256 * 1024) {
        stage.write(chunk)?;
    }
    stage.seal(true)?;
    if stage.staged_len()? != bytes.len() as u64 {
        return Err(invalid("Shared history stage size changed"));
    }
    let id = blake3::hash(bytes).to_hex();
    read_verified(
        stage.open_staged_read()?,
        id.as_str(),
        bytes.len() as u64,
        io::sink(),
    )?;
    Ok(stage)
}

fn read_verified(
    input: impl Read,
    digest: &str,
    size: u64,
    mut output: impl std::io::Write,
) -> io::Result<()> {
    if size > MAX_BYTES {
        return Err(invalid("Invalid size for a shared history file"));
    }
    // Verification alone must not allocate another full snapshot.
    let mut reader = input.take(size + 1);
    let mut hash = blake3::Hasher::new();
    let mut buffer = vec![0; (size + 1).min(480 * 1024) as usize];
    loop {
        let n = match reader.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        output.write_all(&buffer[..n])?;
    }
    if hash.count() != size || hash.finalize().to_hex().as_str() != digest {
        return Err(invalid("Shared history contents changed or are incomplete"));
    }
    Ok(())
}

pub(super) fn check_unidentified_root(root: &dyn Vfs) -> io::Result<()> {
    if is_dir(root, APP_DIR)?
        && root
            .read_dir_names(APP_DIR)?
            .iter()
            .any(|(name, _)| name.as_str().starts_with("shared-v1-"))
    {
        return Err(invalid("This folder has shared history but its identity is missing. Restore its lock ledger before syncing"));
    }
    Ok(())
}

pub(super) struct Version {
    pub table: TableArtifact,
    pub origin: Origin,
    pub encoded_bytes: u64,
}

struct Encoded(Vec<u8>);

impl std::io::Write for Encoded {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > MAX_BYTES as usize - self.0.len() {
            return Err(invalid("Shared history exceeds the supported size"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Directory {
    pub fn head(&self) -> Option<&String> {
        self.names.last()
    }

    pub fn verify_file(&self, root: &dyn Vfs, index: usize, len: u64) -> io::Result<()> {
        let name = self
            .names
            .get(index)
            .ok_or_else(|| invalid("Invalid shared version"))?;
        let path = format!("{}/{name}", self.path);
        let digest = name
            .split_once('-')
            .and_then(|(_, name)| name.strip_suffix(".jsonl"))
            .ok_or_else(|| invalid("Invalid version digest"))?;
        if !is_dir(root, APP_DIR)?
            || !is_dir(root, &self.path)?
            || !root
                .stat(&path)?
                .is_some_and(|m| m.kind == VfsEntryKind::File && m.size == len)
        {
            return Err(invalid("History path changed during compaction"));
        }
        read_verified(root.open_read(&path)?, digest, len, io::sink())
    }

    pub fn check_copies(
        &self,
        pair: &Pair<'_>,
        index: usize,
        budget: u64,
        output: impl std::io::Write,
    ) -> io::Result<Option<u64>> {
        let name = self
            .names
            .get(index)
            .ok_or_else(|| invalid("Unknown shared history version"))?;
        let path = format!("{}/{name}", self.path);
        let digest = name
            .split_once('-')
            .and_then(|(_, name)| name.strip_suffix(".jsonl"))
            .ok_or_else(|| invalid("Invalid shared history content ID"))?;
        let size = |root: &dyn Vfs| {
            root.stat(&path)?
                .filter(|m| m.kind == VfsEntryKind::File)
                .map(|meta| meta.size)
                .ok_or_else(|| invalid("Shared history file disappeared or changed type"))
        };
        if let Some(repair) = self
            .pending
            .as_ref()
            .filter(|_| index + 1 == self.names.len())
        {
            let (existing, missing) = match repair.missing {
                crate::model::plan::Side::Source => (pair.target, pair.source),
                crate::model::plan::Side::Target => (pair.source, pair.target),
            };
            if missing.stat(&path)?.is_some() || size(existing.as_ref())? != repair.length {
                return Err(invalid("Shared history changed during repair inspection"));
            }
            if repair.length > budget {
                return Ok(None);
            }
            read_verified(existing.open_read(&path)?, digest, repair.length, output)?;
            return Ok(Some(repair.length));
        }
        let (first, second) = pair.local_first();
        let len = size(first)?;
        if len == 0 || len > MAX_BYTES {
            return Err(invalid("Invalid shared history size"));
        }
        if len > budget {
            return Ok(None);
        }
        if len != size(second)? {
            return Err(invalid("Shared history sizes disagree"));
        }
        // Check both copies against the same content ID. Only one is
        // decoded. A version can never supply a path for a subsequent read.
        read_verified(second.open_read(&path)?, digest, len, io::sink())?;
        read_verified(first.open_read(&path)?, digest, len, output)?;
        Ok(Some(len))
    }

    pub fn recheck_head(&self, pair: &Pair<'_>) -> io::Result<()> {
        if let Some(last) = self.names.len().checked_sub(1) {
            self.check_copies(pair, last, MAX_BYTES, io::sink())?
                .ok_or_else(|| invalid("Invalid shared history size"))?;
        }
        Ok(())
    }

    pub fn read(&self, pair: &Pair<'_>, index: usize, budget: u64) -> io::Result<Option<Version>> {
        let mut bytes = Vec::new();
        let Some(len) = self.check_copies(pair, index, budget, &mut bytes)? else {
            return Ok(None);
        };
        let separator = bytes
            .iter()
            .take(512)
            .position(|b| *b == b'\n')
            .ok_or_else(|| invalid("Shared history origin missing"))?;
        let origin: Origin = serde_json::from_slice(&bytes[..separator])
            .map_err(|_| invalid("Malformed shared history origin"))?;
        if origin.schema != 1 {
            return Err(invalid("Unsupported shared history version"));
        }
        let table = TableArtifact::read_archive(&bytes[separator + 1..])?;
        Ok(Some(Version {
            table,
            origin,
            encoded_bytes: len,
        }))
    }

    pub fn publish(
        &self,
        pair: &Pair<'_>,
        table: &TableArtifact,
        origin: Origin,
        verify: &dyn Fn() -> io::Result<()>,
    ) -> io::Result<String> {
        if self.names.len() + 1 >= MAX_GENERATIONS {
            return Err(invalid("Shared history generation limit reached"));
        }
        let mut encoded = Encoded(serde_json::to_vec(&origin)?);
        encoded.0.push(b'\n');
        table.write_to(&mut encoded)?;
        let bytes = encoded.0;
        let digest = blake3::hash(&bytes).to_hex();
        let name = format!("{:016x}-{digest}.jsonl", self.names.len() + 1);
        let (local, remote) = pair.local_first();
        let first = stage(remote, &self.path, &name, &bytes, verify)?;
        let second = stage(local, &self.path, &name, &bytes, verify)?;
        let intent = publication::prepare(pair, self, &name, bytes.len() as u64, verify)?;
        self.recheck_head(pair)?;
        verify()?;
        first.check_publish_session()?;
        second.check_publish_session()?;
        first.commit_noreplace()?;
        // A lost reply leaves the two preparation records intact. A subsequent
        // Compare can distinguish this exact transaction from a rollback.
        verify()?;
        second.check_publish_session()?;
        second.commit_noreplace()?;
        let current = pair.capture()?;
        let directory = current
            .directory
            .as_ref()
            .ok_or_else(|| invalid("Missing published history"))?;
        if directory.pending.is_some() || directory.head() != Some(&name) {
            return Err(invalid("Shared history changed during publication"));
        }
        directory.recheck_head(pair)?;
        publication::retire(pair, self, &name, &intent, verify)?;
        Ok(name)
    }
}
