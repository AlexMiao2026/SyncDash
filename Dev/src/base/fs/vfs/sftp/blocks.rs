//! The remote helper only observes, reads and hashes. All changes use the SFTP
//! namespace, private handles, lease and no-replace transaction. Never grant
//! upload authority to a digest request, even for a staging file.

pub(super) mod directories;
pub(super) mod journal;

use std::io;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::super::block_with_timeout;
use super::openssh::{self, Auxiliary};
use super::resume::SessionPin;
use super::{Connection, VfsError, VfsErrorKind, VfsResult};
use crate::model::chunk::{
    BlockRequest, FileProof, DELTA_MIN_SIZE, SSH_BLOCK_SIZE, SSH_INDEX_LIMIT, SSH_PROOF_MAGIC,
    SSH_REQUEST_LIMIT,
};
use crate::model::digest::Blake3Digest;

pub(super) fn compatible(conn: &Connection) -> VfsResult<()> {
    let request = serde_json::to_vec(&BlockRequest::Capabilities { root: root(conn) })
        .map_err(|_| invalid())?;
    let (mut process, mut rx) = start(conn, &request)?;
    let mut features = [0u8; crate::model::chunk::SSH_HELPER_FEATURES.len()];
    read_frame(conn, &mut process, &mut rx, &mut features)?;
    if features.as_slice() != crate::model::chunk::SSH_HELPER_FEATURES {
        return Err(VfsError::unsupported(
            "The SSH helper features differ. Update the SyncDash CLI on both devices before pairing",
        ));
    }
    finish(conn, process, rx)
}

fn invalid() -> VfsError {
    VfsError::new(
        VfsErrorKind::Protocol,
        "Invalid SSH block proof. Check the remote SyncDash CLI version and run Compare again",
    )
}

fn exit_error(status: std::process::ExitStatus) -> VfsError {
    match status.code() {
        None | Some(255) => VfsError::new(VfsErrorKind::Transient, "SSH block connection interrupted"),
        Some(2) => VfsError::new(VfsErrorKind::Protocol,
            "SSH could not verify the file. Check for changes and run Compare again"),
        _ => VfsError::unsupported(
            "SSH block proofs require a matching SyncDash CLI on the server PATH. Remove |blocks for standard SFTP"),
    }
}

fn read_frame(
    conn: &Connection,
    child: &mut tokio::process::Child,
    rx: &mut ProofReader,
    buf: &mut [u8],
) -> VfsResult<()> {
    block_with_timeout(
        conn.rt.handle(),
        conn.timeout,
        "SSH block proof",
        None,
        async {
            if let Err(error) = rx.read_exact(buf).await {
                if error.kind() != io::ErrorKind::UnexpectedEof {
                    return Err(error.into());
                }
                let status = child.wait().await?;
                return Err(if status.success() {
                    invalid()
                } else {
                    exit_error(status)
                });
            }
            Ok(())
        },
    )
}

type ProofReader = super::traffic::Meter<tokio::process::ChildStdout>;

fn start(conn: &Connection, request: &[u8]) -> VfsResult<(tokio::process::Child, ProofReader)> {
    open_request(conn, request, SSH_REQUEST_LIMIT)
}

fn open_request(
    conn: &Connection,
    request: &[u8],
    limit: u64,
) -> VfsResult<(tokio::process::Child, ProofReader)> {
    if request.len() as u64 > limit {
        return Err(invalid());
    }
    let Auxiliary {
        mut process,
        mut rx,
        ..
    } = block_with_timeout(
        conn.rt.handle(),
        conn.timeout,
        "open SSH block channel",
        None,
        async {
            let mut pipe = openssh::auxiliary(conn, true).await?;
            pipe.tx.write_all(request).await?;
            pipe.tx.shutdown().await?;
            Ok(pipe)
        },
    )?;
    let mut frame = [0; 40];
    read_frame(conn, &mut process, &mut rx, &mut frame)?;
    if &frame[..8] != SSH_PROOF_MAGIC || &frame[8..] != blake3::hash(request).as_bytes() {
        return Err(invalid());
    }
    Ok((process, rx))
}

fn finish(
    conn: &Connection,
    mut process: tokio::process::Child,
    mut rx: ProofReader,
) -> VfsResult<()> {
    block_with_timeout(
        conn.rt.handle(),
        conn.timeout,
        "finish SSH block proof",
        None,
        async {
            if rx.read(&mut [0u8; 1]).await? != 0 {
                return Err(invalid());
            }
            let status = process.wait().await?;
            if !status.success() {
                return Err(exit_error(status));
            }
            Ok(())
        },
    )
}

fn root(conn: &Connection) -> String {
    let spec = &conn.connector.spec;
    if super::super::spec::looks_like_drive_path(&spec.root) {
        spec.root.clone()
    } else {
        conn.root_abs.clone()
    }
}

/// Check even an empty destination before a job can write a lease or stage.
/// A missing executable is a configuration error, not a per-file read error.
pub(super) fn probe(conn: &Connection) -> VfsResult<()> {
    let request =
        serde_json::to_vec(&BlockRequest::Probe { root: root(conn) }).map_err(|_| invalid())?;
    start(conn, &request)
        .and_then(|(process, rx)| finish(conn, process, rx))
        .map_err(|error| match error.kind {
            VfsErrorKind::Protocol | VfsErrorKind::Unsupported => VfsError::new(
                error.kind,
                "SSH block support unavailable. Check the remote folder and matching SyncDash CLI on the server PATH or remove |blocks for standard SFTP",
            ),
            _ => error,
        })
}

fn fetch(
    conn: &Connection,
    request: &[u8],
    size: u64,
    index: bool,
    mut progress: impl FnMut(u64) -> io::Result<()>,
) -> VfsResult<FileProof> {
    let (mut process, mut rx) = start(conn, request)?;
    let mut blocks = Vec::new();
    let mut pos = 0;
    while pos < size {
        if index {
            let mut hash = [0; 32];
            read_frame(conn, &mut process, &mut rx, &mut hash)?;
            blocks.push(blake3::Hash::from_bytes(hash));
        } else {
            let mut tick = [0];
            read_frame(conn, &mut process, &mut rx, &mut tick)?;
            if tick != *b"." {
                return Err(invalid());
            }
        }
        pos += (size - pos).min(SSH_BLOCK_SIZE);
        progress(pos)?;
    }
    let mut full = [0; 32];
    let mut sample = [0; 64];
    read_frame(conn, &mut process, &mut rx, &mut full)?;
    read_frame(conn, &mut process, &mut rx, &mut sample)?;
    finish(conn, process, rx)?;
    Ok(FileProof {
        full: Blake3Digest::from_hash(blake3::Hash::from_bytes(full)),
        sample: Blake3Digest::parse(std::str::from_utf8(&sample).map_err(|_| invalid())?)
            .map_err(|_| invalid())?,
        blocks,
    })
}

pub(super) fn proof(
    conn: &Connection,
    rel: &str,
    size: u64,
    index: bool,
    progress: &mut dyn FnMut(u64) -> io::Result<()>,
    pin: Option<&SessionPin>,
) -> VfsResult<Option<FileProof>> {
    let spec = &conn.connector.spec;
    if !spec.has_flag("blocks") || size < DELTA_MIN_SIZE || (index && size > SSH_INDEX_LIMIT) {
        return Ok(None);
    }
    let request = serde_json::to_vec(&BlockRequest::File {
        root: root(conn),
        rel: rel.try_into().map_err(|_| invalid())?,
        size,
        index,
    })
    .map_err(|_| invalid())?;
    let mut credited = 0;
    conn.read(|session| {
        let proof = fetch(conn, &request, size, index, |pos| {
            // A fresh process after a disconnect must start hashing from zero.
            // Its repeated work must not inflate logical progress or the ETA.
            let advance = pos.saturating_sub(credited);
            credited = credited.max(pos);
            progress(advance)
        })?;
        if let Some(pin) = pin {
            if !Arc::ptr_eq(session, &conn.session()?) {
                return Err(VfsError::new(
                    VfsErrorKind::Transient,
                    "SSH session changed during verification",
                ));
            }
            pin.set(session.clone()).map_err(|_| invalid())?;
        }
        Ok(Some(proof))
    })
}
