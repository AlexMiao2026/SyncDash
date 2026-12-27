//! One live SFTP channel per root. A lease reader and several copies can observe
//! the same outage. Only the first caller reconnects, the others reuse its result.
//! Retry reads and explicitly reconciled streams only, never namespace mutations.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::Session;
use russh_sftp::client::SftpSession;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::super::{block_with_timeout, ReconnectGuard};
use super::{
    handshake, map_sftp_err, meta_of, Conn, EndpointSpec, VfsEntryKind, VfsError, VfsErrorKind,
    VfsResult,
};
use crate::model::event::{ReconnectState, SshDiagnostic, SshIssue};

#[derive(Clone)]
pub(super) struct Connector {
    pub spec: EndpointSpec,
    pub traffic: Arc<super::traffic::Traffic>,
    pub config: Option<std::path::PathBuf>,
}

impl Connector {
    pub fn system_command(&self) -> VfsResult<std::process::Command> {
        let mut client = super::openssh::client()?;
        if let Some(config) = &self.config {
            if !config.is_absolute() || !config.is_file() {
                return Err(VfsError::unsupported(
                    "SYNCDASH_SSH_CONFIG must be the absolute path to an existing local OpenSSH configuration file",
                ));
            }
            client.arg("-F").arg(config);
        }
        Ok(client)
    }

    pub fn open(&self, rt: &tokio::runtime::Handle) -> VfsResult<Conn> {
        block_with_timeout(
            rt,
            self.spec.timeout(),
            "SSH and SFTP setup",
            Some(&self.spec.display()),
            super::connect::connect_and_open(self),
        )
    }
}

struct State {
    current: Result<Conn, (VfsErrorKind, String)>,
    guard: Option<ReconnectGuard>,
}

impl State {
    fn live(&self) -> VfsResult<&Conn> {
        self.current
            .as_ref()
            .map_err(|(kind, detail)| VfsError::new(*kind, detail))
    }
}

pub(super) struct Connection {
    // Streams can outlive the backend. Reap the private OpenSSH process before
    // the last runtime owner waits for blocking Windows pipe readers to finish.
    state: Mutex<State>,
    pub(super) connector: Connector,
    pub rt: Arc<tokio::runtime::Runtime>,
    pub timeout: Duration,
    pub extensions: handshake::Extensions,
    pub server_line: String,
    pub resolved_host: Option<String>,
    pub root_abs: String,
}

const BACKOFF_MS: [u64; 7] = [250, 1000, 2500, 5000, 10_000, 20_000, 30_000];
const UNMONITORED_ATTEMPTS: usize = 4;

fn delay_ms(reopens: usize, attempt: usize) -> u64 {
    BACKOFF_MS[reopens.saturating_add(attempt).min(BACKOFF_MS.len() - 1)]
}

impl Connection {
    pub fn new(connector: Connector, rt: Arc<tokio::runtime::Runtime>) -> VfsResult<Self> {
        let initial = connector.open(rt.handle())?;
        Ok(Self {
            timeout: connector.spec.timeout(),
            connector,
            rt,
            extensions: initial.extensions,
            server_line: initial.server_line.clone(),
            resolved_host: initial.resolved_host.clone(),
            root_abs: initial.root_abs.clone(),
            state: Mutex::new(State {
                current: Ok(initial),
                guard: None,
            }),
        })
    }

    pub fn set_guard(&self, guard: Option<ReconnectGuard>) {
        self.state.lock().unwrap().guard = guard;
    }

    pub fn copy_guard(&self) -> VfsResult<ReconnectGuard> {
        self.state.lock().unwrap().guard.clone().ok_or_else(|| {
            VfsError::new(
                VfsErrorKind::Protocol,
                "SSH copy-data requires an active root lease",
            )
        })
    }

    pub fn session(&self) -> VfsResult<Arc<Session>> {
        Ok(self.state.lock().unwrap().live()?.sftp.clone())
    }

    pub fn read<T>(&self, mut request: impl FnMut(&Arc<Session>) -> VfsResult<T>) -> VfsResult<T> {
        let mut session = self.session()?;
        let mut reopens = 0;
        loop {
            match request(&session) {
                Ok(out) => return Ok(out),
                Err(error) => session = self.recover(&session, error, reopens)?,
            }
            reopens += 1;
        }
    }

    pub(super) fn check_lease(&self, guard: &ReconnectGuard) -> VfsResult<()> {
        self.read(|session| {
            session.block(
                "SSH lease verification",
                verify_lease(&session.api, &self.root_abs, guard),
            )
        })
    }

    pub fn recover(
        &self,
        failed: &Arc<Session>,
        error: VfsError,
        reopens: usize,
    ) -> VfsResult<Arc<Session>> {
        if error.kind != VfsErrorKind::Transient {
            return Err(error);
        }
        let mut state = self.state.lock().unwrap();
        let monitored = state.guard.as_ref().is_some_and(|g| g.stop.monitored());
        if !monitored && reopens >= UNMONITORED_ATTEMPTS {
            return Err(error);
        }
        let current = state.live()?;
        if !Arc::ptr_eq(&current.sftp, failed) {
            return Ok(current.sftp.clone());
        }
        // Reap the previous private SSH child before opening any existing temp by name.
        // On exhaustion this terminal error also prevents another worker starting a retry storm.
        let started = std::time::Instant::now();
        let mut last_issue = error.connection_issue();
        let diagnostic = |issue, state| SshDiagnostic {
            issue,
            state,
            elapsed_ms: started.elapsed().as_millis() as u64,
        };
        state.current = Err((error.kind, error.detail));
        let mut attempt = 0;
        while monitored || attempt < UNMONITORED_ATTEMPTS {
            let delay = delay_ms(reopens, attempt);
            attempt += 1;
            if attempt <= BACKOFF_MS.len() || attempt % 10 == 0 {
                crate::log_warn!(
                    "sftp",
                    "SSH connection interrupted. Reconnecting in {delay} ms (attempt {attempt})"
                );
            }
            let guard = state.guard.as_ref();
            if let Some(guard) = guard {
                guard.stop.report(
                    attempt,
                    Some(delay),
                    diagnostic(last_issue, ReconnectState::Retrying),
                );
            }
            let replacement = self.rt.block_on(async {
                let attempt = async {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                    tokio::time::timeout(self.timeout, self.checked_connection(guard))
                        .await
                        .map_err(|_| {
                            VfsError::new(VfsErrorKind::Transient, "SSH reconnect timed out")
                                .with_issue(SshIssue::Timeout)
                        })?
                };
                if let Some(guard) = guard {
                    tokio::select! {
                        biased;
                        _ = guard.stop.wake.notified() => Err(VfsError::new(VfsErrorKind::Io,
                            "Apply stopped during SSH reconnect").with_issue(SshIssue::Stopped)),
                        result = attempt => result,
                    }
                } else {
                    attempt.await
                }
            });
            match replacement {
                Ok(next) => {
                    crate::log_info!("sftp", "SSH reconnected after {attempt} attempt(s)");
                    if let Some(guard) = guard {
                        guard.stop.report(
                            attempt,
                            None,
                            diagnostic(last_issue, ReconnectState::Restored),
                        );
                    }
                    let session = next.sftp.clone();
                    state.current = Ok(next);
                    return Ok(session);
                }
                Err(error) => {
                    // A missing lease record must never turn into "file absent" on an unrelated lookup.
                    let kind = if error.kind == VfsErrorKind::NotFound {
                        VfsErrorKind::Protocol
                    } else {
                        error.kind
                    };
                    last_issue = error.connection_issue();
                    if kind != VfsErrorKind::Transient {
                        if let Some(guard) = guard {
                            let outcome = if last_issue == SshIssue::Stopped {
                                ReconnectState::Stopped
                            } else {
                                ReconnectState::Blocked
                            };
                            guard
                                .stop
                                .report(attempt, None, diagnostic(last_issue, outcome));
                        }
                    }
                    state.current = Err((kind, format!("SSH reconnect failed: {}", error.detail)));
                    if error.kind != VfsErrorKind::Transient {
                        break;
                    }
                }
            }
        }
        Err(state.live().err().expect("all reconnect attempts failed"))
    }

    // Some SFTP servers corrupt the session on statvfs. Verify the same endpoint,
    // root and extensions on a disposable connection and leave the live one alone.
    pub fn available_space(&self) -> VfsResult<(u64, u64)> {
        block_with_timeout(
            self.rt.handle(),
            self.timeout,
            "SSH free space",
            Some(&self.connector.spec.display()),
            async {
                let probe = self.checked_connection(None).await?;
                let info = probe
                    .sftp
                    .channel
                    .watch(async {
                        probe
                            .sftp
                            .api
                            .fs_info(&probe.root_abs)
                            .await
                            .map_err(|e| map_sftp_err("statvfs", e))
                    })
                    .await?
                    .ok_or_else(|| VfsError::unsupported("missing statvfs v2"))?;
                capacity(
                    info.fragment_size,
                    info.blocks,
                    info.blocks_free,
                    info.blocks_avail,
                )
            },
        )
    }

    async fn checked_connection(&self, guard: Option<&ReconnectGuard>) -> VfsResult<Conn> {
        let next = super::connect::connect_and_open(&self.connector).await?;
        if next.resolved_host != self.resolved_host
            || next.root_abs != self.root_abs
            || next.extensions != self.extensions
        {
            return Err(VfsError::new(
                VfsErrorKind::Protocol,
                "SSH endpoint, root or capabilities changed on a new connection",
            )
            .with_issue(SshIssue::EndpointChanged));
        }
        if let Some(guard) = guard {
            next.sftp
                .channel
                .watch(verify_lease(&next.sftp.api, &next.root_abs, guard))
                .await?;
        }
        Ok(next)
    }
}

// SFTP reports counts in fragments. Root-reserved blocks cannot be budgeted
// for the login account, even when the filesystem still has free blocks.
fn capacity(unit: u64, blocks: u64, free: u64, available: u64) -> VfsResult<(u64, u64)> {
    let invalid = || VfsError::new(VfsErrorKind::Protocol, "invalid SFTP statvfs capacity");
    if unit == 0 || blocks == 0 || available > free || free > blocks {
        return Err(invalid());
    }
    let total = blocks.checked_mul(unit).ok_or_else(invalid)?;
    Ok((available * unit, total))
}

/// Never combine observations from two connections. Drain every file
/// handle before reporting an error or retrying the whole proof.
async fn verify_lease(session: &SftpSession, root: &str, guard: &ReconnectGuard) -> VfsResult<()> {
    let base = root.trim_end_matches('/');
    let lost = || {
        VfsError::new(
            VfsErrorKind::Protocol,
            "SSH root lease changed or was released",
        )
        .with_issue(SshIssue::LeaseChanged)
    };
    let lookup = |e| map_sftp_err("lease check", e);
    let verify = |index: usize| async move {
        let (rel, expected) = &guard.records[index];
        let path = format!("{base}/{rel}");
        let meta = meta_of(&session.symlink_metadata(&path).await.map_err(lookup)?)?;
        if meta.kind != VfsEntryKind::File || meta.size != expected.len() as u64 {
            return Err(lost());
        }
        let mut file = session.open(path).await.map_err(lookup)?;
        let mut bytes = Vec::with_capacity(expected.len() + 1);
        let read = (&mut file)
            .take(meta.size + 1)
            .read_to_end(&mut bytes)
            .await;
        let close = file.shutdown().await;
        read.map_err(super::resume::stream_error)?;
        close.map_err(super::resume::stream_error)?;
        if &bytes != expected {
            return Err(lost());
        }
        Ok(())
    };
    let release = async {
        let path = format!("{base}/{}", guard.release);
        match session.symlink_metadata(&path).await.map_err(lookup) {
            Ok(_) => Err(lost()),
            Err(e) if e.kind == VfsErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    };
    let (anchor, claim, absent, listing) =
        tokio::join!(verify(0), verify(1), release, session.read_dir(root));
    anchor?;
    claim?;
    absent?;
    if listing
        .map_err(lookup)?
        .into_iter()
        .any(|entry| entry.file_name() == guard.release)
    {
        return Err(lost());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_uses_login_available_fragments_and_rejects_impossible_counts() {
        assert_eq!(capacity(1024, 100, 34, 29).unwrap(), (29_696, 102_400));
        assert_eq!(capacity(4096, 100, 4, 0).unwrap(), (0, 409_600));
        for (unit, total, free, available) in [
            (0, 100, 1, 1),
            (1, 0, 0, 0),
            (1, 100, 101, 1),
            (1, 100, 10, 11),
            (4096, u64::MAX, 1, 1),
        ] {
            assert_eq!(
                capacity(unit, total, free, available).unwrap_err().kind,
                VfsErrorKind::Protocol
            );
        }
    }

    #[test]
    fn backoff_caps_even_when_handshakes_succeed_but_requests_keep_failing() {
        assert_eq!(delay_ms(0, 0), 250);
        assert_eq!(delay_ms(0, UNMONITORED_ATTEMPTS), 10_000);
        assert_eq!(delay_ms(3, 3), 30_000);
        assert_eq!(delay_ms(usize::MAX, 1000), 30_000);
    }
}
