//! One read-only helper channel per armed SSH root. Its sequence starts at
//! zero only after the native watcher is live. Lost frames, a stalled pipe
//! or a new SSH process can never continue the old incremental session.

use super::{invalid, root, start, Connection, ProofReader};
use crate::fs::vfs::error::VfsError;
use crate::fs::watch::journal::{Frame, Subscription, HEARTBEAT, MAX_BYTES, MAX_PATHS};
use crate::model::chunk::BlockRequest;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;

async fn receive(rx: &mut ProofReader, sequence: u64) -> io::Result<Frame> {
    let size = rx.read_u32().await? as usize;
    let malformed = || io::Error::from(invalid());
    if !(1..=MAX_BYTES).contains(&size) {
        return Err(malformed());
    }
    let mut bytes = vec![0; size];
    rx.read_exact(&mut bytes).await?;
    let frame: Frame = serde_json::from_slice(&bytes)?;
    if frame.sequence != sequence
        || frame.paths.len() > MAX_PATHS
        || frame.cursor.epoch.trim().is_empty()
        || frame.cursor.epoch.len() > 256
        || frame
            .cursor
            .journal_uuid
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 256)
        || (sequence == 0 && (frame.reset || !frame.paths.is_empty()))
    {
        return Err(malformed());
    }
    Ok(frame)
}

pub(in crate::fs::vfs::sftp) fn subscribe(conn: Arc<Connection>) -> io::Result<Subscription> {
    let request = serde_json::to_vec(&BlockRequest::Watch { root: root(&conn) })?;
    Subscription::start(move |output| {
        let (mut child, mut rx) = start(&conn, &request).map_err(io::Error::from)?;
        let timeout = conn.timeout.clamp(HEARTBEAT * 3, Duration::from_secs(60));
        conn.rt.block_on(async {
            let mut sequence = 0;
            let result = async {
                loop {
                    let read = tokio::time::timeout(timeout, receive(&mut rx, sequence));
                    tokio::pin!(read);
                    // Keep a partially read frame pinned across cancellation checks.
                    let frame = loop {
                        tokio::select! {
                            result = &mut read => break result.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "SSH change journal timed out"))??,
                            _ = tokio::time::sleep(Duration::from_millis(200)) => {
                                if output.stopped() { return Ok::<_, io::Error>(()); }
                            }
                        }
                    };
                    if sequence == 0 { output.arm(frame.cursor)?; }
                    else { output.publish(frame.cursor, frame.reset, frame.paths); }
                    sequence = sequence.checked_add(1).ok_or_else(|| io::Error::from(VfsError::unsupported("SSH journal exhausted")))?;
                }
            }.await;
            let _ = child.kill().await;
            result
        })
    })
}
