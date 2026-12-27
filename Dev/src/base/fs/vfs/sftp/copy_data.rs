//! OpenSSH copy-data only accepts two handles on the same SFTP connection.
//! russh-sftp's high-level session keeps its handles private, so one auxiliary
//! v3 channel per Update owns both. It can neither create nor rename a file.
//! Any ambiguous copy is reconciled against the primary upload window.

use russh_sftp::client::{error::Error, Config, RawSftpSession};
use russh_sftp::protocol::{OpenFlags, Packet, StatusCode, VERSION};

use super::super::ReconnectGuard;
use super::channel::Channel;
use super::openssh::{self, Auxiliary};
use super::{
    attrs_none, map_sftp_err, meta_of, Connection, VfsEntryKind, VfsError, VfsErrorKind, VfsResult,
};

pub(super) struct Copier {
    _process: tokio::process::Child,
    channel: Channel,
    raw: RawSftpSession,
    source: String,
    stage: String,
    size: u64,
}

fn invalid() -> VfsError {
    VfsError::new(
        VfsErrorKind::Protocol,
        "SSH copy-data refused changed lease, file or handle",
    )
}

fn map(error: Error) -> VfsError {
    map_sftp_err("SSH copy-data", error)
}

async fn open_file(raw: &RawSftpSession, path: &str, flags: OpenFlags) -> VfsResult<(String, u64)> {
    let entry = meta_of(
        &raw.lstat(path)
            .await
            .map_err(|e| map_sftp_err("copy-data lstat", e))?
            .attrs,
    )?;
    if entry.kind != VfsEntryKind::File {
        return Err(invalid());
    }
    let handle = raw
        .open(path, flags, attrs_none())
        .await
        .map_err(|e| {
            map_sftp_err(
                if flags.contains(OpenFlags::WRITE) {
                    "copy-data open stage"
                } else {
                    "copy-data open input"
                },
                e,
            )
        })?
        .handle;
    let opened = meta_of(
        &raw.fstat(&handle)
            .await
            .map_err(|e| map_sftp_err("copy-data fstat", e))?
            .attrs,
    )?;
    if opened.kind != VfsEntryKind::File
        || opened.size != entry.size
        || opened.mtime_ms != entry.mtime_ms
    {
        return Err(invalid());
    }
    Ok((handle, entry.size))
}

async fn verify_root(raw: &RawSftpSession, root: &str, guard: &ReconnectGuard) -> VfsResult<()> {
    for (rel, expected) in &guard.records {
        let path = format!("{root}/{rel}");
        let (handle, size) = open_file(raw, &path, OpenFlags::READ).await?;
        if size != expected.len() as u64 || size == 0 || size > 64 * 1024 {
            return Err(invalid());
        }
        let actual = raw.read(&handle, 0, size as u32 + 1).await.map_err(map)?;
        raw.close(handle).await.map_err(map)?;
        if actual.data != *expected {
            return Err(invalid());
        }
    }
    // SFTP v3 NoSuchFile alone cannot prove that a release record is absent.
    let dir = raw.opendir(root).await.map_err(map)?.handle;
    loop {
        match raw.readdir(&dir).await {
            Ok(page)
                if page.files.is_empty()
                    || page.files.iter().any(|file| file.filename == guard.release) =>
            {
                return Err(invalid())
            }
            Ok(_) => (),
            Err(Error::Status(status)) if status.status_code == StatusCode::Eof => break,
            Err(error) => return Err(map(error)),
        }
    }
    raw.close(dir).await.map_err(map)?;
    Ok(())
}

impl Copier {
    pub fn open(conn: &Connection, source: &str, stage: &str, offset: u64) -> VfsResult<Self> {
        let guard = conn.copy_guard()?;
        let root = conn.root_abs.trim_end_matches('/');
        let suffix = stage
            .strip_prefix(root)
            .filter(|s| s.starts_with('/'))
            .ok_or_else(invalid)?;
        if source.rsplit_once('/').map(|p| p.0) != stage.rsplit_once('/').map(|p| p.0)
            || source == stage
        {
            return Err(invalid());
        }
        super::super::block_with_timeout(
            conn.rt.handle(),
            conn.timeout,
            "open SSH copy-data",
            None,
            async {
                let Auxiliary { process, tx, rx } = openssh::auxiliary(conn, false).await?;
                let (rx, channel) = Channel::observe(rx);
                let raw = RawSftpSession::new_with_config(
                    tokio::io::join(rx, tx),
                    Config {
                        request_timeout_secs: conn.timeout.as_secs(),
                        ..Config::default()
                    },
                );
                let (source, stage, size) = channel
                    .watch(async {
                        let version = raw.init().await.map_err(map)?;
                        if version.version != VERSION
                            || version.extensions.get("copy-data").map(String::as_str) != Some("1")
                        {
                            return Err(VfsError::unsupported(
                                "SSH copy-data support changed during Apply",
                            ));
                        }
                        for (end, _) in suffix.match_indices('/') {
                            let dir = &stage[..root.len() + end];
                            if !raw.lstat(dir).await.map_err(map)?.attrs.is_dir() {
                                return Err(invalid());
                            }
                        }
                        verify_root(&raw, root, &guard).await?;
                        let (source, size) = open_file(&raw, source, OpenFlags::READ).await?;
                        let (stage, actual) = open_file(&raw, stage, OpenFlags::WRITE).await?;
                        if actual != offset || source == stage {
                            return Err(invalid());
                        }
                        Ok((source, stage, size))
                    })
                    .await?;
                Ok(Self {
                    _process: process,
                    channel,
                    raw,
                    source,
                    stage,
                    size,
                })
            },
        )
    }

    pub async fn append(&self, from: u64, length: u64, to: u64) -> VfsResult<()> {
        // Length zero has a different wire meaning (copy to EOF).
        if length == 0 || from.checked_add(length).is_none_or(|end| end > self.size) {
            return Err(invalid());
        }
        let mut packet = Vec::with_capacity(32 + self.source.len() + self.stage.len());
        put_handle(&mut packet, &self.source);
        packet.extend(from.to_be_bytes());
        packet.extend(length.to_be_bytes());
        put_handle(&mut packet, &self.stage);
        packet.extend(to.to_be_bytes());
        let reply = self
            .channel
            .watch(async { self.raw.extended("copy-data", packet).await.map_err(map) })
            .await?;
        match reply {
            Packet::Status(status) if status.status_code == StatusCode::Ok => Ok(()),
            Packet::Status(status) => Err(map_sftp_err(
                &format!("SSH copy-data at byte {to}"),
                Error::Status(status),
            )),
            _ => Err(invalid()),
        }
    }

    pub async fn close(self) -> VfsResult<()> {
        self.channel
            .watch(async {
                self.raw.close(&self.stage).await.map_err(map)?;
                self.raw.close(&self.source).await.map_err(map)?;
                self.raw.close_session().map_err(map)
            })
            .await
    }
}

fn put_handle(packet: &mut Vec<u8>, handle: &str) {
    packet.extend((handle.len() as u32).to_be_bytes());
    packet.extend(handle.as_bytes());
}
