//! In-process SSH authentication for sftp:// and peer:// roots.
//!
//! This module connects, verifies the host key against `~/.ssh/known_hosts`, and performs
//! authentication. SFTP requests a subsystem; the peer lane executes commands.
//!
//! SSH exec is a shell command string, not argv, so callers still quote for the remote dialect.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use russh::keys::{decode_secret_key, known_hosts, HashAlg, PrivateKey, PrivateKeyWithHashAlg};

use crate::fs::vfs::error::{VfsError, VfsErrorKind, VfsResult};
use crate::fs::vfs::Credentials;

#[derive(Debug)]
pub enum HostCheckError {
    Ssh(russh::Error),
    Unknown { fingerprint: String },
    Changed { fingerprint: String },
}

impl std::fmt::Display for HostCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostCheckError::Ssh(e) => write!(f, "{e}"),
            HostCheckError::Unknown { fingerprint } => write!(f, "unknown host key {fingerprint}"),
            HostCheckError::Changed { fingerprint } => {
                write!(f, "HOST KEY CHANGED to {fingerprint}")
            }
        }
    }
}

impl std::error::Error for HostCheckError {}
impl From<russh::Error> for HostCheckError {
    fn from(e: russh::Error) -> Self {
        HostCheckError::Ssh(e)
    }
}

/// Verifies against the user's own OpenSSH `~/.ssh/known_hosts` — the trust an existing `ssh`
/// setup already built up is reused, not duplicated. Unknown host = refuse with the fingerprint
/// and the remedy; changed key = refuse loudly, never auto-continue.
pub struct HostCheck {
    pub host: String,
    pub port: u16,
}

impl russh::client::Handler for HostCheck {
    type Error = HostCheckError;

    async fn check_server_key(
        &mut self,
        key: &russh::keys::ssh_key::PublicKey,
    ) -> Result<bool, Self::Error> {
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        match known_hosts::check_known_hosts(&self.host, self.port, key) {
            Ok(true) => Ok(true),
            Ok(false) => Err(HostCheckError::Unknown { fingerprint: fp }),
            Err(_) => Err(HostCheckError::Changed { fingerprint: fp }),
        }
    }
}

pub fn map_connect_err(e: HostCheckError, host: &str, display: &str) -> VfsError {
    match e {
        HostCheckError::Changed { fingerprint } => VfsError::new(
            VfsErrorKind::Auth,
            format!(
                "host key for {host} does not match known_hosts (now {fingerprint}). Verify the new fingerprint independently before changing the trusted key"
            ),
        ),
        HostCheckError::Unknown { fingerprint } => VfsError::new(
            VfsErrorKind::Auth,
            format!(
                "{host} is not in ~/.ssh/known_hosts (its key is {fingerprint}) — verify the fingerprint independently and record the trusted key for the configured port, then retry '{display}'"
            ),
        ),
        HostCheckError::Ssh(e) => {
            VfsError::new(VfsErrorKind::Transient, format!("ssh connection to {host} failed: {e}"))
        }
    }
}

/// An authenticated session, plus the rungs of the auth chain that were tried.
///
/// The log is returned rather than logged here because its one good use is the *failure* message:
/// "tried: key ~/.ssh/id_ed25519 (server refused); password (none stored)" tells the reader what to
/// fix, where "authentication failed" does not.
pub struct Session {
    pub handle: russh::client::Handle<HostCheck>,
    pub tried: Vec<String>,
}

impl Session {
    /// How the session was authenticated, for a server-info line.
    pub fn auth_summary(&self) -> String {
        self.tried.last().cloned().unwrap_or_default()
    }
}

/// Connect and authenticate. Keys first, most specific first, password last; every failed rung is
/// named in the final error.
pub async fn connect(
    host: &str,
    port: u16,
    user: &str,
    creds: &Credentials,
    timeout: Duration,
    display: &str,
) -> VfsResult<Session> {
    let config = Arc::new(russh::client::Config {
        keepalive_interval: Some(Duration::from_secs(15)),
        keepalive_max: 3,
        ..Default::default()
    });
    let handler = HostCheck {
        host: host.to_string(),
        port,
    };

    let session = match tokio::time::timeout(
        timeout,
        russh::client::connect(config, (host, port), handler),
    )
    .await
    {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return Err(map_connect_err(e, host, display)),
        Err(_) => {
            return Err(VfsError::new(
                VfsErrorKind::Transient,
                format!("connecting to {host}:{port} timed out after {timeout:?}"),
            ))
        }
    };

    tokio::time::timeout(timeout, authenticate(session, user, host, creds))
        .await
        .map_err(|_| {
            VfsError::new(
                VfsErrorKind::Transient,
                format!("SSH authentication to {host}:{port} timed out after {timeout:?}"),
            )
        })?
}

fn read_identity(path: &std::path::Path, passphrase: Option<&str>) -> Result<PrivateKey, String> {
    use std::io::Read;
    const MAX_KEY_BYTES: u64 = 1024 * 1024;
    // A FIFO can stall authentication indefinitely. Bound the read itself too, since
    // the regular file may change after the metadata check.
    let meta = path.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_KEY_BYTES {
        return Err("expected a regular SSH identity file of at most 1 MiB".into());
    }
    let mut contents = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_KEY_BYTES + 1).read_to_string(&mut contents))
        .map_err(|e| e.to_string())?;
    if contents.len() as u64 > MAX_KEY_BYTES {
        return Err("SSH identity exceeds 1 MiB".into());
    }
    decode_secret_key(&contents, passphrase).map_err(|e| {
        let head = contents.lines().next().unwrap_or_default();
        if head.contains("PuTTY") {
            "export this PuTTY .ppk as an OpenSSH-format key with puttygen".into()
        } else if head.starts_with("ssh-") || head.starts_with("ecdsa-") {
            "this is a public key. Select the private key instead".into()
        } else {
            e.to_string()
        }
    })
}

async fn authenticate(
    mut session: russh::client::Handle<HostCheck>,
    user: &str,
    host: &str,
    creds: &Credentials,
) -> VfsResult<Session> {
    let mut tried: Vec<String> = Vec::new();
    let mut authed = false;

    let mut key_candidates: Vec<(PathBuf, bool)> = Vec::new(); // (path, explicit)
    if let Some(k) = &creds.keyfile {
        key_candidates.push((k.clone(), true));
    } else if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    {
        let ssh = PathBuf::from(home).join(".ssh");
        for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
            let p = ssh.join(name);
            if p.is_file() {
                key_candidates.push((p, false));
            }
        }
    }
    for (path, explicit) in key_candidates {
        match read_identity(&path, creds.passphrase.as_deref()) {
            Ok(key) => {
                let hash = session
                    .best_supported_rsa_hash()
                    .await
                    .ok()
                    .flatten()
                    .flatten();
                let k = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                match session.authenticate_publickey(user, k).await {
                    Ok(r) if r.success() => {
                        authed = true;
                        tried.push(format!("key {} ✓", path.display()));
                        break;
                    }
                    Ok(_) => tried.push(format!("key {} (server refused)", path.display())),
                    Err(e) => tried.push(format!("key {} ({e})", path.display())),
                }
            }
            Err(e) => {
                let line = format!("key {} unreadable: {e}", path.display());
                // A key the user named explicitly failing is a configuration error, not a rung to
                // step past — falling through to password auth would obscure what they got wrong.
                if explicit {
                    return Err(VfsError::new(VfsErrorKind::Auth, line));
                }
                tried.push(line);
            }
        }
    }

    if !authed {
        if let Some(pw) = &creds.password {
            match session.authenticate_password(user, pw.clone()).await {
                Ok(r) if r.success() => {
                    authed = true;
                    tried.push("password ✓".into());
                }
                Ok(_) => tried.push("password (server refused)".into()),
                Err(e) => tried.push(format!("password ({e})")),
            }
        } else {
            tried.push("password (none stored — syncdash cred set can add one)".into());
        }
    }

    if !authed {
        return Err(VfsError::new(
            VfsErrorKind::Auth,
            format!(
                "authentication to {user}@{host} failed; tried: {}",
                tried.join("; ")
            ),
        ));
    }

    Ok(Session {
        handle: session,
        tried,
    })
}
