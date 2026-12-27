//! Two immutable copies of each agreed generation. Directory entries carry
//! content IDs, never paths supplied by the other client. A lone publication
//! is ambiguous and cannot supersede the last witnessed agreement.

use crate::foundation::names::{APP_DIR, TEMP_PREFIX};
use crate::fs::vfs::{Vfs, VfsEntryKind, WriteHint, WriteStaged};
use crate::model::digest::is_blake3_hex;
use crate::model::table::TableArtifact;
use std::io::{self, Read};

use super::timeline::Origin;
use super::{invalid, Pair};

const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_GENERATIONS: usize = 100_000;

pub(super) struct Directory {
    path: String,
    pub names: Vec<String>,
}

fn is_dir(root: &dyn Vfs, path: &str) -> io::Result<bool> {
    match root.stat(path)? {
        None => Ok(false),
        Some(m) if m.kind == VfsEntryKind::Directory => Ok(true),
        Some(_) => Err(invalid("Shared history directory is not a plain folder")),
    }
}

fn list(root: &dyn Vfs, dir: &str) -> io::Result<Vec<String>> {
    if !is_dir(root, APP_DIR)? || !is_dir(root, dir)? {
        return Ok(vec![]);
    }
    let mut names = Vec::new();
    for (name, kind) in root.read_dir_names(dir)? {
        let name = name.as_str();
        if kind != VfsEntryKind::File {
            return Err(invalid(
                "Unexpected directory or link inside shared history",
            ));
        }
        if !name.starts_with(TEMP_PREFIX) {
            names.push(name.to_owned());
        }
    }
    if names.len() >= MAX_GENERATIONS {
        return Err(invalid("Shared history generation limit reached"));
    }
    names.sort_unstable();
    for (index, name) in names.iter().enumerate() {
        let Some(digest) = name
            .strip_prefix(&format!("{:016x}-", index + 1))
            .and_then(|s| s.strip_suffix(".jsonl"))
        else {
            return Err(invalid(
                "Missing, duplicate or invalid shared history generation",
            ));
        };
        if !is_blake3_hex(digest) {
            return Err(invalid("Invalid shared history content ID"));
        }
    }
    Ok(names)
}

fn read_verified(
    input: impl Read,
    digest: &str,
    size: u64,
    mut output: impl std::io::Write,
) -> io::Result<()> {
    if size == 0 || size > MAX_BYTES {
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
    pub fn open(pair: &Pair<'_>, id: &str) -> io::Result<Self> {
        let path = format!("{APP_DIR}/shared-v1-{id}");
        let names = list(pair.source.as_ref(), &path)?;
        if list(pair.target.as_ref(), &path)? != names {
            return Err(invalid("Shared history differs between folders. Verify both folders and restore the matching history before syncing"));
        }
        Ok(Self { path, names })
    }

    pub fn head(&self) -> Option<&String> {
        self.names.last()
    }

    fn check_copies(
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
        let path = format!("{}/{name}", self.path);
        let prepare = |root: &dyn Vfs| -> io::Result<Box<dyn WriteStaged>> {
            verify()?;
            root.mkdir_all(&self.path)?;
            if !is_dir(root, APP_DIR)? || !is_dir(root, &self.path)? {
                return Err(invalid("Shared history folder is missing"));
            }
            let hint = WriteHint {
                mode: root.caps().unix_mode.yes().then_some(0o600),
                mtime_ms: None,
            };
            let mut stage = root.open_write(&path, &hint)?;
            for chunk in bytes.chunks(256 * 1024) {
                stage.write(chunk)?;
            }
            stage.seal(true)?;
            let size = stage.staged_len()?;
            read_verified(stage.open_staged_read()?, digest.as_str(), size, io::sink())?;
            Ok(stage)
        };
        let (local, remote) = pair.local_first();
        let first = prepare(remote)?;
        let second = prepare(local)?;
        verify()?;
        first.check_publish_session()?;
        second.check_publish_session()?;
        first.commit_noreplace()?;
        // No remote write is ever replayed on an ambiguous reply. A split
        // generation blocks the next compare instead of authorizing deletion.
        second.commit_noreplace()?;
        Ok(name)
    }
}
