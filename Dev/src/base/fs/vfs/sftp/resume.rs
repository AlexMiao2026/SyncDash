//! Reopen a copy using a bounded in-flight window or a verified persistent
//! stage. Neither can publish without Apply's complete integrity checks.

mod download;

use std::collections::VecDeque;
use std::io::{self, SeekFrom};
use std::sync::{Arc, OnceLock};

use russh_sftp::client::{fs::File, SftpSession};
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use super::super::{block_with_timeout, OVERLAP};
use super::connection::Connection;
use super::{map_sftp_err, meta_of, ReadStream, VfsEntryKind, VfsError, VfsErrorKind, VfsResult};

fn refused(reason: &str) -> VfsError {
    VfsError::new(
        VfsErrorKind::Protocol,
        format!("cannot resume SFTP transfer: {reason}"),
    )
}

// russh-sftp erases the protocol error type in AsyncRead and AsyncWrite.
// Accept only known transport failures. A server's generic Failure is not a retry.
pub(super) fn transport_issue(message: &str) -> Option<crate::model::event::SshIssue> {
    use crate::model::event::SshIssue;
    match message {
        "Timeout" => Some(SshIssue::Timeout),
        "session closed"
        | "sender dropped"
        | "SendError: channel closed"
        | "RecvError: channel closed" => Some(SshIssue::ChannelClosed),
        _ => None,
    }
}

pub(super) fn stream_error(error: io::Error) -> VfsError {
    if error.kind() == io::ErrorKind::Other {
        let message = error.to_string();
        if let Some(issue) = transport_issue(&message) {
            return VfsError::new(VfsErrorKind::Transient, message).with_issue(issue);
        }
    }
    error.into()
}

fn fingerprint(attrs: &FileAttributes) -> VfsResult<(u64, i64)> {
    let meta = meta_of(attrs)?;
    if meta.kind != VfsEntryKind::File {
        return Err(refused("expected a regular file"));
    }
    Ok((meta.size, meta.mtime_ms))
}

pub(super) type SessionPin = Arc<OnceLock<Arc<SftpSession>>>;

pub(super) enum ReadPurpose {
    Transfer { parallel: bool },
    Evidence,
    Verify(SessionPin),
}

pub(super) struct SftpRead {
    purpose: ReadPurpose,
    connection: Arc<Connection>,
    session: Arc<SftpSession>,
    path: String,
    file: File,
    ranges: Option<Box<download::Window>>,
    offset: u64,
    original: Option<(u64, i64)>,
    prefix: Option<Box<blake3::Hasher>>,
    resumed_at: Option<u64>,
}

impl Drop for SftpRead {
    fn drop(&mut self) {
        // russh-sftp 2.3 sends CLOSE on File::drop, but only an acknowledged
        // close returns its negotiated handle slot. Include short reads, such
        // as lock checks, and close all parallel handles in the same round trip.
        let conn = &self.connection;
        let _ = block_with_timeout(
            conn.rt.handle(),
            conn.timeout,
            "close SFTP reader",
            None,
            async {
                let ranges = async {
                    if let Some(window) = &mut self.ranges {
                        window.close().await;
                    }
                };
                let (primary, ()) = tokio::join!(self.file.shutdown(), ranges);
                primary.map_err(stream_error)
            },
        );
    }
}

impl SftpRead {
    pub fn open(
        connection: &Arc<Connection>,
        path: String,
        purpose: ReadPurpose,
    ) -> VfsResult<Box<dyn ReadStream>> {
        let transfer = matches!(purpose, ReadPurpose::Transfer { .. });
        let (session, file, original) = connection.read(|session| {
            let (file, original) = block_with_timeout(
                connection.rt.handle(),
                connection.timeout,
                "open SFTP reader",
                None,
                async {
                    if matches!(purpose, ReadPurpose::Verify(_)) {
                        check_parents(session, &connection.root_abs, &path).await?;
                        let attrs = session
                            .symlink_metadata(&path)
                            .await
                            .map_err(|e| map_sftp_err("verify stage", e))?;
                        fingerprint(&attrs)?;
                    }
                    let file = session
                        .open(&path)
                        .await
                        .map_err(|e| map_sftp_err("open", e))?;
                    let original = if transfer {
                        Some(fingerprint(
                            &file
                                .metadata()
                                .await
                                .map_err(|e| map_sftp_err("fstat", e))?,
                        )?)
                    } else {
                        None
                    };
                    Ok((file, original))
                },
            )?;
            Ok((session.clone(), file, original))
        })?;
        Ok(Box::new(Self {
            purpose,
            connection: connection.clone(),
            session,
            path,
            file,
            ranges: None,
            offset: 0,
            original,
            prefix: (!transfer).then(Box::default),
            resumed_at: None,
        }))
    }

    fn reopen(&mut self, error: VfsError, reopens: usize) -> VfsResult<()> {
        let conn = &self.connection;
        conn.recover(&self.session, error, reopens)?;
        let (session, file) = conn.read(|session| {
            let mut file = block_with_timeout(
                conn.rt.handle(),
                conn.timeout,
                "reopen SFTP reader",
                None,
                async {
                    check_parents(session, &conn.root_abs, &self.path).await?;
                    let attrs = session
                        .symlink_metadata(&self.path)
                        .await
                        .map_err(|e| map_sftp_err("resume stat", e))?;
                    let current = fingerprint(&attrs)?;
                    if current.0 < self.offset
                        || self.original.is_some_and(|before| before != current)
                    {
                        return Err(refused("source size or modification time changed"));
                    }
                    let mut file = session
                        .open(&self.path)
                        .await
                        .map_err(|e| map_sftp_err("reopen", e))?;
                    if fingerprint(
                        &file
                            .metadata()
                            .await
                            .map_err(|e| map_sftp_err("resume fstat", e))?,
                    )? != current
                    {
                        return Err(refused("source changed while reopening"));
                    }
                    if self.original.is_some() {
                        file.seek(SeekFrom::Start(self.offset))
                            .await
                            .map_err(stream_error)?;
                    }
                    Ok(file)
                },
            )?;
            // Scans, lease records and verification reads lack an independent
            // source digest. Never splice their prefix with a different version.
            if let Some(prefix) = &self.prefix {
                let mut checked = blake3::Hasher::new();
                let mut left = self.offset;
                let mut buf = vec![0; left.min(256 * 1024) as usize];
                while left != 0 {
                    let n = left.min(buf.len() as u64) as usize;
                    block_with_timeout(
                        conn.rt.handle(),
                        conn.timeout,
                        "check read prefix",
                        None,
                        async { file.read_exact(&mut buf[..n]).await.map_err(stream_error) },
                    )?;
                    checked.update(&buf[..n]);
                    left -= n as u64;
                }
                if checked.finalize() != prefix.finalize() {
                    return Err(refused("read prefix changed"));
                }
            }
            Ok((session.clone(), file))
        })?;
        self.file = file;
        self.ranges = None;
        self.session = session;
        self.resumed_at = Some(self.offset);
        if self.original.is_some() {
            crate::log_info!("sftp", "Resumed SSH download at byte {}", self.offset);
        }
        Ok(())
    }
}

impl io::Read for SftpRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut reopens = 0;
        loop {
            let conn = &self.connection;
            let result =
                block_with_timeout(conn.rt.handle(), conn.timeout, "SFTP read", None, async {
                    if let (ReadPurpose::Transfer { parallel }, Some(original)) =
                        (&mut self.purpose, self.original)
                    {
                        if *parallel && download::eligible(original.0, self.offset, buf.len()) {
                            if self.ranges.is_none() {
                                self.ranges = download::Window::open(
                                    &self.session,
                                    &conn.root_abs,
                                    &self.path,
                                    original,
                                )
                                .await?;
                                *parallel = self.ranges.is_some();
                            }
                            if let Some(window) = &mut self.ranges {
                                return window.read(&mut self.file, self.offset, buf).await;
                            }
                        }
                    }
                    self.file.read(buf).await.map_err(stream_error)
                });
            match result {
                Ok(n) => {
                    if n == 0 {
                        if let ReadPurpose::Verify(pin) = &self.purpose {
                            let _ = pin.set(self.session.clone());
                        }
                    }
                    self.offset += n as u64;
                    if let Some(prefix) = &mut self.prefix {
                        prefix.update(&buf[..n]);
                    }
                    return Ok(n);
                }
                Err(error) => self.reopen(error, reopens)?,
            }
            reopens += 1;
        }
    }
}

impl ReadStream for SftpRead {
    fn block_size(&self) -> usize {
        480 * 1024
    }

    fn resume_at(&mut self, offset: u64) -> VfsResult<()> {
        if self.offset != 0 || !self.original.is_some_and(|(size, _)| offset <= size) {
            return Err(refused("invalid source offset"));
        }
        let conn = &self.connection;
        block_with_timeout(
            conn.rt.handle(),
            conn.timeout,
            "seek transfer source",
            None,
            async {
                self.file
                    .seek(SeekFrom::Start(offset))
                    .await
                    .map_err(stream_error)
            },
        )?;
        self.offset = offset;
        self.resumed_at = Some(offset);
        Ok(())
    }

    fn skip_verified(&mut self, from: u64, len: u64) -> VfsResult<()> {
        let next = from
            .checked_add(len)
            .ok_or_else(|| refused("block offset overflow"))?;
        if self.offset != from || len == 0 || !self.original.is_some_and(|(size, _)| next <= size) {
            return Err(refused("invalid block range"));
        }
        let conn = &self.connection;
        block_with_timeout(
            conn.rt.handle(),
            conn.timeout,
            "seek past matched block",
            None,
            async {
                self.file
                    .seek(SeekFrom::Start(next))
                    .await
                    .map_err(stream_error)
            },
        )?;
        self.offset = next;
        Ok(())
    }

    fn resume_offset(&self) -> Option<u64> {
        self.resumed_at
    }

    fn resumed(&self) -> bool {
        self.resumed_at.is_some()
            || self
                .connection
                .session()
                .is_ok_and(|s| !Arc::ptr_eq(&s, &self.session))
    }
}

// A nested directory can be replaced with a link while we are offline.
pub(super) async fn check_parents(session: &SftpSession, root: &str, path: &str) -> VfsResult<()> {
    let root = root.trim_end_matches('/');
    let suffix = path
        .strip_prefix(root)
        .filter(|s| s.starts_with('/'))
        .ok_or_else(|| refused("path is outside the original root"))?;
    for (end, _) in suffix.match_indices('/') {
        let dir = &path[..root.len() + end];
        let attrs = session
            .symlink_metadata(if dir.is_empty() { "/" } else { dir })
            .await
            .map_err(|e| map_sftp_err("resume parent lookup", e))?;
        if !attrs.is_dir() {
            return Err(refused("a parent directory was replaced"));
        }
    }
    Ok(())
}

async fn open_existing_stage(
    session: &SftpSession,
    root: &str,
    path: &str,
    flags: OpenFlags,
    expected: Option<(u64, i64)>,
    offset: u64,
) -> VfsResult<(File, (u64, i64))> {
    check_parents(session, root, path).await?;
    let attrs = session
        .symlink_metadata(path)
        .await
        .map_err(|e| map_sftp_err("resume stat", e))?;
    let identity = fingerprint(&attrs)?;
    if expected.is_some_and(|before| before != identity) {
        return Err(refused("stage changed after checking its contents"));
    }
    // No create or truncation flags. A missing stage must stay missing.
    let mut file = session
        .open_with_flags(path, flags)
        .await
        .map_err(|e| map_sftp_err("reopen stage", e))?;
    let opened = file
        .metadata()
        .await
        .map_err(|e| map_sftp_err("resume fstat", e))?;
    if fingerprint(&opened)? != identity {
        return Err(refused("stage changed while reopening"));
    }
    file.seek(SeekFrom::Start(offset))
        .await
        .map_err(stream_error)?;
    Ok((file, identity))
}

// AsyncWrite can return before the server acknowledges a packet. Limit each
// request ourselves, even when a server offers larger writes. Retain everything
// that could still be outstanding plus an overlap with acknowledged data.
// This avoids forcing an expensive remote fsync at every checkpoint.
const PACKET: usize = 256 * 1024;
const OUTSTANDING: usize = super::handshake::IN_FLIGHT_WRITES * PACKET;

#[derive(Default)]
pub(super) struct Upload {
    pub enabled: bool,
    pub resumed_at: Option<u64>,
    start: u64,
    confirmed: u64,
    pending: VecDeque<u8>,
}

impl Upload {
    fn received(&self, length: u64) -> VfsResult<usize> {
        length
            .checked_sub(self.start)
            .filter(|count| length >= self.confirmed && *count <= self.pending.len() as u64)
            .map(|count| count as usize)
            .ok_or_else(|| refused("staging length outside the outstanding write window"))
    }

    fn advance(&mut self, outstanding: usize) {
        let end = self.start + self.pending.len() as u64;
        self.confirmed = self.confirmed.max(end.saturating_sub(outstanding as u64));
        let next = self.confirmed.saturating_sub(OVERLAP as u64);
        self.pending.drain(..(next - self.start) as usize);
        self.start = next;
    }

    pub fn confirm(&mut self) {
        self.advance(0);
    }

    pub fn write(&mut self, conn: &Connection, file: &mut File, buf: &[u8]) -> VfsResult<()> {
        if self.enabled {
            self.pending.extend(buf);
        }
        block_with_timeout(conn.rt.handle(), conn.timeout, "SFTP write", None, async {
            for packet in buf.chunks(PACKET) {
                file.write_all(packet).await.map_err(stream_error)?;
            }
            Ok(())
        })?;
        if self.enabled {
            self.advance(OUTSTANDING);
        }
        Ok(())
    }

    pub fn flush_before_copy(&mut self, conn: &Connection, file: &mut File) -> VfsResult<u64> {
        if self.confirmed != self.start + self.pending.len() as u64 {
            block_with_timeout(
                conn.rt.handle(),
                conn.timeout,
                "flush before copy-data",
                None,
                async { file.flush().await.map_err(stream_error) },
            )?;
            self.confirm();
        }
        Ok(self.confirmed)
    }

    pub fn copied(&mut self, buf: &[u8]) {
        self.pending
            .extend(&buf[buf.len().saturating_sub(OVERLAP)..]);
        self.start += buf.len().saturating_sub(OVERLAP) as u64;
        self.confirm();
    }

    pub fn interrupted_copy(&mut self, buf: &[u8]) {
        self.pending.extend(buf);
    }

    pub fn reopen(
        &mut self,
        conn: &Connection,
        failed: &Arc<SftpSession>,
        path: &str,
        error: VfsError,
        reopens: usize,
    ) -> VfsResult<(Arc<SftpSession>, File, u64)> {
        if !self.enabled {
            return Err(error);
        }
        conn.recover(failed, error, reopens)?;
        self.reconcile(conn, path)
    }

    pub fn restart(
        conn: &Connection,
        path: &str,
        offset: u64,
        overlap: &[u8],
    ) -> VfsResult<(Self, Arc<SftpSession>, File)> {
        if overlap.len() as u64 != offset.min(OVERLAP as u64) {
            return Err(refused("invalid restart overlap"));
        }
        let mut upload = Self {
            enabled: true,
            resumed_at: Some(offset),
            start: offset - overlap.len() as u64,
            confirmed: offset,
            pending: overlap.iter().copied().collect(),
        };
        let (session, file, _) = upload.reconcile(conn, path)?;
        Ok((upload, session, file))
    }

    fn reconcile(
        &mut self,
        conn: &Connection,
        path: &str,
    ) -> VfsResult<(Arc<SftpSession>, File, u64)> {
        let (session, file, offset) = conn.read(|session| {
            // Windows OpenSSH accepts two write-only handles for copy-data,
            // but a read/write handle denies the other writer. Close the
            // verifier first, then revalidate the exact stage before appending.
            let separate = conn.connector.spec.has_flag("blocks")
                && conn.extensions.copy_data.yes()
                && super::super::spec::looks_like_drive_path(conn.root_abs.trim_start_matches('/'));
            let flags = if separate {
                OpenFlags::READ
            } else {
                OpenFlags::READ | OpenFlags::WRITE
            };
            let (mut file, identity) = block_with_timeout(
                conn.rt.handle(),
                conn.timeout,
                "reopen staged upload",
                None,
                open_existing_stage(session, &conn.root_abs, path, flags, None, self.start),
            )?;
            let length = identity.0;
            let received = self.received(length)?;
            // Apply the timeout to each request. A slow but progressing connection
            // must not time out merely because the recovery window spans many packets.
            let pending = self.pending.make_contiguous();
            let mut tail = vec![0; received.min(PACKET)];
            for expected in pending[..received].chunks(PACKET) {
                let bytes = &mut tail[..expected.len()];
                block_with_timeout(
                    conn.rt.handle(),
                    conn.timeout,
                    "check staged bytes",
                    None,
                    async { file.read_exact(bytes).await.map_err(stream_error) },
                )?;
                if bytes != expected {
                    return Err(refused("staging bytes differ from the interrupted copy"));
                }
            }
            if separate {
                file = block_with_timeout(
                    conn.rt.handle(),
                    conn.timeout,
                    "reopen SSH copy-data writer",
                    None,
                    async {
                        file.shutdown().await.map_err(stream_error)?;
                        let (writer, _) = open_existing_stage(
                            session,
                            &conn.root_abs,
                            path,
                            OpenFlags::WRITE,
                            Some(identity),
                            length,
                        )
                        .await?;
                        Ok(writer)
                    },
                )?;
            }
            for missing in pending[received..].chunks(PACKET) {
                block_with_timeout(
                    conn.rt.handle(),
                    conn.timeout,
                    "continue upload",
                    None,
                    async { file.write_all(missing).await.map_err(stream_error) },
                )?;
            }
            block_with_timeout(
                conn.rt.handle(),
                conn.timeout,
                "confirm resumed upload",
                None,
                async { file.flush().await.map_err(stream_error) },
            )?;
            Ok((session.clone(), file, length))
        })?;
        crate::log_info!(
            "sftp",
            "Resumed SSH upload at byte {} ({} queued bytes replayed)",
            offset,
            self.pending.len() - self.received(offset)?
        );
        self.confirm();
        self.resumed_at = Some(offset);
        Ok((session, file, offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_writes_track_a_bounded_window_and_an_acknowledged_overlap() {
        // Cross the 32-bit offset boundary without allocating a multi-gigabyte file.
        let base = (1u64 << 32) - PACKET as u64;
        let mut upload = Upload {
            start: base - OVERLAP as u64,
            confirmed: base,
            pending: VecDeque::from(vec![0; OVERLAP]),
            ..Default::default()
        };
        for _ in 0..24 {
            upload.pending.extend(std::iter::repeat_n(7, PACKET));
            upload.advance(OUTSTANDING);
        }
        let end = base + (24 * PACKET) as u64;
        assert_eq!(upload.pending.len(), OUTSTANDING + OVERLAP);
        let floor = end - OUTSTANDING as u64;
        assert!(upload.received(floor - 1).is_err());
        assert_eq!(upload.received(floor).unwrap(), OVERLAP);
        assert_eq!(upload.received(end).unwrap(), upload.pending.len());
        assert!(upload.received(end + 1).is_err());
        upload.confirm();
        assert!(upload.received(end - 1).is_err());
        assert_eq!(upload.received(end).unwrap(), OVERLAP);
        upload.pending.extend(b"next");
        upload.advance(OUTSTANDING);
        assert_eq!(upload.confirmed, end);
    }

    #[test]
    fn copy_data_keeps_a_short_tail_and_reconciles_an_ambiguous_block() {
        let mut upload = Upload::default();
        let length = crate::model::chunk::SSH_BLOCK_SIZE as usize;
        let block = vec![7; length];
        upload.copied(&block);
        upload.copied(b"end");
        let end = length as u64 + 3;
        assert_eq!(upload.confirmed, end);
        assert_eq!(upload.start, end - OVERLAP as u64);
        assert_eq!(upload.pending.len(), OVERLAP);
        assert_eq!(&upload.pending.make_contiguous()[OVERLAP - 3..], b"end");
        upload.interrupted_copy(&block);
        assert!(upload.received(end - 1).is_err());
        assert_eq!(upload.received(end).unwrap(), OVERLAP);
        assert_eq!(upload.received(end + 1).unwrap(), OVERLAP + 1);
        assert_eq!(
            upload.received(end + length as u64).unwrap(),
            OVERLAP + length
        );
        assert!(upload.received(end + length as u64 + 1).is_err());
        upload.confirm();
        assert_eq!(upload.pending.make_contiguous(), &block[..OVERLAP]);
    }

    #[test]
    fn protocol_errors_are_not_replayed_as_transport_failures() {
        for (message, expected) in [
            ("session closed", VfsErrorKind::Transient),
            ("Timeout", VfsErrorKind::Transient),
            ("Permission denied", VfsErrorKind::Protocol),
            ("Failure", VfsErrorKind::Protocol),
        ] {
            let error = russh_sftp::client::error::Error::IO(message.into());
            assert_eq!(map_sftp_err("read_range", error).kind, expected);
        }
    }
}
