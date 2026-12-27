//! The normal walk remains authoritative for membership, exclusions and spelling.
//! Only full digests from the persisted per-root index can form a candidate page.
//! Compare accepts that page after a fresh, matching proof from the owning host.
use std::io;

use crate::foundation::path::parent;
use crate::fs::vfs::Vfs;
use crate::model::chunk::directory::{
    Listing, Member, Page, Reply, MAX_BATCH_BYTES, MAX_FILES, MAX_REQUEST, PAGE_BYTES, PAGE_FILES,
};
use crate::model::chunk::DELTA_MIN_SIZE;
use crate::model::digest::Blake3Digest;
use crate::model::table::FileIdentityObservation;
use crate::obs::progress::PhaseProgress;
use crate::store::hashcache::HashCache;

use super::super::{model::PendingFile, ScanMetrics};

mod membership;

fn prior(cache: &HashCache, file: &PendingFile) -> Option<Blake3Digest> {
    let row = cache.get(&file.relative)?;
    let FileIdentityObservation::FullBlake3 { digest } = &row.identity else {
        return None;
    };
    (row.size == file.size && row.mtime_ms == file.mtime_ms).then(|| digest.clone())
}

fn page(pending: &[PendingFile], indexes: &[usize], cache: &HashCache) -> Page {
    let files = indexes
        .iter()
        .map(|&i| {
            let file = &pending[i];
            Member {
                path: file.relative.clone(),
                size: file.size,
                modified_secs: file.raw_mtime_ms / 1000,
            }
        })
        .collect();
    let mut page = Page { files, prior: None };
    if let Some(hashes) = indexes
        .iter()
        .map(|&i| prior(cache, &pending[i]))
        .collect::<Option<Vec<_>>>()
    {
        page.prior = Some(page.digest(&hashes));
    }
    page
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Incomplete SSH directory evidence. Run Compare again",
    )
}

pub(super) fn verify(
    vfs: &dyn Vfs,
    pending: &mut [PendingFile],
    cache: &HashCache,
    listings: Vec<Listing>,
    progress: &PhaseProgress<'_>,
    metrics: &mut ScanMetrics,
) -> io::Result<u64> {
    let mut indexes: Vec<_> = pending
        .iter()
        .enumerate()
        .filter_map(|(i, file)| {
            (file.hash.is_none()
                && file.size < DELTA_MIN_SIZE
                && file.raw_mtime_ms >= 0
                && file.raw_mtime_ms % 1000 == 0)
                .then_some(i)
        })
        .collect();
    // Directory listing order is not stable across sessions.
    indexes.sort_unstable_by_key(|&i| {
        let path = pending[i].relative.as_str();
        (parent(path), path)
    });
    let mut offset = 0;
    let mut total = membership::check(vfs, pending, cache, &indexes, listings, progress, metrics)?;
    indexes.retain(|&i| pending[i].hash.is_none());
    while offset < indexes.len() {
        progress.checkpoint()?;
        let mut pages = Vec::new();
        let mut spans = Vec::new();
        let mut remaining = MAX_BATCH_BYTES;
        let mut budget = MAX_REQUEST as usize - crate::model::chunk::SSH_REQUEST_LIMIT as usize;
        let max = indexes.len().min(offset + MAX_FILES);
        while offset < max {
            let directory = parent(pending[indexes[offset]].relative.as_str());
            let mut bytes = 0;
            let mut end = offset;
            while end < max && end - offset < PAGE_FILES {
                let file = &pending[indexes[end]];
                if bytes + file.size > PAGE_BYTES || parent(file.relative.as_str()) != directory {
                    break;
                }
                end += 1;
                bytes += file.size;
            }
            if bytes > remaining {
                break;
            }
            remaining -= bytes;
            let members = &indexes[offset..end];
            let group = page(pending, members, cache);
            let size = serde_json::to_vec(&group).map_err(io::Error::other)?.len() + 1;
            if size > budget {
                if pages.is_empty() {
                    return Err(invalid());
                }
                break;
            }
            budget -= size;
            pages.push(group);
            spans.push(members);
            offset = end;
        }
        let Some(replies) = vfs.directory_proofs(vec![], pages, &mut || progress.checkpoint())?
        else {
            break;
        };
        if replies.len() != spans.len() {
            return Err(invalid());
        }
        for (members, reply) in spans.into_iter().zip(replies) {
            metrics.directory_pages += 1;
            let hashes = match reply {
                Reply::Unchanged => {
                    metrics.matched_pages += 1;
                    members
                        .iter()
                        .map(|&i| prior(cache, &pending[i]).ok_or_else(invalid))
                        .collect::<io::Result<Vec<_>>>()?
                }
                Reply::Changed(hashes) if hashes.len() == members.len() => hashes,
                Reply::Changed(_) | Reply::Listing(_) => return Err(invalid()),
            };
            for (&i, digest) in members.iter().zip(hashes) {
                pending[i].hash = Some(digest);
                total += pending[i].size;
                progress.add_bytes(pending[i].size, pending[i].relative.as_str());
            }
        }
    }
    Ok(total)
}
