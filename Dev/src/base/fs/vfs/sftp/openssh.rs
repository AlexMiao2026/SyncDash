//! OpenSSH owns configuration, agent access, host trust and the jump route for ssh://.
//! Only the fixed SFTP subsystem goes on the command line. Paths travel inside SFTP.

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
    Ok(command)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn client() -> VfsResult<Command> {
    Ok(Command::new("/usr/bin/ssh"))
}

fn configure(command: &mut Command, spec: &EndpointSpec) -> VfsResult<()> {
    spec.validate().map_err(VfsError::unsupported)?;
    command
        .args([
            "-T",
            "-s",
            "-a",
            "-x",
            "-S",
            "none",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            "-oClearAllForwardings=yes",
            "-oPermitLocalCommand=no",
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
    command.arg("--").arg(&spec.host).arg("sftp");
    Ok(())
}

pub(super) async fn open(
    spec: &EndpointSpec,
    mut command: Command,
) -> VfsResult<(Process, SftpSession, handshake::Extensions, String)> {
    configure(&mut command, spec)?;
    let endpoint = resolved_endpoint(&command).await?;
    let (process, session, extensions) = start(command, spec.timeout()).await?;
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
        result = handshake::start(tokio::io::join(output, input), timeout) => result,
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
    let message = stderr.to_ascii_lowercase();
    if message.contains("host key verification failed")
        || message.contains("host identification has changed")
    {
        VfsError::new(VfsErrorKind::Auth, "OpenSSH rejected the host key. Verify the fingerprint independently and check known_hosts for this host and port")
    } else if message.contains("permission denied") {
        VfsError::new(VfsErrorKind::Auth, "OpenSSH denied access. Check the remote user, identity file, agent and access policy. Interactive prompts are disabled")
    } else if message.contains("subsystem request failed") {
        VfsError::unsupported("the SSH server refused its SFTP subsystem")
    } else if message.contains("could not resolve") {
        VfsError::new(
            VfsErrorKind::Transient,
            "OpenSSH could not resolve the host. Check your SSH alias, DNS and network connection",
        )
    } else if message.contains("connection refused")
        || message.contains("timed out")
        || message.contains("no route to host")
        || message.contains("network is unreachable")
        || message.contains("connection reset")
        || message.contains("connection closed")
    {
        VfsError::new(
            VfsErrorKind::Transient,
            "OpenSSH could not reach the server. Check its network, port and SSH service",
        )
    } else {
        VfsError::new(fallback.kind, format!("OpenSSH could not start SFTP. Check host trust and noninteractive access ({fallback})"))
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
        configure(&mut command, &spec).unwrap();
        command
            .get_args()
            .map(|s| s.to_str().unwrap().to_owned())
            .collect()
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

    #[test]
    fn explicit_user_and_port_are_separate_arguments() {
        let args = args("ssh://me@[::1]:2022/some/path");
        assert_eq!(
            &args[args.len() - 7..],
            ["-p", "2022", "-l", "me", "--", "::1", "sftp"]
        );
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
