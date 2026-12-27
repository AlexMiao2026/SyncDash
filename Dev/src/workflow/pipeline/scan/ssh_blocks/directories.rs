//! Hash each filtered page on its owning host. A page hit still requires
//! complete file reads, even if every timestamp is identical.
use super::{invalid, LocalRoot};
use crate::foundation::path::parent;
use crate::model::chunk::directory::{
    Listing, Member, Page, MAX_BATCH_BYTES, MAX_FILES, PAGE_BYTES, PAGE_FILES,
};
use crate::model::chunk::DELTA_MIN_SIZE;
use crate::model::digest::Blake3Digest;
use rayon::prelude::*;
use std::io::{self, Read, Write};

pub(super) fn validate(pages: &[Page]) -> io::Result<()> {
    let mut seen = std::collections::HashSet::new();
    if pages.is_empty() || pages.len() > MAX_FILES {
        return Err(invalid());
    }
    let mut remaining = MAX_BATCH_BYTES;
    for page in pages {
        if page.files.is_empty() || page.files.len() > PAGE_FILES {
            return Err(invalid());
        }
        let directory = parent(page.files[0].path.as_str());
        let mut bytes = 0;
        for member in &page.files {
            if member.size >= DELTA_MIN_SIZE
                || parent(member.path.as_str()) != directory
                || member.modified_secs < 0
                || member.modified_secs > u32::MAX as i64
                || !seen.insert(member.path.as_str())
                || seen.len() > MAX_FILES
            {
                return Err(invalid());
            }
            bytes += member.size;
        }
        if bytes > PAGE_BYTES || bytes > remaining {
            return Err(invalid());
        }
        remaining -= bytes;
    }
    Ok(())
}

pub(super) fn validate_listings(listings: &[Listing]) -> io::Result<()> {
    let mut seen = std::collections::HashSet::new();
    let mut files = 0;
    let mut remaining = MAX_BATCH_BYTES;
    if listings.is_empty() || listings.len() > MAX_FILES {
        return Err(invalid());
    }
    for entry in listings {
        if !seen.insert(entry.path.as_str())
            || (!entry.stamps.is_empty() && entry.count != entry.stamps.len() as u64)
            || entry.stamps.len() > PAGE_FILES
        {
            return Err(invalid());
        }
        files += entry.stamps.len();
        if files > MAX_FILES {
            return Err(invalid());
        }
        let mut bytes = 0;
        for &(size, secs) in &entry.stamps {
            if size >= DELTA_MIN_SIZE || !(0..=u32::MAX as i64).contains(&secs) {
                return Err(invalid());
            }
            bytes += size;
        }
        if bytes > PAGE_BYTES || bytes > remaining {
            return Err(invalid());
        }
        remaining -= bytes;
    }
    Ok(())
}

fn read_member(root: &LocalRoot, member: &Member, buf: &mut [u8]) -> io::Result<Blake3Digest> {
    let rel = &member.path;
    let entry = root.metadata_path(rel)?;
    if !entry.is_file() || entry.len() != member.size {
        return Err(invalid());
    }
    let mut f = root.open_read(rel)?;
    let before = f.metadata()?;
    let modified = before.modified()?;
    if before.len() != member.size
        || modified
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| invalid())?
            .as_secs()
            != member.modified_secs as u64
    {
        return Err(invalid());
    }
    let mut hasher = blake3::Hasher::new();
    let mut remaining = member.size as usize;
    while remaining > 0 {
        let n = remaining.min(buf.len());
        f.read_exact(&mut buf[..n])?;
        hasher.update(&buf[..n]);
        remaining -= n;
    }
    let after = f.metadata()?;
    if f.read(&mut buf[..1])? != 0
        || after.len() != member.size
        || after.modified()? != modified
        || !root.same_open_file(rel, &f)?
    {
        return Err(invalid());
    }
    Ok(Blake3Digest::from_hash(hasher.finalize()))
}

fn read_page(
    pool: &rayon::ThreadPool,
    root: &LocalRoot,
    page: &Page,
) -> io::Result<Vec<Blake3Digest>> {
    pool.install(|| {
        page.files
            .par_iter()
            .map_init(
                || Vec::new(),
                |buf, member| {
                    let size = (member.size as usize).clamp(1, 64 * 1024);
                    if buf.len() < size {
                        buf.resize(size, 0);
                    }
                    read_member(root, member, buf)
                },
            )
            .collect::<io::Result<_>>()
    })
}

fn check_listing(
    pool: &rayon::ThreadPool,
    root: &LocalRoot,
    listing: &Listing,
) -> io::Result<Blake3Digest> {
    let names = root
        .open_directory(&listing.path)?
        .proof_names(listing.count)?;
    let sorted: Vec<_> = names.iter().map(String::as_str).collect();
    if names.len() as u64 != listing.count || Listing::fingerprint(&sorted) != listing.names {
        return Err(invalid());
    }
    if listing.stamps.is_empty() {
        return Ok(listing.names.clone());
    }
    // No excluded child may be opened. The complete sorted membership must
    // match before pairing native names with the client's observed attributes.
    let dir = listing.path.as_str();
    let mut files = Vec::with_capacity(names.len());
    for (name, &(size, modified_secs)) in names.into_iter().zip(&listing.stamps) {
        let rel = if dir.is_empty() {
            name
        } else {
            format!("{dir}/{name}")
        };
        files.push(Member {
            path: rel.as_str().try_into().map_err(|_| invalid())?,
            size,
            modified_secs,
        });
    }
    let page = Page { files, prior: None };
    Ok(page.digest(&read_page(pool, root, &page)?))
}

pub(super) fn serve(
    root: &LocalRoot,
    listings: &[Listing],
    pages: &[Page],
    mut output: impl Write,
) -> io::Result<()> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .map_err(io::Error::other)?;
    for listing in listings {
        let digest = check_listing(&pool, root, listing)?;
        output.write_all(digest.as_str().as_bytes())?;
        output.flush()?;
    }
    for page in pages {
        let hashes = read_page(&pool, root, page)?;
        let digest = page.digest(&hashes);
        output.write_all(digest.as_str().as_bytes())?;
        if page.prior.as_ref() != Some(&digest) {
            for hash in hashes {
                output.write_all(
                    blake3::Hash::from_hex(hash.as_str())
                        .map_err(|_| invalid())?
                        .as_bytes(),
                )?;
            }
        }
        output.flush()?;
    }
    Ok(())
}
