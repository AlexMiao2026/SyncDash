//! Windows SFTP can omit a long name from an otherwise successful listing.
//! Require a matching native listing before interpreting missing names. For a
//! complete indexed leaf, one fresh proof can also validate every stored digest.
use super::*;

struct Candidate<'a> {
    rows: &'a [usize],
    digest: Blake3Digest,
    bytes: u64,
}

fn candidate<'a>(
    pending: &[PendingFile],
    cache: &HashCache,
    indexes: &'a [usize],
    listing: &mut Listing,
) -> Option<Candidate<'a>> {
    let dir = listing.path.as_str();
    let parent_of = |i: &usize| parent(pending[*i].relative.as_str()).unwrap_or("");
    let start = indexes.partition_point(|i| parent_of(i) < dir);
    let rest = &indexes[start..];
    let rows = &rest[..rest.partition_point(|i| parent_of(i) == dir)];
    if rows.is_empty() || rows.len() > PAGE_FILES || rows.len() as u64 != listing.count {
        return None;
    }
    let bytes = rows.iter().map(|&i| pending[i].size).sum();
    if bytes > PAGE_BYTES {
        return None;
    }
    let group = page(pending, rows, cache);
    let digest = group.prior?;
    listing.stamps = group
        .files
        .iter()
        .map(|m| (m.size, m.modified_secs))
        .collect();
    Some(Candidate {
        rows,
        digest,
        bytes,
    })
}

pub(super) fn check(
    vfs: &dyn Vfs,
    pending: &mut [PendingFile],
    cache: &HashCache,
    indexes: &[usize],
    listings: Vec<Listing>,
    progress: &PhaseProgress<'_>,
    metrics: &mut ScanMetrics,
) -> io::Result<u64> {
    let mut iter = listings.into_iter().peekable();
    let mut verified = 0;
    while iter.peek().is_some() {
        progress.checkpoint()?;
        let mut bytes = MAX_BATCH_BYTES;
        let mut files = MAX_FILES;
        let mut budget = MAX_REQUEST as usize - crate::model::chunk::SSH_REQUEST_LIMIT as usize;
        let mut batch = Vec::new();
        let mut expected = Vec::new();
        while let Some(listing) = iter.peek_mut() {
            let reuse = candidate(pending, cache, indexes, listing);
            let amount = reuse.as_ref().map_or(0, |group| group.bytes);
            let n = listing.stamps.len();
            let size = serde_json::to_vec(listing).map_err(io::Error::other)?.len() + 1;
            if amount > bytes || n > files || batch.len() >= MAX_FILES || size > budget {
                if batch.is_empty() {
                    return Err(invalid());
                }
                break;
            }
            bytes -= amount;
            files -= n;
            budget -= size;
            expected.push(reuse);
            batch.push(iter.next().ok_or_else(invalid)?);
        }
        let Some(replies) =
            vfs.directory_proofs(batch, Vec::new(), &mut || progress.checkpoint())?
        else {
            // A backend without the SSH helper continues through normal VFS scanning.
            return Ok(verified);
        };
        if replies.len() != expected.len() {
            return Err(invalid());
        }
        for (reply, group) in replies.into_iter().zip(expected) {
            let Reply::Listing(found) = reply else {
                return Err(invalid());
            };
            metrics.checked_directories += 1;
            let Some(group) = group else {
                continue;
            };
            verified += group.bytes;
            if group.digest != found {
                // A same-size edit can leave all metadata intact. Ask for the
                // individual hashes of this page on the normal miss path.
                continue;
            }
            metrics.reused_directories += 1;
            metrics.directory_pages += 1;
            metrics.matched_pages += 1;
            for &i in group.rows {
                pending[i].hash = Some(prior(cache, &pending[i]).ok_or_else(invalid)?);
                progress.add_bytes(pending[i].size, pending[i].relative.as_str());
            }
        }
    }
    Ok(verified)
}
