//! Compact a contiguous range into 32 bytes per generation. The file name is
//! shorter than a snapshot name so Windows SFTP can enumerate the same roots.
//! Its proof covers the pair, policy, previous generation, range and contents.
use super::{catalog::Slot, fingerprint, invalid, store, Pair};
use crate::fs::vfs::{Vfs, VfsEntryKind};
use std::collections::BTreeMap;
use std::io::{self, Read};

pub(super) const ENTRY_BYTES: u64 = 32;
// Rechecking a segment before each removal must cost at most 8 KiB per root.
const SEGMENT_ENTRIES: usize = 256;

pub(super) struct IndexRecord {
    pub path: String,
    bytes: Vec<u8>,
}

impl IndexRecord {
    pub(super) fn check(&self, root: &dyn Vfs) -> io::Result<()> {
        let length = self.bytes.len() as u64;
        if !root
            .stat(&self.path)?
            .is_some_and(|m| m.kind == VfsEntryKind::File && m.size == length)
        {
            return Err(corrupt());
        }
        let mut actual = Vec::with_capacity(self.bytes.len() + 1);
        root.open_read(&self.path)?
            .take(length + 1)
            .read_to_end(&mut actual)?;
        if actual != self.bytes {
            return Err(corrupt());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, serde::Serialize, PartialEq, Eq, Debug)]
pub(super) struct Segment {
    pub start: usize,
    pub end: usize,
}

fn corrupt() -> io::Error {
    invalid("History index is incomplete, discontinuous or changed. Restore matching metadata")
}

impl Segment {
    fn name(
        self,
        path: &str,
        policy: &str,
        previous: Option<&String>,
        data: &[u8],
    ) -> io::Result<String> {
        let proof = fingerprint(&(
            "history-index-v1",
            path,
            policy,
            previous,
            self,
            blake3::hash(data).to_hex().as_str(),
        ))?;
        Ok(format!("{:016x}-{proof}.idx", self.start + 1))
    }

    fn encode(self, dir: &store::Directory) -> io::Result<(String, Vec<u8>)> {
        let mut data = Vec::new();
        for name in dir.names.get(self.start..self.end).ok_or_else(corrupt)? {
            let id = name
                .split_once('-')
                .and_then(|(_, id)| id.strip_suffix(".jsonl"))
                .ok_or_else(corrupt)?;
            let hash = blake3::Hash::from_hex(id).map_err(|_| corrupt())?;
            data.extend_from_slice(hash.as_bytes());
        }
        let previous = self.start.checked_sub(1).map(|n| &dir.names[n]);
        Ok((self.name(&dir.path, &dir.policy, previous, &data)?, data))
    }
}

/// Decode in generation order. A missing segment, a second claim to a range
/// or an index from a different pair cannot form a valid prefix.
pub(super) fn expand(
    root: &dyn Vfs,
    path: &str,
    policy: &str,
    indexes: BTreeMap<String, u64>,
    claims: &mut BTreeMap<String, Slot>,
) -> io::Result<()> {
    let mut start = 0;
    let mut previous = None;
    for (name, size) in indexes {
        if size == 0
            || size > SEGMENT_ENTRIES as u64 * ENTRY_BYTES
            || size % ENTRY_BYTES != 0
            || size / ENTRY_BYTES >= (store::MAX_GENERATIONS - start) as u64
        {
            return Err(corrupt());
        }
        let segment = Segment {
            start,
            end: start + (size / ENTRY_BYTES) as usize,
        };
        let file = format!("{path}/{name}");
        let mut data = Vec::new();
        root.open_read(&file)?
            .take(size + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 != size
            || segment.name(path, policy, previous.as_ref(), &data)? != name
        {
            return Err(corrupt());
        }
        for bytes in data.chunks_exact(ENTRY_BYTES as usize) {
            let hash = blake3::Hash::from_bytes(bytes.try_into().map_err(|_| corrupt())?);
            start += 1;
            let snapshot = format!("{start:016x}-{hash}.jsonl");
            claims.entry(snapshot.clone()).or_default().index = Some(segment);
            previous = Some(snapshot);
        }
    }
    Ok(())
}

impl store::Directory {
    pub(super) fn segment(&self, i: usize, end: usize) -> Segment {
        self.slots[i]
            .iter()
            .find_map(|slot| slot.index)
            .unwrap_or(Segment {
                start: i,
                end: end.min(i + SEGMENT_ENTRIES),
            })
    }

    /// A one-sided, interrupted index can only be completed as reviewed. Keep
    /// the original snapshots on both hosts until both full indexes agree.
    pub(super) fn publish_indexes(
        &self,
        pair: &Pair<'_>,
        end: usize,
        verify: &dyn Fn() -> io::Result<()>,
    ) -> io::Result<()> {
        let mut i = self.compacted;
        while i < end {
            let segment = self.segment(i, end);
            if segment.start != i || segment.end > end {
                return Err(corrupt());
            }
            let (name, bytes) = segment.encode(self)?;
            for (slot, root) in self.slots[i]
                .iter()
                .zip([pair.source.as_ref(), pair.target.as_ref()])
            {
                if slot.index.is_none() {
                    let stage = store::stage(root, &self.path, &name, &bytes, verify)?;
                    verify()?;
                    stage.check_publish_session()?;
                    stage.commit_noreplace()?;
                }
            }
            i = segment.end;
        }
        Ok(())
    }

    pub(super) fn index_record(&self, segment: Segment) -> io::Result<IndexRecord> {
        let (name, bytes) = segment.encode(self)?;
        Ok(IndexRecord {
            path: format!("{}/{name}", self.path),
            bytes,
        })
    }
}
