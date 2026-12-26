use crate::cli::args::{Cmd, CredCmd};

fn stored_account(phrase: &str) -> Result<String, String> {
    use syncdash::fs::vfs::spec::{parse, RootSpec};
    let RootSpec::Endpoint(spec) = parse(phrase) else {
        return Err("expected a network root with a username".into());
    };
    spec.validate_account()?;
    if spec.scheme == "ssh" {
        return Err(
            "ssh:// uses OpenSSH identities and the local agent. Use sftp:// for a stored password"
                .into(),
        );
    }
    syncdash::fs::vfs::cred::account_for(&spec)
        .ok_or_else(|| "the phrase needs a username to identify the credential owner".into())
}

pub(super) fn execute(command: Cmd) -> std::io::Result<i32> {
    match command {
        Cmd::Cred { cmd } => {
            use syncdash::fs::vfs::cred;
            match cmd {
                CredCmd::Set { phrase, stdin } => {
                    let acc = match stored_account(&phrase) {
                        Ok(account) => account,
                        Err(error) => {
                            eprintln!("{error}");
                            return Ok(2);
                        }
                    };
                    let pw = if stdin {
                        use std::io::Read as _;
                        let mut s = String::new();
                        std::io::stdin().read_to_string(&mut s)?;
                        s
                    } else {
                        rpassword::prompt_password(format!("password for {acc}: "))?
                    };
                    let pw = pw.trim_end_matches(['\r', '\n']);
                    if pw.is_empty() {
                        eprintln!("empty password — nothing stored");
                        return Ok(2);
                    }
                    cred::set_secret(&acc, pw).map_err(std::io::Error::from)?;
                    println!("stored in the OS credential store: {acc}");
                    Ok(0)
                }
                CredCmd::Rm { phrase } => {
                    let acc = match stored_account(&phrase) {
                        Ok(account) => account,
                        Err(error) => {
                            eprintln!("{error}");
                            return Ok(2);
                        }
                    };
                    if cred::delete_secret(&acc).map_err(std::io::Error::from)? {
                        println!("removed: {acc}");
                    } else {
                        println!("no entry stored for {acc}");
                    }
                    Ok(0)
                }
                CredCmd::Ls => {
                    let accounts = cred::list_accounts();
                    if accounts.is_empty() {
                        println!("no stored credentials (add one with: syncdash cred set \"smb://user@host/share\")");
                    }
                    for a in accounts {
                        println!("{a}");
                    }
                    Ok(0)
                }
                CredCmd::Test { phrase } => {
                    let v = syncdash::fs::vfs::open(&phrase).map_err(std::io::Error::from)?;
                    match v.connect() {
                        Ok(()) => {
                            let root = v.stat("").map_err(std::io::Error::from)?;
                            if !root.is_some_and(|meta| {
                                meta.kind == syncdash::fs::vfs::VfsEntryKind::Directory
                            }) {
                                eprintln!(
                                    "connected, but the root is missing or is not a directory: {}",
                                    v.display()
                                );
                                return Ok(1);
                            }
                            println!("connected: {}", v.display());
                            if let Some(info) = v.server_info() {
                                println!("  {info}");
                            }
                            let c = v.caps();
                            println!(
                                "  protocol {}, mtime precision {} ms, up to {} parallel stream(s)",
                                c.protocol, c.mtime_precision_ms, c.max_parallel_streams
                            );
                            if v.resolved_host().is_some() {
                                use syncdash::foundation::fmt::human_bytes;
                                match v.free_space() {
                                    Ok(Some((available, total))) => println!(
                                        "  server space: {} available of {}",
                                        human_bytes(available), human_bytes(total)
                                    ),
                                    Ok(None) => println!(
                                        "  server space unavailable (requires statvfs@openssh.com v2)"
                                    ),
                                    Err(_) => {
                                        eprintln!("  server space check failed. Verify the SSH profile and server access.");
                                        return Ok(1);
                                    }
                                }
                            }
                            Ok(0)
                        }
                        Err(e) => {
                            eprintln!("connect failed: {e}");
                            Ok(1)
                        }
                    }
                }
            }
        }
        _ => unreachable!("credential handler received another command"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_commands_reject_inline_secrets_and_unusable_accounts_before_store_access() {
        assert_eq!(
            stored_account("peer://user@host").unwrap(),
            "peer://user@host:22"
        );
        assert!(!stored_account("sftp://user:CANARY@host/data")
            .unwrap_err()
            .contains("CANARY"));
        assert!(stored_account("ssh://user@host/data")
            .unwrap_err()
            .contains("OpenSSH"));
        assert_eq!(
            stored_account("sftp://user@host/data").unwrap(),
            "sftp://user@host:22"
        );
    }
}
