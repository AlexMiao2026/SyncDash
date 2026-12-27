//! Reconstruct the same generation sequence from full snapshots and
//! mirrored index segments. A single index can never authorize a removal.
use super::{invalid, publication, segments, store, Pair};
use crate::foundation::names::{APP_DIR, TEMP_PREFIX};
use crate::fs::vfs::{Vfs, VfsEntryKind};
use crate::model::{digest::is_blake3_hex, plan::Side};
use std::{collections::BTreeMap, io};

#[derive(Default, Clone, serde::Serialize)]
pub(super) struct Slot {
    pub size: Option<u64>,
    pub index: Option<segments::Segment>,
}

fn list(root: &dyn Vfs, dir: &str, policy: &str) -> io::Result<BTreeMap<String, Slot>> {
    let mut claims: BTreeMap<String, Slot> = BTreeMap::new();
    if !store::is_dir(root, APP_DIR)? || !store::is_dir(root, dir)? {
        return Ok(claims);
    }
    let mut indexes = BTreeMap::new();
    for entry in root.read_dir(dir)? {
        let name = entry.name.as_str();
        if entry.meta.kind != VfsEntryKind::File {
            return Err(invalid(
                "Unexpected directory or link inside shared history",
            ));
        }
        if name.starts_with(TEMP_PREFIX) {
            continue;
        }
        if name.ends_with(".idx") {
            if indexes.insert(name.to_owned(), entry.meta.size).is_some()
                || indexes.len() >= store::MAX_GENERATIONS
            {
                return Err(invalid("Duplicate or excessive history indexes"));
            }
            continue;
        }
        if entry.meta.size == 0
            || entry.meta.size > store::MAX_BYTES
            || claims
                .entry(name.to_owned())
                .or_default()
                .size
                .replace(entry.meta.size)
                .is_some()
        {
            return Err(invalid("Invalid or duplicate shared history snapshot"));
        }
    }
    segments::expand(root, dir, policy, indexes, &mut claims)?;
    if claims.len() >= store::MAX_GENERATIONS {
        return Err(invalid("Shared history generation limit reached"));
    }
    for (index, name) in claims.keys().enumerate() {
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
    Ok(claims)
}

impl store::Directory {
    pub fn open(pair: &Pair<'_>, id: &str) -> io::Result<Self> {
        let path = format!("{APP_DIR}/shared-v1-{id}");
        let policy = pair.policy()?;
        let source = list(pair.source.as_ref(), &path, &policy)?;
        let target = list(pair.target.as_ref(), &path, &policy)?;
        let common = source.len().min(target.len());
        if source.len().abs_diff(target.len()) > 1
            || source.keys().zip(target.keys()).any(|(a, b)| a != b)
        {
            return Err(invalid("Shared history differs between folders. Protect both copies and restore the matching history before syncing"));
        }
        let names: Vec<_> = if source.len() >= target.len() {
            &source
        } else {
            &target
        }
        .keys()
        .cloned()
        .collect();
        let slots = names
            .iter()
            .map(|name| {
                [
                    source.get(name).cloned().unwrap_or_default(),
                    target.get(name).cloned().unwrap_or_default(),
                ]
            })
            .collect();
        let mut dir = Self {
            names,
            path,
            slots,
            policy,
            compacted: 0,
            pending: None,
        };
        for (i, pair) in dir.slots.iter().enumerate() {
            let marked = pair.iter().filter(|slot| slot.index.is_some()).count();
            if let Some(span) = pair.iter().find_map(|slot| slot.index) {
                if i + 2 >= common
                    || pair.iter().filter_map(|s| s.index).any(|s| s != span)
                    || (marked == 1 && span.start != dir.compacted)
                    || (marked == 2 && i != dir.compacted)
                {
                    return Err(invalid(
                        "Invalid or discontinuous compacted history. Restore matching metadata",
                    ));
                }
                if marked == 2 {
                    dir.compacted += 1;
                }
            }
            if i < common && marked < 2 && pair.iter().any(|slot| slot.size.is_none()) {
                return Err(invalid(
                    "Missing history snapshot without matching compaction records",
                ));
            }
        }
        if dir.names.len() > common {
            let missing = if source.len() == common {
                Side::Source
            } else {
                Side::Target
            };
            dir.pending = Some(publication::recognize(pair, &dir, missing)?);
            if common > 0 {
                // The previous full snapshot must still be present on both folders.
                dir.check_copies(pair, common - 1, store::MAX_BYTES, io::sink())?
                    .ok_or_else(|| invalid("The last common version is missing"))?;
            }
        }
        Ok(dir)
    }
}
