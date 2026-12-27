//! Small-file pages travel on a single bounded, request-bound SSH channel.
//! Accept pages only after the helper closes successfully with no trailing bytes.
use super::{finish, invalid, open_request, read_frame, root, Connection};
use crate::fs::vfs::error::VfsResult;
use crate::model::chunk::directory::{Listing, Page, Reply, MAX_REQUEST};
use crate::model::chunk::BlockRequest;
use crate::model::digest::Blake3Digest;
use std::io;

pub(in crate::fs::vfs::sftp) fn fetch(
    conn: &Connection,
    listings: Vec<Listing>,
    pages: Vec<Page>,
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> VfsResult<Option<Vec<Reply>>> {
    if !conn.connector.spec.has_flag("blocks") || (pages.is_empty() && listings.is_empty()) {
        return Ok(None);
    }
    let request = BlockRequest::Scan {
        root: root(conn),
        listings,
        pages,
    };
    let wire = serde_json::to_vec(&request).map_err(|_| invalid())?;
    let BlockRequest::Scan {
        listings, pages, ..
    } = request
    else {
        unreachable!()
    };
    conn.read(|_| {
        checkpoint()?;
        let (mut child, mut rx) = open_request(conn, &wire, MAX_REQUEST)?;
        let mut result = Vec::with_capacity(listings.len() + pages.len());
        let mut next_digest = |child: &mut _, rx: &mut _| {
            checkpoint()?;
            let mut id = [0u8; 64];
            read_frame(conn,child,rx,&mut id).map_err(|error| {
                // The helper already authenticated this request header. A
                // rejected listing is distinct from a missing executable.
                use crate::fs::vfs::error::{VfsError,VfsErrorKind};
                if matches!(error.kind,VfsErrorKind::Unsupported|VfsErrorKind::Protocol) {
                    VfsError::new(VfsErrorKind::Protocol,"SSH directory verification failed. Check for files that changed during the scan or long Windows paths missing from SFTP. Run Compare again.")
                } else {error}
            })?;
            Blake3Digest::parse(std::str::from_utf8(&id).map_err(|_| invalid())?)
                .map_err(|_| invalid())
        };
        for listing in &listings {
            let id = next_digest(&mut child, &mut rx)?;
            if listing.stamps.is_empty() && id != listing.names {
                return Err(invalid());
            }
            result.push(Reply::Listing(id));
        }
        for page in &pages {
            let id = next_digest(&mut child, &mut rx)?;
            if page.prior.as_ref() == Some(&id) {
                result.push(Reply::Unchanged);
            } else {
                let mut bytes = vec![0u8; page.files.len() * 32];
                read_frame(conn, &mut child, &mut rx, &mut bytes)?;
                let hashes: Vec<_> = bytes
                    .chunks_exact(32)
                    .map(|b| {
                        Blake3Digest::from_hash(blake3::Hash::from_bytes(b.try_into().unwrap()))
                    })
                    .collect();
                if page.digest(&hashes) != id {
                    return Err(invalid());
                }
                result.push(Reply::Changed(hashes));
            }
        }
        finish(conn, child, rx)?;
        Ok(Some(result))
    })
}
