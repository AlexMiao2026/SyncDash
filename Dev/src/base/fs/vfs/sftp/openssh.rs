//! OpenSSH owns configuration, agent access, host trust and the jump route for ssh://.
//! File paths travel in SFTP or in a bounded stdin request to an explicitly enabled
//! read-only helper. No job value can select a shell command or an executable.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};

use super::super::error::{VfsError, VfsErrorKind, VfsResult};
use super::{handshake, EndpointSpec, SftpSession};

pub(super) struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        // This process is private to one root. Reap it even on handshake timeout or cancellation.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(windows)]
pub(super) fn client() -> VfsResult<Command> {
    use std::os::windows::process::CommandExt;
    let windows = std::env::var_os("SystemRoot")
        .ok_or_else(|| VfsError::unsupported("cannot locate Windows OpenSSH without SystemRoot"))?;
    let mut command =
        Command::new(std::path::PathBuf::from(windows).join("System32/OpenSSH/ssh.exe"));
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW

    // Win32-OpenSSH can inherit the outer sshd session's descriptor table
    // and hang on our new pipes. Only clear the SSH child's copy.
    // https://github.com/PowerShell/Win32-OpenSSH/issues/2037
    command.env_remove("c28fc6f98a2c44abbbd89d6a3037d0d9_POSIX_FD_STATE");
    Ok(command)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn client() -> VfsResult<Command> {
    Ok(Command::new("/usr/bin/ssh"))
}

fn configure(command: &mut Command, spec: &EndpointSpec, helper: Option<&str>) -> VfsResult<()> {
    spec.validate().map_err(VfsError::unsupported)?;
    if helper.is_none() {
        command.arg("-s");
    }
    command
        .args([
            "-T",
            "-a",
            "-x",
            "-S",
            "none",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oClearAllForwardings=yes",
            "-oPermitLocalCommand=no",
            "-oRemoteCommand=none",
            "-oServerAliveInterval=15",
            "-oServerAliveCountMax=3",
        ])
        .arg(format!("-oConnectTimeout={}", spec.timeout().as_secs()));
    if let Some(port) = spec.port {
        command.arg("-p").arg(port.to_string());
    }
    if let Some(user) = &spec.user {
        command.arg("-l").arg(user);
    }
    if let Some(key) = spec.opt("key") {
        let key = super::super::cred::expand_tilde(key);
        if !key.is_absolute() || !key.is_file() {
            return Err(VfsError::new(
                VfsErrorKind::Auth,
                "key= must name an existing local identity file using an absolute or ~/ path",
            ));
        }
        command.arg("-oIdentitiesOnly=yes").arg("-i").arg(key);
    }
    command.arg("--").arg(&spec.host);
    if let Some(exe) = helper {
        if spec.scheme != "ssh" || !spec.has_flag("blocks") || !trusted_executable(exe) {
            return Err(VfsError::unsupported(
                "invalid SSH block helper configuration",
            ));
        }
        command.arg(exe).arg("ssh-blocks");
    } else {
        command.arg("sftp");
    }
    Ok(())
}

// SSH joins remote arguments for the login shell. Even a locally configured
// executable must be one literal word on Unix, cmd.exe and PowerShell.
fn trusted_executable(exe: &str) -> bool {
    if exe == "syncdash" {
        return true;
    }
    let path = if super::super::spec::looks_like_drive_path(exe) {
        &exe[2..]
    } else {
        exe
    };
    path.starts_with('/')
        && matches!(path.rsplit('/').next(), Some("syncdash" | "syncdash.exe"))
        && path[1..].split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

pub(super) struct Auxiliary {
    pub process: tokio::process::Child,
    pub tx: super::traffic::Meter<ChildStdin>,
    pub rx: super::traffic::Meter<ChildStdout>,
}

pub(super) async fn auxiliary(conn: &super::Connection, hashes: bool) -> VfsResult<Auxiliary> {
    let spec = &conn.connector.spec;
    if spec.scheme != "ssh" || !spec.has_flag("blocks") {
        return Err(VfsError::unsupported("SSH blocks were not enabled"));
    }
    let exe = match std::env::var("SYNCDASH_SSH_BLOCKS_EXE") {
        Ok(exe) => exe,
        Err(std::env::VarError::NotPresent) => "syncdash".to_owned(),
        Err(_) => return Err(VfsError::unsupported("invalid SSH block helper path")),
    };
    let mut command = conn.connector.system_command()?;
    configure(&mut command, spec, hashes.then_some(exe.as_str()))?;
    let endpoint = resolved_endpoint(&command).await?;
    if conn.resolved_host.as_ref() != Some(&endpoint) {
        return Err(VfsError::new(
            VfsErrorKind::Protocol,
            "SSH endpoint changed before block transfer",
        ));
    }
    let mut process = tokio::process::Command::from(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let tx = process.stdin.take().expect("piped stdin");
    let rx = process.stdout.take().expect("piped stdout");
    Ok(Auxiliary {
        process,
        tx: conn.connector.traffic.measure(tx),
        rx: conn.connector.traffic.measure(rx),
    })
}

pub(super) async fn open(
    connector: &super::Connector,
) -> VfsResult<(Process, SftpSession, handshake::Extensions, String)> {
    let spec = &connector.spec;
    let mut command = connector.system_command()?;
    configure(&mut command, spec, None)?;
    let endpoint = resolved_endpoint(&command).await?;
    let (process, session, extensions) = start(command, spec.timeout(), &connector.traffic).await?;
    Ok((process, session, extensions, endpoint))
}

// Ask the same OpenSSH binary to evaluate Host and Match rules. Never persist the
// configuration, which may include proxy commands, key paths and environment values.
async fn resolved_endpoint(command: &Command) -> VfsResult<String> {
    let mut query = client()?;
    query.arg("-G").args(command.get_args());
    let mut child = tokio::process::Command::from(query)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            VfsError::new(
                VfsErrorKind::Io,
                format!("cannot start the system OpenSSH client: {e}"),
            )
        })?;
    let mut config = Vec::new();
    child
        .stdout
        .take()
        .expect("piped stdout")
        .take(1024 * 1024)
        .read_to_end(&mut config)
        .await?;
    if !child.wait().await?.success() {
        return Err(VfsError::unsupported(
            "OpenSSH could not resolve this host. Check your SSH configuration",
        ));
    }
    endpoint_digest(&config)
}

fn endpoint_digest(config: &[u8]) -> VfsResult<String> {
    let mut hasher = blake3::Hasher::new();
    for key in [b"hostname ".as_slice(), b"user ", b"port "] {
        let value = config
            .split(|b| *b == b'\n')
            .find_map(|line| line.strip_prefix(key))
            .map(|value| value.strip_suffix(b"\r").unwrap_or(value))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                VfsError::unsupported("OpenSSH did not return a complete host, user and port")
            })?;
        hasher.update(value);
        hasher.update(&[0]);
    }
    Ok(format!("ssh-{}", hasher.finalize().to_hex()))
}

async fn start(
    mut command: Command,
    timeout: Duration,
    traffic: &std::sync::Arc<super::traffic::Traffic>,
) -> VfsResult<(Process, SftpSession, handshake::Extensions)> {
    let mut child = Process(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                VfsError::new(
                    VfsErrorKind::Io,
                    format!("cannot start the system OpenSSH client: {e}"),
                )
            })?,
    );
    let input = ChildStdin::from_std(child.0.stdin.take().expect("piped stdin"))?;
    let output = ChildStdout::from_std(child.0.stdout.take().expect("piped stdout"))?;
    let mut errors = ChildStderr::from_std(child.0.stderr.take().expect("piped stderr"))?;
    // Keep draining after the diagnostic limit. A full stderr pipe would stall the protocol.
    let mut diagnostics = tokio::spawn(async move {
        let mut head = Vec::new();
        let _ = (&mut errors).take(8192).read_to_end(&mut head).await;
        let _ = tokio::io::copy(&mut errors, &mut tokio::io::sink()).await;
        head
    });
    // A rejected host key can close both pipes before russh-sftp wakes its
    // outstanding VERSION request. Report the rejection before the outer deadline.
    let handshake = tokio::select! {
        result = handshake::start(traffic.measure(tokio::io::join(output, input)), timeout) => result,
        output = &mut diagnostics => {
            let head = output.unwrap_or_default();
            return Err(failure(&String::from_utf8_lossy(&head),
                VfsError::new(VfsErrorKind::Transient, "OpenSSH exited during SFTP setup")));
        }
    };
    match handshake {
        Ok((sftp, extensions)) => Ok((child, sftp, extensions)),
        Err(error) => {
            drop(child);
            let head = tokio::time::timeout(Duration::from_millis(300), diagnostics)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            Err(failure(&String::from_utf8_lossy(&head), error))
        }
    }
}

// Do not copy SSH banners, configuration details or proxy output into persistent logs.
fn failure(stderr: &str, fallback: VfsError) -> VfsError {
    use crate::model::event::SshIssue;
    let message = stderr.to_ascii_lowercase();
    if message.contains("host key verification failed")
        || message.contains("host identification has changed")
    {
        VfsError::new(VfsErrorKind::Auth, "OpenSSH rejected the host key. Verify the fingerprint independently and check known_hosts for this host and port").with_issue(SshIssue::HostKey)
    } else if message.contains("permission denied") {
        VfsError::new(VfsErrorKind::Auth, "OpenSSH denied access. Check the remote user, identity file, agent and access policy. Interactive prompts are disabled").with_issue(SshIssue::Authentication)
    } else if message.contains("subsystem request failed") {
        VfsError::unsupported("the SSH server refused its SFTP subsystem")
            .with_issue(SshIssue::Subsystem)
    } else if message.contains("could not resolve") {
        VfsError::new(
            VfsErrorKind::Transient,
            "OpenSSH could not resolve the host. Check your SSH alias, DNS and network connection",
        )
        .with_issue(SshIssue::NameResolution)
    } else if message.contains("connection refused") {
        VfsError::new(
            VfsErrorKind::Transient,
            "SSH connection refused. Check the server port and SSH service",
        )
        .with_issue(SshIssue::Refused)
    } else if message.contains("timed out") {
        VfsError::new(
            VfsErrorKind::Transient,
            "SSH connection timed out. Check network reachability",
        )
        .with_issue(SshIssue::Timeout)
    } else if message.contains("no route to host") || message.contains("network is unreachable") {
        VfsError::new(VfsErrorKind::Transient, "SSH network route unavailable")
            .with_issue(SshIssue::Unreachable)
    } else if message.contains("connection reset") || message.contains("connection closed") {
        VfsError::new(
            VfsErrorKind::Transient,
            "SSH connection closed before setup finished",
        )
        .with_issue(SshIssue::ChannelClosed)
    } else {
        VfsError::new(
            fallback.kind,
            "OpenSSH could not start SFTP. Check host trust and noninteractive access",
        )
        .with_issue(fallback.connection_issue())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::vfs::spec::{parse, RootSpec};

    fn args(raw: &str) -> Vec<String> {
        let RootSpec::Endpoint(spec) = parse(raw) else {
            panic!()
        };
        let mut command = client().unwrap();
        configure(&mut command, &spec, None).unwrap();
        command
            .get_args()
            .map(|s| s.to_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn block_helper_is_opt_in_and_never_takes_a_path_from_the_job() {
        let RootSpec::Endpoint(mut spec) = parse("ssh://alias/folder/$HOME;foo") else {
            panic!()
        };
        assert!(configure(&mut client().unwrap(), &spec, Some("syncdash")).is_err());
        spec.options.push(("blocks".into(), String::new()));
        let mut command = client().unwrap();
        configure(&mut command, &spec, Some("D:/Tools/syncdash.exe")).unwrap();
        let args = command
            .get_args()
            .map(|s| s.to_str().unwrap())
            .collect::<Vec<_>>();
        assert!(args.ends_with(&["--", "alias", "D:/Tools/syncdash.exe", "ssh-blocks"]));
        assert!(!args.iter().any(|s| s.contains("foo") || *s == "-s"));
        assert!(trusted_executable("/opt/bin/syncdash"));
        for arg in [
            "./syncdash",
            "cmd.exe",
            "syncdash;echo",
            "/tmp/../syncdash",
            "D:/%PATH%/syncdash.exe",
            "//server/syncdash",
            "/bin/syncdash --foo",
        ] {
            assert!(!trusted_executable(arg));
        }
    }

    #[test]
    fn endpoint_tracks_alias_changes_without_retaining_private_settings() {
        let value =
            endpoint_digest(b"user me\nport 22\nhostname studio\nidentityfile secret\n").unwrap();
        assert_eq!(
            value,
            endpoint_digest(b"hostname studio\r\nport 22\r\nuser me\r\n").unwrap()
        );
        assert_ne!(
            value,
            endpoint_digest(b"hostname other\nport 22\nuser me").unwrap()
        );
        assert_ne!(
            value,
            endpoint_digest(b"hostname studio\nport 23\nuser me").unwrap()
        );
        assert_ne!(
            value,
            endpoint_digest(b"hostname studio\nport 22\nuser you").unwrap()
        );
        assert!(endpoint_digest(b"hostname studio\nport 22").is_err());
    }

    #[test]
    fn alias_preserves_config_without_passing_remote_paths_to_a_shell() {
        let args = args("ssh://my-cloud/data/a b;echo hi|timeout=45");
        for required in [
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oRemoteCommand=none",
            "-oConnectTimeout=45",
            "-s",
            "-T",
        ] {
            assert!(args.iter().any(|arg| arg == required));
        }
        assert!(args.ends_with(&["--".into(), "my-cloud".into(), "sftp".into()]));
        assert!(!args
            .iter()
            .any(|arg| arg == "-l" || arg == "-p" || arg.contains("echo")));
    }

    #[cfg(windows)]
    #[test]
    fn windows_child_uses_its_own_pipe_handles() {
        let command = client().unwrap();
        let inherited = std::ffi::OsStr::new("c28fc6f98a2c44abbbd89d6a3037d0d9_POSIX_FD_STATE");
        assert!(command
            .get_envs()
            .any(|(name, value)| name.eq_ignore_ascii_case(inherited) && value.is_none()));
    }

    #[test]
    fn explicit_user_and_port_are_separate_arguments() {
        let args = args("ssh://me@[::1]:2022/some/path");
        assert_eq!(
            &args[args.len() - 7..],
            ["-p", "2022", "-l", "me", "--", "::1", "sftp"]
        );
    }

    #[test]
    fn connection_causes_are_stable_and_do_not_expose_server_output() {
        use crate::model::event::SshIssue;
        for (text, expected) in [
            ("Permission denied (publickey).", SshIssue::Authentication),
            ("Host key verification failed.", SshIssue::HostKey),
            ("Could not resolve hostname", SshIssue::NameResolution),
            ("Connection timed out", SshIssue::Timeout),
            ("Network is unreachable", SshIssue::Unreachable),
            ("Connection refused", SshIssue::Refused),
            ("subsystem request failed", SshIssue::Subsystem),
            ("Connection reset by remote", SshIssue::ChannelClosed),
            ("unrecognized message", SshIssue::Protocol),
        ] {
            let error = failure(
                &format!("private-key-path / {text}"),
                VfsError::new(VfsErrorKind::Protocol, "private-key-path"),
            );
            assert_eq!(error.connection_issue(), expected);
            assert!(!error.detail.contains("private-key-path"));
        }
    }

    #[test]
    fn no_remote_diagnostics_leak_into_logs() {
        let e = failure(
            "sensitive\nHost key verification failed.",
            VfsError::unsupported("x"),
        );
        assert_eq!(e.kind, VfsErrorKind::Auth);
        assert!(!e.detail.contains("sensitive"));
    }
}
