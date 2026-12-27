//! Read the extension list in the server's first reply without probing a write during Compare.
//! russh-sftp consumes VERSION privately, and its sync_all silently succeeds without fsync.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;

use russh_sftp::client::{Config, SftpSession};
use russh_sftp::protocol::{Packet, VERSION};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::super::error::{VfsError, VfsErrorKind, VfsResult};
use super::channel::{Channel, Session};
use super::Support;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Extensions {
    pub hardlink: Support,
    pub fsync: Support,
    pub copy_data: Support,
    pub statvfs: Support,
}

struct VersionReader<R> {
    stream: R,
    packet: Option<Vec<u8>>,
    extensions: Arc<OnceLock<Extensions>>,
}

impl<R: AsyncRead + Unpin> AsyncRead for VersionReader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        std::task::ready!(Pin::new(&mut self.stream).poll_read(cx, buf))?;
        if let Some(packet) = self.packet.as_mut() {
            packet.extend_from_slice(&buf.filled()[before..]);
            if let Some(header) = packet.first_chunk::<4>() {
                let len = u32::from_be_bytes(*header);
                if !(5..=Config::default().max_packet_len).contains(&len) {
                    buf.set_filled(before);
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid SFTP VERSION length",
                    )));
                }
                if packet.len() >= 4 + len as usize {
                    let features =
                        decode_version(&packet[4..4 + len as usize]).inspect_err(|_| {
                            // AsyncRead must never return new bytes alongside an error.
                            buf.set_filled(before);
                        })?;
                    self.packet = None;
                    let _ = self.extensions.set(features);
                }
            }
        }
        Poll::Ready(Ok(()))
    }
}

fn decode_version(reply: &[u8]) -> io::Result<Extensions> {
    use russh_sftp::extensions::{FSYNC, HARDLINK, STATVFS};
    let mut body = bytes::Bytes::copy_from_slice(reply);
    let Ok(Packet::Version(version)) = Packet::try_from(&mut body) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected SFTP VERSION",
        ));
    };
    if version.version != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "SFTP version 3 required",
        ));
    }
    let advertised = |key: &str, expected: &str| match version.extensions.get(key) {
        Some(value) if value == expected => Support::Yes,
        _ => Support::No,
    };
    Ok(Extensions {
        hardlink: advertised(HARDLINK, "1"),
        fsync: advertised(FSYNC, "1"),
        copy_data: advertised("copy-data", "1"),
        statvfs: advertised(STATVFS, "2"),
    })
}

// The upload recovery window must cover at least this many queued writes.
pub(super) const IN_FLIGHT_WRITES: usize = 8;

pub(super) async fn start<S>(stream: S, timeout: Duration) -> VfsResult<(Session, Extensions)>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (read, write) = tokio::io::split(stream);
    let (read, channel) = Channel::observe(read);
    let extensions = Arc::new(OnceLock::new());
    let reader = VersionReader {
        stream: read,
        packet: Some(Vec::new()),
        extensions: extensions.clone(),
    };
    let config = Config {
        request_timeout_secs: timeout.as_secs(),
        max_concurrent_writes: IN_FLIGHT_WRITES,
        ..Config::default()
    };
    let session = channel
        .watch(async move {
            SftpSession::new_with_config(tokio::io::join(reader, write), config)
                .await
                .map_err(|e| super::map_sftp_err("SFTP handshake", e))
        })
        .await?;
    let features = extensions
        .get()
        .copied()
        .ok_or_else(|| VfsError::new(VfsErrorKind::Protocol, "missing SFTP VERSION"))?;
    Ok((Session::new(session, channel, timeout), features))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_version_never_returns_bytes_alongside_an_error() {
        use tokio::io::AsyncReadExt;
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for bytes in [&[0xff; 4][..], &[0, 0, 0, 5, 2, 0, 0, 0, 4]] {
            let mut reader = VersionReader {
                stream: bytes,
                packet: Some(Vec::new()),
                extensions: Arc::new(OnceLock::new()),
            };
            let mut buf = Vec::with_capacity(32);
            assert!(rt.block_on(reader.read_buf(&mut buf)).is_err());
            assert!(buf.is_empty());
            assert!(reader.extensions.get().is_none());
        }
    }

    #[test]
    fn a_lost_channel_ends_every_unanswered_request_before_the_request_timeout() {
        use crate::model::event::SshIssue;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (stream, mut server) = tokio::io::duplex(4096);
            let peer = async move {
                let mut hello = [0; 9];
                server.read_exact(&mut hello).await.unwrap();
                assert_eq!(hello, [0, 0, 0, 5, 1, 0, 0, 0, 3]);
                server
                    .write_all(&[0, 0, 0, 5, 2, 0, 0, 0, 3])
                    .await
                    .unwrap();
                for _ in 0..2 {
                    let n = server.read_u32().await.unwrap();
                    assert!((5..=1024).contains(&n));
                    server.read_exact(&mut vec![0; n as usize]).await.unwrap();
                }
                server.shutdown().await.unwrap();
            };
            let client = async {
                let (session, _) = start(stream, Duration::from_secs(90)).await.unwrap();
                let session = &session;
                let check = |path: &'static str| {
                    session.channel.watch(async move {
                        session
                            .api
                            .symlink_metadata(path)
                            .await
                            .map_err(|error| super::super::map_sftp_err("stat", error))
                    })
                };
                let (one, two) = tokio::join!(check("one"), check("two"));
                for reply in [one, two] {
                    let Err(error) = reply else {
                        panic!("unexpected stat success")
                    };
                    assert_eq!(error.kind, VfsErrorKind::Transient);
                    assert_eq!(error.connection_issue(), SshIssue::ChannelClosed);
                }
            };
            tokio::time::timeout(Duration::from_secs(4), async { tokio::join!(peer, client) })
                .await
                .expect("waiting for a dead SFTP channel exceeded the test deadline");
        });
    }

    #[test]
    fn server_must_advertise_the_exact_version_of_each_extension() {
        let mut packet = vec![2, 0, 0, 0, 3];
        assert_eq!(decode_version(&packet).unwrap().hardlink, Support::No);
        assert_eq!(decode_version(&packet).unwrap().statvfs, Support::No);
        for field in [
            "hardlink@openssh.com",
            "1",
            "fsync@openssh.com",
            "9",
            "copy-data",
            "1",
            "statvfs@openssh.com",
            "2",
        ] {
            packet.extend((field.len() as u32).to_be_bytes());
            packet.extend(field.as_bytes());
        }
        let features = decode_version(&packet).unwrap();
        assert_eq!(features.hardlink, Support::Yes);
        assert_eq!(features.fsync, Support::No);
        assert_eq!(features.copy_data, Support::Yes);
        assert_eq!(features.statvfs, Support::Yes);
        *packet.last_mut().unwrap() = b'1';
        assert_eq!(decode_version(&packet).unwrap().statvfs, Support::No);
        packet[4] = 4;
        assert!(decode_version(&packet).is_err());
        assert!(decode_version(&[]).is_err());
    }
}
