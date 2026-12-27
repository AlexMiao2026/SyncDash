//! Run the system OpenSSH client against a loopback-only server with disposable keys.
//! Only the disposable key can request SFTP or a block proof in the isolated test root.

mod blocks;
mod checkpoint;

use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId};

use crate::fs::vfs::spec::{parse, RootSpec};
use crate::fs::vfs::{conformance, sftp, Support, Vfs};

struct Server {
    client: russh::keys::PublicKey,
    channel: Option<Channel<Msg>>,
    proof_root: PathBuf,
}

impl server::Handler for Server {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: &russh::keys::PublicKey,
    ) -> Result<Auth, Self::Error> {
        Ok(
            if user == "fixture" && key.key_data() == self.client.key_data() {
                Auth::Accept
            } else {
                Auth::reject()
            },
        )
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        id: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if command != b"syncdash ssh-blocks" {
            return session.channel_failure(id);
        }
        session.channel_success(id)?;
        tokio::spawn(blocks::answer(
            self.proof_root.clone(),
            self.channel.take().unwrap(),
            session.handle(),
            id,
        ));
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        assert_eq!(name, "sftp");
        let mut stream = self.channel.take().unwrap().into_stream();
        // Make a leaked client-side handle count observable in one short run.
        // Only this fixture's SFTP subprocess inherits the descriptor limit.
        let mut child = tokio::process::Command::new("/bin/sh")
            .args(["-c", "ulimit -n 64 && exec /usr/libexec/sftp-server"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut pipes = tokio::io::join(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        session.channel_success(id)?;
        tokio::spawn(async move {
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut pipes).await;
            let _ = child.kill().await;
        });
        Ok(())
    }
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        if self.0.canonicalize().unwrap().parent() == Some(parent.as_path()) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

fn generate_key(path: &Path) {
    assert!(Command::new("/usr/bin/ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(path)
        .status()
        .unwrap()
        .success());
}

#[test]
#[ignore = "isolated macOS OpenSSH and SFTP subprocesses on loopback"]
fn openssh_loopback() {
    let base = std::env::temp_dir().join(format!(
        "syncdash-ssh-{}",
        crate::fs::vfs::random_name_token().unwrap()
    ));
    fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
    let _cleanup = Scratch(base.clone());
    let host = base.join("host");
    let client = base.join("client");
    let config = base.join("config");
    let known = base.join("known_hosts");
    generate_key(&host);
    generate_key(&client);
    let public = russh::keys::load_public_key(client.with_extension("pub")).unwrap();
    let server_config = Arc::new(server::Config {
        keys: vec![russh::keys::load_secret_key(&host, None).unwrap()],
        ..Default::default()
    });
    let runtime = crate::fs::vfs::backend_runtime("fixture-ssh");
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    // Only the last accepted socket is interrupted. Keep the listener alive so
    // recovery has to open and authenticate a different OpenSSH connection.
    let latest = Arc::new(std::sync::Mutex::new(None::<std::net::TcpStream>));
    let accepted = latest.clone();
    let disconnect = move || {
        latest
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .shutdown(std::net::Shutdown::Both)
            .unwrap()
    };
    let rejects = Arc::new(AtomicUsize::new(0));
    let remaining = rejects.clone();
    let proof_root = base.join("block peer");
    let server_root = proof_root.clone();
    runtime.spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            // Close exactly the selected handshakes before any SSH negotiation.
            if remaining
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
                .is_ok()
            {
                continue;
            }
            let socket = socket.into_std().unwrap();
            *accepted.lock().unwrap() = Some(socket.try_clone().unwrap());
            let socket = tokio::net::TcpStream::from_std(socket).unwrap();
            let handler = Server {
                client: public.clone(),
                proof_root: server_root.clone(),
                channel: None,
            };
            let server_config = server_config.clone();
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(server_config, socket, handler).await {
                    let _ = session.await;
                }
            });
        }
    });
    fs::write(&config, format!(
        "Host cloud-test alternate\n HostName 127.0.0.1\n HostKeyAlias fixture-key\n Port {port}\n User fixture\n RemoteCommand /bin/false\n RequestTTY force\n IdentityAgent none\n IdentitiesOnly yes\n IdentityFile \"{}\"\n UserKnownHostsFile \"{}\"\n GlobalKnownHostsFile none\n",
        client.display(), known.display()
    )).unwrap();
    let open_alias = |alias: &str, path: &Path| {
        let RootSpec::Endpoint(spec) = parse(&format!("ssh://{alias}{}|timeout=6", path.display()))
        else {
            panic!()
        };
        sftp::isolated_ssh(spec, &config)
    };
    let open = |path: &Path| open_alias("cloud-test", path);
    let denied = open(&base).err().unwrap();
    assert_eq!(
        denied.kind,
        crate::fs::vfs::error::VfsErrorKind::Auth,
        "{denied}"
    );
    assert!(!known.exists());
    let wrong_host = format!(
        "fixture-key {}",
        fs::read_to_string(client.with_extension("pub")).unwrap()
    );
    fs::write(&known, &wrong_host).unwrap();
    let changed = open(&base).err().unwrap();
    assert_eq!(changed.kind, crate::fs::vfs::error::VfsErrorKind::Auth);
    assert_eq!(fs::read_to_string(&known).unwrap(), wrong_host);
    fs::write(
        &known,
        format!(
            "fixture-key {}",
            fs::read_to_string(host.with_extension("pub")).unwrap()
        ),
    )
    .unwrap();
    let mut n = 0;
    let mut fresh = || -> Arc<dyn Vfs> {
        n += 1;
        let path = base.join(format!("remote folder {n}"));
        fs::create_dir(&path).unwrap();
        let root = open(&path).unwrap();
        assert!(root.read_dir("").unwrap().is_empty());
        assert_eq!(root.caps().exclusive_staged_file_publish, Support::Yes);
        assert_eq!(root.caps().fsync, Support::Yes);
        root
    };
    conformance::run_all(&mut fresh);
    let local = base.join("local");
    fs::create_dir(&local).unwrap();
    let source = crate::run::roots::resolve_root(local.to_str().unwrap()).unwrap();
    super::run_pipeline_smoke("OpenSSH", &source, &fresh(), Some(base.join("trash")));
    let cloud = fresh();
    let parent = open_alias("alternate", &base).unwrap();
    assert!(crate::run::roots::check_resolved_pair(parent.as_ref(), cloud.as_ref()).is_err());
    drop(parent);
    let (available, total) = cloud.free_space().unwrap().expect("OpenSSH statvfs v2");
    assert!(total > 0 && available <= total);
    let mut private = cloud
        .open_write(
            "private",
            &crate::fs::vfs::WriteHint {
                mode: Some(0o640),
                ..Default::default()
            },
        )
        .unwrap();
    private.write(b"private").unwrap();
    assert_eq!(cloud.read_dir("").unwrap()[0].meta.mode, Some(0o600));
    private.seal(true).unwrap();
    private.commit_noreplace().unwrap();
    assert_eq!(cloud.stat("private").unwrap().unwrap().mode, Some(0o640));
    for _ in 0..40 {
        // Both partial readers and range reads must return their negotiated slots.
        let mut byte = [0];
        std::io::Read::read_exact(&mut cloud.open_read("private").unwrap(), &mut byte).unwrap();
        assert_eq!(&byte, b"p");
        assert_eq!(cloud.read_range("private", 1, 3).unwrap(), b"riv");
    }
    cloud.remove_file("private").unwrap();
    let sync_dir = base.join("sync");
    fs::create_dir(&sync_dir).unwrap();
    let local = crate::run::roots::resolve_root(sync_dir.to_str().unwrap()).unwrap();
    let job = crate::job::Job {
        mode: "sync".into(),
        archive: Some(base.join("paired.jsonl")),
        fsync: true,
        parallel: Some(3),
        ..super::bare_job()
    };
    let uploaded = vec![0xa5; 5 * 1024 * 1024];
    fs::write(sync_dir.join("photo.raw"), &uploaded).unwrap();
    super::corpus::write_bytes(&cloud, "notes 1.txt", b"server", 1_767_225_600_000);
    let (plan, result, log) = super::try_cycle(&job, &local, &cloud);
    assert_eq!((result.errors, result.done), (0, 2), "{log} {:?}", plan.ops);
    assert_eq!(fs::read(sync_dir.join("notes 1.txt")).unwrap(), b"server");
    assert_eq!(
        cloud
            .read_range("photo.raw", 0, uploaded.len() as u32)
            .unwrap(),
        uploaded
    );
    let (_, ctx) = super::watched();
    let next = crate::run::local::compare_resolved(&job, &local, &cloud, &ctx).unwrap();
    assert!(next.plan.ops.is_empty(), "{:?}", next.plan.ops);
    assert_eq!(
        Some(next.plan.header.target_host.as_str()),
        cloud.resolved_host()
    );
    // Changing an alias cannot authorize a space check on a different host.
    // The original session must remain readable without reconnecting.
    let original_config = fs::read_to_string(&config).unwrap();
    fs::write(&config, original_config.replace("127.0.0.1", "localhost")).unwrap();
    let error = cloud.free_space().unwrap_err();
    assert!(error.detail.contains("endpoint"), "{error}");
    let blocked = crate::run::local::preflight_resolved(&job, &plan, &plan.ops, &local, &cloud);
    assert!(
        blocked
            .blockers
            .iter()
            .any(|message| message.contains("SSH free space")),
        "{blocked:?}"
    );
    assert!(cloud.stat("photo.raw").unwrap().is_some());
    fs::write(&config, &original_config).unwrap();
    let mut stale = plan;
    stale.header.target_host = "previous-ssh-destination".into();
    let refused = crate::run::local::preflight_resolved(&job, &stale, &stale.ops, &local, &cloud);
    assert!(refused
        .blockers
        .iter()
        .any(|reason| reason.contains("SSH host")));

    blocks::exercise(&base, &proof_root, &config);

    let outage = {
        let interrupt = disconnect.clone();
        let rejects = rejects.clone();
        move || {
            // Exhaust the old four-attempt budget during a resumed Apply.
            rejects.store(4, Ordering::Release);
            interrupt();
        }
    };
    checkpoint::exercise(&base, &open, Arc::new(outage));
    assert_eq!(rejects.load(Ordering::Acquire), 0);
    exercise_reconnect(&base, &open, &disconnect);

    let cancelled = open(&base).unwrap();
    let stop = Arc::new(crate::fs::vfs::ReconnectStop::default());
    cancelled.set_reconnect_guard(Some(crate::fs::vfs::ReconnectGuard {
        stop: stop.clone(),
        records: Default::default(),
        release: String::new(),
    }));
    disconnect();
    stop.request();
    let error = cancelled.stat("sync").unwrap_err();
    assert!(error.detail.contains("Apply stopped"), "{error}");

    // A new connection to a different endpoint must not authorize a read or a write.
    let isolated = open(&base).unwrap();
    fs::write(&config, original_config.replace("127.0.0.1", "localhost")).unwrap();
    disconnect();
    let error = isolated.stat("sync").unwrap_err();
    assert!(error.detail.contains("endpoint"), "{error}");
    fs::write(&config, original_config).unwrap();

    // An interrupted upload must never become a published file or a confirmed absence.
    let mut staged = cloud.open_write("partial", &Default::default()).unwrap();
    staged.write(b"unfinished").unwrap();
    drop(runtime);
    assert!(staged.commit_noreplace().is_err());
    assert!(cloud.stat("photo.raw").is_err());
    let RootSpec::Endpoint(remote) = parse(&cloud.display()) else {
        panic!()
    };
    assert!(!Path::new("/").join(remote.root).join("partial").exists());
}

fn exercise_reconnect(
    base: &Path,
    open: &impl Fn(&Path) -> crate::fs::vfs::error::VfsResult<Arc<dyn Vfs>>,
    disconnect: &impl Fn(),
) {
    use std::io::Read;
    let root = base.join("reconnect");
    fs::create_dir(&root).unwrap();
    let remote = open(&root).unwrap();
    let mut guard = crate::fs::lock::RootLock::acquire_vfs(&remote).unwrap();
    let payload = (0..5 * 1024 * 1024)
        .map(|n| (n % 251) as u8)
        .collect::<Vec<_>>();
    let mut upload = remote
        .open_write("resume.bin", &Default::default())
        .unwrap();
    upload.enable_resume();
    upload.write(&payload[..4 * 1024 * 1024]).unwrap();
    disconnect();
    upload.write(&payload[4 * 1024 * 1024..]).unwrap();
    upload.seal(true).unwrap();
    assert!(upload.resumed());
    assert!(!root.join("resume.bin").exists());
    let mut check = vec![0; 321_123];
    let mut readback = upload.open_staged_read().unwrap();
    readback.read_exact(&mut check).unwrap();
    disconnect();
    readback.read_to_end(&mut check).unwrap();
    assert!(readback.resumed());
    drop(readback);
    assert_eq!(check, payload);
    upload.commit_noreplace().unwrap();
    let mut source = remote.open_transfer_read("resume.bin", false).unwrap();
    let mut bytes = vec![0; 123_457];
    source.read_exact(&mut bytes).unwrap();
    disconnect();
    source.read_to_end(&mut bytes).unwrap();
    assert!(source.resumed());
    assert_eq!(bytes, payload);
    let mut late = remote.open_write("late.bin", &Default::default()).unwrap();
    late.enable_resume();
    late.write(b"sealed").unwrap();
    late.seal(false).unwrap();
    let mut check_sealed = |stage: &dyn crate::fs::vfs::WriteStaged| -> std::io::Result<()> {
        let mut bytes = Vec::new();
        stage.open_staged_read()?.read_to_end(&mut bytes)?;
        if bytes != b"sealed" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "changed stage",
            ));
        }
        Ok(())
    };
    let verified = |name| {
        let mut stage = remote.open_write(name, &Default::default()).unwrap();
        stage.enable_resume();
        stage.write(b"sealed").unwrap();
        stage.seal(true).unwrap();
        check_sealed(stage.as_ref()).unwrap();
        stage
    };
    let mut intact = verified("intact.bin");
    let mut replaced = verified("replaced.bin");
    let private = replaced
        .partial_stage()
        .unwrap()
        .relative("replaced.bin", false)
        .unwrap();
    let path = root.join(private.as_str());
    intact
        .revalidate_publish_session(&mut |_| panic!("unchanged session"))
        .unwrap();
    disconnect();
    fs::write(&path, b"edited").unwrap();
    assert!(guard.verify_lease_identity());
    assert!(intact.check_publish_session().is_err());
    intact
        .revalidate_publish_session(&mut check_sealed)
        .unwrap();
    intact.commit_noreplace().unwrap();
    assert_eq!(fs::read(root.join("intact.bin")).unwrap(), b"sealed");
    assert!(replaced
        .revalidate_publish_session(&mut check_sealed)
        .is_err());
    assert!(replaced.commit_noreplace().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"edited");
    assert!(!root.join("replaced.bin").exists());
    assert!(late.check_publish_session().is_err());
    assert!(late.revalidate_publish_session(&mut |_| Ok(())).is_err());
    assert!(late.commit_noreplace().is_err());
    assert!(!root.join("late.bin").exists());

    // Lose the original channel before the server can create the next stage.
    disconnect();
    let mut checked = false;
    let mut fresh = remote
        .open_transfer_write("fresh.bin", &Default::default(), &mut |stage| {
            assert!(remote
                .stat(stage.relative("fresh.bin", false)?.as_str())?
                .is_none());
            assert!(guard.verify_lease_identity());
            checked = true;
            Ok(())
        })
        .unwrap();
    assert!(checked);
    fresh.enable_resume();
    fresh.write(b"sealed").unwrap();
    fresh.seal(true).unwrap();
    assert!(fresh.resumed());
    assert!(fresh.check_publish_session().is_err());
    check_sealed(fresh.as_ref()).unwrap();
    fresh.commit_noreplace().unwrap();
    assert_eq!(fs::read(root.join("fresh.bin")).unwrap(), b"sealed");
    assert!(!guard.lease_lost());
    guard.finish().unwrap();

    // Reopening a changed source would mix unrelated versions.
    let mut changed = remote.open_transfer_read("resume.bin", false).unwrap();
    changed.read_exact(&mut [0; 17]).unwrap();
    disconnect();
    fs::write(root.join("resume.bin"), b"changed").unwrap();
    assert!(changed.read_to_end(&mut Vec::new()).is_err());

    // A failed ownership check is never evidence that an unrelated file vanished.
    for name in ["anchor", "claim"] {
        fs::write(root.join(name), name).unwrap();
    }
    remote.set_reconnect_guard(Some(crate::fs::vfs::ReconnectGuard {
        stop: Arc::default(),
        records: ["anchor", "claim"].map(|name| (name.to_owned(), name.as_bytes().to_vec())),
        release: "released".into(),
    }));
    fs::remove_file(root.join("claim")).unwrap();
    disconnect();
    for _ in 0..2 {
        assert_eq!(
            remote.stat("resume.bin").unwrap_err().kind,
            crate::fs::vfs::error::VfsErrorKind::Protocol
        );
    }
}
