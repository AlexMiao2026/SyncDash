//! One signal belongs to one SFTP transport, including the copy-data channel.
//! russh-sftp can stop its reader on EOF while a pending request still owns a
//! response slot. Wake all waiters without changing the slow-request deadline.
//! Only the operation owner decides whether a failed request can be retried.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::watch;

use super::super::block_with_timeout;
use super::{map_sftp_err, VfsError, VfsErrorKind, VfsResult};
use crate::model::event::SshIssue;

pub(super) struct Channel(watch::Sender<()>);

struct Reader<R> {
    input: R,
    alive: Option<watch::Receiver<()>>,
}

impl<R: AsyncRead + Unpin> AsyncRead for Reader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.alive.is_none() || buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let before = buf.filled().len();
        let result = std::task::ready!(Pin::new(&mut self.input).poll_read(cx, buf));
        let ended = match &result {
            Ok(()) => buf.filled().len() == before,
            Err(error) => !matches!(
                error.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ),
        };
        if ended {
            self.alive.take();
        }
        Poll::Ready(result)
    }
}

impl Channel {
    pub(super) fn observe<R: AsyncRead + Unpin>(input: R) -> (impl AsyncRead + Unpin, Self) {
        let (end, alive) = watch::channel(());
        (
            Reader {
                input,
                alive: Some(alive),
            },
            Self(end),
        )
    }

    pub(super) async fn watch<T>(
        &self,
        future: impl Future<Output = VfsResult<T>>,
    ) -> VfsResult<T> {
        let disconnected = || {
            VfsError::new(
                VfsErrorKind::Transient,
                "SSH channel closed while awaiting an SFTP response",
            )
            .with_issue(SshIssue::ChannelClosed)
        };
        if self.0.is_closed() {
            return Err(disconnected());
        }
        tokio::select! {
            biased;
            // An acknowledged operation remains successful even if the server
            // sent EOF immediately after its reply.
            response = future => response,
            _ = self.0.closed() => Err(disconnected()),
        }
    }
}

/// The protocol client and its stream lifetime are pinned together. Observing
/// a replacement connection must never mask EOF on an older file handle.
pub(super) struct Session {
    pub(super) batches: super::batch::Batches,
    pub api: russh_sftp::client::SftpSession,
    pub channel: Channel,
    runtime: tokio::runtime::Handle,
    timeout: Duration,
}

impl Session {
    pub(super) fn new(
        api: russh_sftp::client::SftpSession,
        channel: Channel,
        timeout: Duration,
    ) -> Self {
        Self {
            batches: Default::default(),
            api,
            channel,
            runtime: tokio::runtime::Handle::current(),
            timeout,
        }
    }

    pub(super) fn block<T>(
        &self,
        what: &str,
        future: impl Future<Output = VfsResult<T>>,
    ) -> VfsResult<T> {
        block_with_timeout(
            &self.runtime,
            self.timeout,
            what,
            None,
            self.channel.watch(future),
        )
    }

    pub(super) fn command<T>(
        &self,
        what: &str,
        endpoint: Option<&str>,
        future: impl Future<Output = Result<T, russh_sftp::client::error::Error>>,
    ) -> VfsResult<T> {
        block_with_timeout(
            &self.runtime,
            self.timeout,
            what,
            endpoint,
            self.channel
                .watch(async move { future.await.map_err(|e| map_sftp_err(what, e)) }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn closing_one_transport_wakes_pending_and_late_calls_only_on_that_session() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (local, mut remote) = tokio::io::duplex(1024);
            let (mut reader, signal) = Channel::observe(local);
            let (_live, other) = Channel::observe(tokio::io::empty());
            assert_eq!(reader.read(&mut []).await.unwrap(), 0);
            assert!(!signal.0.is_closed());
            let pending = || signal.watch(std::future::pending::<VfsResult<()>>());
            let eof = async {
                remote.write_all(&[77]).await.unwrap();
                remote.shutdown().await.unwrap();
                assert_eq!(reader.read_u8().await.unwrap(), 77);
                assert!(!signal.0.is_closed());
                assert_eq!(reader.read(&mut [0]).await.unwrap(), 0);
            };
            let (a, b, ()) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(biased;pending(),pending(),eof)
            })
            .await
            .expect("the reader did not wake every pending request");
            for result in [
                a,
                b,
                signal
                    .watch(async { panic!("must not send on a closed channel") })
                    .await,
            ] {
                let error = result.unwrap_err();
                assert_eq!(error.kind, VfsErrorKind::Transient);
                assert_eq!(error.connection_issue(), SshIssue::ChannelClosed);
            }
            assert_eq!(other.watch(async { Ok(12) }).await.unwrap(), 12);
        });
    }

    #[test]
    fn a_ready_reply_wins_over_an_immediate_eof() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let (reader, channel) = Channel::observe(tokio::io::empty());
            let result = channel
                .watch(async move {
                    drop(reader);
                    Ok(42)
                })
                .await;
            assert_eq!(result.unwrap(), 42);
        });
    }
}
