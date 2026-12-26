//! In-process SSH transport for the peer lane, sharing `fs::ssh` authentication and host checks.
//!
//! SSH exec carries a command string interpreted by the remote login shell. Probe uses a
//! restricted executable path until the remote OS is known. The subsequent commands quote
//! each argument for that shell and bound each network wait independently of total job time.

use std::future::Future;
use std::io::{Error, ErrorKind, Read};
use std::time::Duration;

use russh::ChannelMsg;

use crate::fs::ssh;
use crate::fs::vfs::cred::credentials_for;
use crate::fs::vfs::spec::{default_port, is_peer_scheme, parse, EndpointSpec, RootSpec};
use crate::obs::progress::RunCtx;

/// This peer protocol requires marker checks and length-checked package reception.
pub const PEER_PROTOCOL: u32 = 1;

type UploadStream<'a> = (std::fs::File, &'a mut dyn FnMut(u64) -> std::io::Result<()>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerShell {
    Posix,
    PowerShell,
}

impl PeerShell {
    pub fn from_os(os: &str) -> std::io::Result<Self> {
        match os {
            "windows" => Ok(Self::PowerShell),
            "linux" | "macos" => Ok(Self::Posix),
            _ => Err(Error::new(ErrorKind::InvalidData, "unsupported peer OS")),
        }
    }
}

/// The login shell is still unknown. Only a portable literal or a path with an
/// unambiguous platform prefix can be used before the probe.
pub fn probe_command(exe: &str) -> std::io::Result<String> {
    if exe.is_empty()
        || !exe
            .chars()
            .all(|c| c.is_alphanumeric() || "/\\._-+: ~".contains(c))
        || (exe.contains('~') && !exe.starts_with("~/"))
    {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "peer exe must be a program path without shell syntax",
        ));
    }
    if !exe.contains(' ') {
        return Ok(format!("{exe} probe"));
    }
    let shell = if exe.starts_with('/') || exe.starts_with("~/") {
        PeerShell::Posix
    } else if matches!(exe.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
    {
        PeerShell::PowerShell
    } else {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "use an absolute peer executable path when it contains spaces",
        ));
    };
    Ok(peer_command(shell, exe, &["probe".into()]))
}

fn quote(shell: PeerShell, s: &str) -> String {
    match shell {
        PeerShell::Posix => format!("'{}'", s.replace('\'', r"'\''")),
        PeerShell::PowerShell => {
            // PowerShell also recognizes typographic single quotes as string delimiters.
            let mut literal = String::from("'");
            for ch in s.chars() {
                if matches!(ch, '\'' | '\u{2018}'..='\u{201b}') {
                    literal.push(ch);
                }
                literal.push(ch);
            }
            literal.push('\'');
            literal
        }
    }
}

pub fn peer_command(shell: PeerShell, exe: &str, args: &[String]) -> String {
    let mut command = match shell {
        PeerShell::Posix => match exe.strip_prefix("~/") {
            // The leading tilde alone must be eligible for shell expansion.
            Some(rest) => format!("~/{}", quote(shell, rest)),
            None => quote(shell, exe),
        },
        PeerShell::PowerShell => format!("chcp 65001 >$null; & {}", quote(shell, exe)),
    };
    for arg in args {
        command.push(' ');
        command.push_str(&quote(shell, arg));
    }
    if shell == PeerShell::PowerShell {
        // PowerShell's own exit status can otherwise hide a native command failure.
        command.push_str("; if (-not $?) { exit 1 }; exit $LASTEXITCODE");
    }
    command
}

/// A live session is shared across all commands in one Compare or Apply stage.
pub struct PeerSession {
    rt: tokio::runtime::Runtime,
    handle: russh::client::Handle<ssh::HostCheck>,
    host: String,
    timeout: Duration,
    quiet_timeout: Duration,
}

pub struct PeerAddr {
    pub host: String,
    pub port: u16,
    pub user: String,
}

pub(crate) fn endpoint(phrase: &str) -> std::io::Result<EndpointSpec> {
    if let RootSpec::Endpoint(r) = parse(phrase) {
        if is_peer_scheme(&r.scheme) {
            r.validate()
                .map_err(|message| Error::new(ErrorKind::InvalidInput, message))?;
            return Ok(r);
        }
    }
    Err(Error::new(
        ErrorKind::InvalidInput,
        "expected a peer:// root",
    ))
}

fn address(r: &EndpointSpec) -> PeerAddr {
    PeerAddr {
        host: r.host.clone(),
        port: r.port.unwrap_or_else(|| default_port(&r.scheme)),
        user: r.user.clone().unwrap_or_else(|| {
            std::env::var("USERNAME")
                .or_else(|_| std::env::var("USER"))
                .unwrap_or_default()
        }),
    }
}

/// A peer with no explicit user uses the local login name.
pub fn addr_of(phrase: &str) -> std::io::Result<PeerAddr> {
    endpoint(phrase).map(|r| address(&r))
}

fn quiet_timeout(r: &EndpointSpec) -> Duration {
    // Scans, chunk generation and package verification may read a large file
    // on the peer without emitting any SSH channel data.
    if r.opt("timeout").is_some() {
        r.timeout()
    } else {
        Duration::from_secs(300)
    }
}

/// Read-only commands can stop cooperatively even during a quiet scan. After handing
/// Apply to the peer we must keep listening for its result to avoid reporting a false stop.
async fn wait_for<T>(
    timeout: Duration,
    host: &str,
    operation: &str,
    ctx: Option<&RunCtx>,
    future: impl Future<Output = T>,
) -> std::io::Result<T> {
    let mut future = std::pin::pin!(future);
    let mut remaining = timeout;
    loop {
        let slice = if let Some(ctx) = ctx {
            ctx.checkpoint()?;
            remaining.min(Duration::from_millis(500))
        } else {
            remaining
        };
        match tokio::time::timeout(slice, future.as_mut()).await {
            Ok(result) => return Ok(result),
            Err(_) if remaining > slice => remaining -= slice,
            Err(_) => {
                return Err(Error::new(
                    ErrorKind::TimedOut,
                    format!("{operation} on {host} timed out after {timeout:?}"),
                ))
            }
        }
    }
}

impl PeerSession {
    pub fn open(phrase: &str) -> std::io::Result<PeerSession> {
        let spec = endpoint(phrase)?;
        let a = address(&spec);
        let timeout = spec.timeout();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_io()
            .enable_time()
            .thread_name("syncdash-peer")
            .build()?;
        let creds = credentials_for(&spec).map_err(Error::from)?;
        let session = rt
            .block_on(ssh::connect(
                &a.host,
                a.port,
                &a.user,
                &creds,
                timeout,
                &spec.display(),
            ))
            .map_err(Error::from)?;
        Ok(PeerSession {
            rt,
            handle: session.handle,
            host: a.host,
            timeout,
            quiet_timeout: quiet_timeout(&spec),
        })
    }

    pub fn probe(&self, cmd: &str, ctx: &RunCtx) -> std::io::Result<Vec<u8>> {
        self.capture_with_timeout(cmd, ctx, self.timeout)
    }

    pub fn capture(&self, cmd: &str, ctx: &RunCtx) -> std::io::Result<Vec<u8>> {
        self.capture_with_timeout(cmd, ctx, self.quiet_timeout)
    }

    fn capture_with_timeout(
        &self,
        cmd: &str,
        ctx: &RunCtx,
        timeout: Duration,
    ) -> std::io::Result<Vec<u8>> {
        let (out, code) = self.run(cmd, None, Some(ctx), timeout)?;
        if code != 0 {
            return Err(Error::other(format!(
                "SSH command failed on {} (exit {code})",
                self.host
            )));
        }
        Ok(out)
    }

    pub fn run_status(&self, cmd: &str) -> std::io::Result<bool> {
        Ok(self.run(cmd, None, None, self.quiet_timeout)?.1 == 0)
    }

    pub fn send_file(
        &self,
        cmd: &str,
        file: std::fs::File,
        on_chunk: &mut dyn FnMut(u64) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let (_, code) = self.run(cmd, Some((file, on_chunk)), None, self.timeout)?;
        if code != 0 {
            return Err(Error::other(format!(
                "package upload to {} failed (exit {code})",
                self.host
            )));
        }
        Ok(())
    }

    fn run(
        &self,
        cmd: &str,
        upload: Option<UploadStream<'_>>,
        read_ctx: Option<&RunCtx>,
        response_timeout: Duration,
    ) -> std::io::Result<(Vec<u8>, u32)> {
        self.rt.block_on(async {
            let mut ch = wait_for(
                self.timeout,
                &self.host,
                "opening SSH channel",
                read_ctx,
                self.handle.channel_open_session(),
            )
            .await?
            .map_err(|e| Error::other(format!("cannot open a channel to {}: {e}", self.host)))?;
            wait_for(
                self.timeout,
                &self.host,
                "starting peer command",
                read_ctx,
                ch.exec(true, cmd),
            )
            .await?
            .map_err(|e| Error::other(format!("exec refused by {}: {e}", self.host)))?;

            if let Some((mut f, on_chunk)) = upload {
                let mut buf = vec![0u8; 256 * 1024];
                loop {
                    let n = f.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    wait_for(
                        self.timeout,
                        &self.host,
                        "sending package",
                        None,
                        ch.data(&buf[..n]),
                    )
                    .await?
                    .map_err(|e| Error::other(format!("sending to {} failed: {e}", self.host)))?;
                    on_chunk(n as u64)?;
                }
                // The receiver checks the announced length before publishing the package.
                wait_for(self.timeout, &self.host, "ending upload", None, ch.eof())
                    .await?
                    .map_err(|e| Error::other(format!("eof to {} failed: {e}", self.host)))?;
            }

            let mut out = Vec::new();
            let mut code = None;
            loop {
                let msg = wait_for(
                    response_timeout,
                    &self.host,
                    "waiting for peer output",
                    read_ctx,
                    ch.wait(),
                )
                .await?;
                match msg {
                    Some(ChannelMsg::Data { ref data }) if read_ctx.is_some() => {
                        out.extend_from_slice(data)
                    }
                    Some(ChannelMsg::ExtendedData { ref data, ext: 1 }) => {
                        use std::io::Write as _;
                        let _ = std::io::stderr().write_all(data);
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                    Some(ChannelMsg::Failure | ChannelMsg::ExitSignal { .. }) => {
                        return Err(Error::other(format!(
                            "SSH command aborted on {}",
                            self.host
                        )));
                    }
                    Some(_) => {}
                    None => break,
                }
            }
            // A dropped connection without an exit status is never a successful Apply.
            Ok((out, code.unwrap_or(255)))
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_uses_a_program_path_before_the_shell_is_known() {
        assert_eq!(probe_command("syncdash").unwrap(), "syncdash probe");
        assert_eq!(
            probe_command("~/my tools/syncdash").unwrap(),
            "~/'my tools/syncdash' 'probe'"
        );
        assert!(probe_command(r"C:\Program Files\syncdash.exe")
            .unwrap()
            .contains(r"& 'C:\Program Files\syncdash.exe' 'probe'"));
        for invalid in [
            "",
            "syncdash --help",
            "syncdash;extra",
            "syncdash\nextra",
            "syncdash$var",
        ] {
            assert!(probe_command(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn a_quiet_scan_gets_more_time_by_default_and_honors_explicit_timeouts() {
        let default = endpoint("peer://host/dir").unwrap();
        assert_eq!(default.timeout(), Duration::from_secs(20));
        assert_eq!(quiet_timeout(&default), Duration::from_secs(300));
        let custom = endpoint("peer://host/dir|timeout=90").unwrap();
        assert_eq!(custom.timeout(), Duration::from_secs(90));
        assert_eq!(quiet_timeout(&custom), custom.timeout());
    }

    #[test]
    fn stalled_io_times_out_and_a_cancelled_read_never_starts() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let stalled = rt.block_on(wait_for(
            Duration::from_millis(2),
            "host",
            "test",
            None,
            std::future::pending::<()>(),
        ));
        assert_eq!(stalled.unwrap_err().kind(), ErrorKind::TimedOut);
        let ctx = RunCtx::null();
        ctx.ctl.request_cancel();
        let cancelled = rt.block_on(wait_for(
            Duration::from_secs(2),
            "host",
            "test",
            Some(&ctx),
            std::future::ready(()),
        ));
        assert_eq!(cancelled.unwrap_err().kind(), ErrorKind::Interrupted);
    }

    /// Moving in-process removed the child process, not the shell: sshd still hands the command
    /// string to the far side's login shell, so both dialects still have to be quoted for.
    #[test]
    fn posix_quoting_survives_an_embedded_quote() {
        let c = peer_command(
            PeerShell::Posix,
            "syncdash",
            &["scan".into(), "/it's/here".into()],
        );
        assert_eq!(c, r#"'syncdash' 'scan' '/it'\''s/here'"#);
        assert_eq!(
            peer_command(PeerShell::Posix, "~/my tools/syncdash", &[]),
            "~/'my tools/syncdash'"
        );
    }

    #[test]
    fn powershell_doubles_quotes_and_switches_the_code_page_first() {
        let c = peer_command(
            PeerShell::PowerShell,
            "sd.exe",
            &["scan".into(), "C:\\it's".into()],
        );
        // chcp 65001 or a non-ASCII path arrives mangled by the OEM code page
        assert!(c.starts_with("chcp 65001 >$null; & 'sd.exe'"), "{c}");
        assert!(
            c.ends_with("'C:\\it''s'; if (-not $?) { exit 1 }; exit $LASTEXITCODE"),
            "{c}"
        );
        assert_eq!(quote(PeerShell::PowerShell, "it’s"), "'it’’s'");
    }

    #[test]
    fn the_dialect_follows_the_probed_os() {
        assert_eq!(
            PeerShell::from_os("windows").unwrap(),
            PeerShell::PowerShell
        );
        assert_eq!(PeerShell::from_os("macos").unwrap(), PeerShell::Posix);
        assert!(PeerShell::from_os("").is_err());
    }

    #[test]
    fn a_peer_phrase_resolves_to_an_address() {
        let a = addr_of("peer://mac/Users/ben/x").unwrap();
        assert_eq!(a.host, "mac");
        assert_eq!(
            a.port, 22,
            "the ssh default, same as `ssh mac` would have used"
        );
        let a = addr_of("peer://ben@mac:2222/Users/ben/x").unwrap();
        assert_eq!(
            (a.host.as_str(), a.port, a.user.as_str()),
            ("mac", 2222, "ben")
        );
        // A non-peer phrase is a caller error, not something to dial anyway
        assert!(addr_of(r"D:\Code\x").is_err());
        assert!(addr_of("sftp://ben@mac/x").is_err());
        assert!(addr_of("peer://mac/x|timeout=0").is_err());
    }
}
