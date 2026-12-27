//! SFTP v3 over in-process russh (`sftp://`) or the system OpenSSH client (`ssh://`).
//! Both routes share the scanner, staging, retention and lease operations. The server must
//! advertise hardlink@openssh.com for exclusive staged publication during Apply.
//!
//! Each root shares one primary, multiplexed channel. An opted-in SSH root can
//! open auxiliary channels for file proofs and private copy-data operations.
//! A server space query uses a separate OpenSSH session, never a transfer channel.
//! The reconnect coordinator replaces a failed primary channel once for all
//! callers. Apply alone can resume staged writes. The private two-thread
//! Tokio runtime stays behind the synchronous VFS.

use std::sync::{Arc, Mutex, OnceLock};

use super::error::{VfsError, VfsErrorKind, VfsResult};
use super::spec::EndpointSpec;
use super::VfsEntryKind;
use super::{
    CaseSense, ReadStream, Support, VDirEntry, VMeta, Vfs, VfsCaps, WriteHint, WriteStaged,
};

use channel::Session;
use russh_sftp::protocol::{FileAttributes, StatusCode};

mod blocks;
mod channel;
mod connection;
mod copy_data;
mod handshake;
mod openssh;
mod resume;
mod staged;
mod traffic;

use connection::{Connection, Connector};
use resume::SftpRead;
use staged::SftpStaged;

pub struct SftpBackend {
    connector: Connector,
    conn: OnceLock<Arc<Connection>>,
    abandoned: Arc<Mutex<Vec<String>>>,
    rt: Arc<tokio::runtime::Runtime>,
    connect_gate: Mutex<()>,
}

struct Conn {
    /// Own the SSH handle or private client process until all operations on this root finish.
    _transport: Box<dyn Send + Sync>,
    extensions: handshake::Extensions,
    server_line: String,
    resolved_host: Option<String>,
    sftp: Arc<Session>,
    /// Absolute server-side root ('/'-separated, no trailing '/').
    root_abs: String,
}

impl Drop for SftpBackend {
    fn drop(&mut self) {
        self.connector.traffic.report();
    }
}

impl SftpBackend {
    pub fn new(spec: EndpointSpec) -> SftpBackend {
        let rt = super::backend_runtime("syncdash-sftp");
        SftpBackend {
            connector: Connector {
                spec,
                traffic: Arc::default(),
                // OpenSSH profiles can run proxy commands. Only the local process
                // chooses the file, once for all connections belonging to this root.
                config: std::env::var_os("SYNCDASH_SSH_CONFIG").map(Into::into),
            },
            rt: Arc::new(rt),
            conn: OnceLock::new(),
            abandoned: Arc::default(),
            connect_gate: Mutex::new(()),
        }
    }

    fn conn(&self) -> VfsResult<&Arc<Connection>> {
        self.conn.get().ok_or_else(|| {
            VfsError::new(
                VfsErrorKind::Transient,
                format!(
                    "'{}' is not connected — connect() must run first",
                    self.connector.spec.display()
                ),
            )
        })
    }

    fn abs(&self, rel: &str) -> String {
        let root = &self.conn.get().expect("connected").root_abs;
        if rel.is_empty() {
            root.clone()
        } else {
            format!("{}/{rel}", root.trim_end_matches('/'))
        }
    }

    fn create_stage(
        &self,
        rel: &str,
        hint: &WriteHint,
        mut before_retry: Option<&mut super::StageRecovery<'_>>,
    ) -> VfsResult<Box<dyn WriteStaged>> {
        use russh_sftp::protocol::OpenFlags;
        let conn = self.conn()?;
        if let Some(ms) = hint.mtime_ms {
            seconds(ms)?;
        }
        let mut sftp = conn.session()?;
        let mut attempts = 0;
        let (tmp_rel, tmp_abs, file) = loop {
            let tmp_rel = super::staged_temp_rel(rel)?;
            let tmp_abs = self.abs(&tmp_rel);
            // A restrictive requested mode must never be preceded by a world-readable temp.
            let attrs = FileAttributes {
                permissions: hint.mode.map(|_| 0o600),
                ..attrs_none()
            };
            match self.block(
                &sftp,
                "open staged",
                sftp.api.open_with_flags_and_attributes(
                    &tmp_abs,
                    OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE,
                    attrs,
                ),
            ) {
                Ok(file) => break (tmp_rel, tmp_abs, file),
                Err(error) => {
                    let Some(check) = before_retry.as_mut() else {
                        return Err(error);
                    };
                    sftp = conn.recover(&sftp, error, attempts)?;
                    attempts += 1;
                    // The previous request might have reached the server.
                    // Never write through that name or replay its CREATE.
                    let unconfirmed = super::PartialStage::from_temp(&tmp_rel, None)?;
                    check(&unconfirmed)?;
                    if !Arc::ptr_eq(&sftp, &conn.session()?) {
                        return Err(VfsError::new(
                            VfsErrorKind::Protocol,
                            "SSH reconnected during the stage check. Run Compare again",
                        ));
                    }
                }
            }
        };
        let mut upload = resume::Upload::default();
        if attempts > 0 {
            upload.resumed_at = Some(0);
        }
        let dst_abs = self.abs(rel);
        Ok(Box::new(SftpStaged {
            connection: conn.clone(),
            sftp,
            upload,
            verified_session: Arc::default(),
            copier: None,
            reused: false,
            tmp_rel,
            abandoned: self.abandoned.clone(),
            tmp_abs,
            dst_abs,
            file: Some(file),
            fsync_supported: conn.extensions.fsync.yes(),
            hint: hint.clone(),
            committed: false,
            retain_partial: false,
        }))
    }

    fn space_support(&self) -> Support {
        if self.connector.spec.scheme == "ssh" {
            self.conn
                .get()
                .map_or(Support::Unknown, |c| c.extensions.statvfs)
        } else {
            Support::No
        }
    }

    /// Run one sftp operation with the backend's timeout, translating the protocol's own error
    /// into a `VfsError`.
    fn block<F, T>(&self, session: &Session, what: &str, fut: F) -> VfsResult<T>
    where
        F: std::future::Future<Output = Result<T, russh_sftp::client::error::Error>>,
    {
        session.command(what, Some(&self.connector.spec.display()), fut)
    }

    fn checked_lookup<T>(&self, rel: &str, result: VfsResult<T>) -> VfsResult<T> {
        if !rel.is_empty() && matches!(&result, Err(e) if e.kind == VfsErrorKind::NotFound) {
            self.confirm_absent(rel)?;
        }
        result
    }

    /// Absence is confirmed by [`super::absence::confirm_absent`]; this backend supplies only
    /// its own parent listing. The blocking call and its timeout stay inside the closure, because
    /// a listing that times out must reach the shared rule as an error, not as an empty directory.
    fn confirm_absent(&self, rel: &str) -> VfsResult<()> {
        self.validate_absent_path(rel)?;
        super::absence::confirm_absent(rel, |parent| {
            let p = self.abs(parent);
            self.conn()?
                .read(|sftp| self.block(sftp, "read_dir (absence check)", sftp.api.read_dir(&p)))
                .map(|dir| {
                    dir.into_iter()
                        .map(|entry| entry.file_name().to_owned())
                        .collect()
                })
        })
    }
}

/// An attributes packet that asserts NOTHING. Never use `FileAttributes::default()`
/// for setstat: that crate's Default is `size: Some(0), uid/gid: Some(0),
/// permissions: Some(0o777|DIR), mtime: Some(0)` — sent as-is it TRUNCATES the file
/// to zero and clobbers its owner and mode. Found the hard way: a live apply landed
/// every file at 0 bytes after a "successful" rename.
pub(super) fn attrs_none() -> FileAttributes {
    FileAttributes {
        size: None,
        uid: None,
        user: None,
        gid: None,
        group: None,
        permissions: None,
        atime: None,
        mtime: None,
    }
}

fn meta_of(a: &FileAttributes) -> VfsResult<VMeta> {
    use russh_sftp::protocol::FileType;
    let kind = match a.file_type() {
        FileType::Dir => VfsEntryKind::Directory,
        FileType::Symlink => VfsEntryKind::Symlink,
        FileType::File => VfsEntryKind::File,
        FileType::Other => {
            return Err(VfsError::unsupported(
                "missing or unsupported SFTP file type",
            ))
        }
    };
    let size = match (kind, a.size) {
        (VfsEntryKind::File, None) => {
            return Err(VfsError::new(
                VfsErrorKind::Protocol,
                "SFTP file has no size",
            ))
        }
        (_, size) => size.unwrap_or_default(),
    };
    let seconds = a.mtime.ok_or_else(|| {
        VfsError::new(
            VfsErrorKind::Protocol,
            "SFTP entry has no modification time",
        )
    })?;
    Ok(VMeta {
        kind,
        size,
        mtime_ms: i64::from(seconds) * 1000,
        mode: a.permissions.map(|p| p & 0o7777),
        file_id: None,
        link: None,
    })
}

fn seconds(ms: i64) -> VfsResult<u32> {
    u32::try_from(ms.div_euclid(1000))
        .map_err(|_| VfsError::unsupported("timestamp outside the SFTP v3 range"))
}

pub(super) fn map_sftp_err(what: &str, e: russh_sftp::client::error::Error) -> VfsError {
    use russh_sftp::client::error::Error as E;
    match e {
        E::Status(s) => {
            let kind = match s.status_code {
                StatusCode::NoSuchFile => VfsErrorKind::NotFound, // callers double-check before trusting this
                StatusCode::PermissionDenied => VfsErrorKind::PermissionDenied,
                _ => VfsErrorKind::Protocol,
            };
            VfsError::new(
                kind,
                format!(
                    "{what}: server answered {}: {}",
                    s.status_code, s.error_message
                ),
            )
        }
        E::Timeout => VfsError::new(
            VfsErrorKind::Transient,
            format!("{what}: sftp request timed out"),
        )
        .with_issue(crate::model::event::SshIssue::Timeout),
        other => {
            let issue = match &other {
                E::IO(message) | E::UnexpectedBehavior(message) => resume::transport_issue(message),
                _ => None,
            };
            let detail = format!("{what}: {other}");
            match issue {
                Some(issue) => VfsError::new(VfsErrorKind::Transient, detail).with_issue(issue),
                None => VfsError::new(VfsErrorKind::Protocol, detail),
            }
        }
    }
}

impl Vfs for SftpBackend {
    fn caps(&self) -> VfsCaps {
        // Windows OpenSSH can acknowledge chmod but return the same synthetic
        // permissions for both files. A drive-rooted namespace cannot promise
        // POSIX modes. Neither an SSH alias nor the client OS identifies it.
        let root = self
            .conn
            .get()
            .map_or(self.connector.spec.root.as_str(), |c| &c.root_abs);
        let drive = super::spec::looks_like_drive_path(root.trim_start_matches('/'));
        VfsCaps {
            protocol: "sftp",
            mtime_precision_ms: 1000, // v3 attributes carry whole seconds
            set_mtime: Support::Yes,  // setstat-by-path (write lane)
            fsync: self
                .conn
                .get()
                .map_or(Support::Unknown, |c| c.extensions.fsync),
            rename_overwrite: Support::No, // v3 rename refuses an existing target (relied upon)
            exclusive_staged_file_publish: self
                .conn
                .get()
                .map_or(Support::Unknown, |c| c.extensions.hardlink),
            exclusive_entry_rename: Support::Unknown,
            exclusive_symlink_publish: Support::Unknown,
            durable_namespace: Support::Unknown,
            ranged_read: Support::Yes, // seekable file handles → real sampled evidence
            block_proofs: self.connector.spec.has_flag("blocks"),
            copy_blocks: self.connector.spec.has_flag("blocks")
                && self
                    .conn
                    .get()
                    .is_some_and(|c| c.extensions.copy_data.yes()),
            write_at: Support::No,
            unix_mode: if drive { Support::No } else { Support::Yes },
            symlink: Support::Yes,
            file_id: Support::No,
            free_space: self.space_support(),
            read_back: Support::Yes,
            medium: super::Medium::NetworkShare,
            local_trash: false,
            case_sensitivity: CaseSense::Unknown,
            name_rules: if drive {
                super::NameRules::Windows
            } else {
                super::NameRules::Unknown
            },
            max_parallel_streams: 4,
        }
    }

    fn display(&self) -> String {
        self.connector.spec.display()
    }

    fn identity(&self) -> String {
        let identity = self.connector.spec.identity();
        match self.resolved_host() {
            Some(host) => format!("{identity}|{host}"),
            None => identity,
        }
    }

    fn resolved_host(&self) -> Option<&str> {
        self.conn.get()?.resolved_host.as_deref()
    }

    fn set_reconnect_guard(&self, guard: Option<super::ReconnectGuard>) {
        if let Some(conn) = self.conn.get() {
            conn.set_guard(guard);
        }
    }

    fn check_lease_proof(&self, guard: &super::ReconnectGuard) -> Option<VfsResult<()>> {
        Some(self.conn().and_then(|conn| conn.check_lease(guard)))
    }

    fn abandoned_stages(&self) -> Vec<String> {
        self.abandoned.lock().unwrap().clone()
    }

    fn server_info(&self) -> Option<String> {
        self.conn.get().map(|conn| conn.server_line.clone())
    }

    fn connect(&self) -> VfsResult<()> {
        let _g = self.connect_gate.lock().unwrap();
        if let Some(conn) = self.conn.get() {
            return conn.session().map(drop);
        }
        self.connector
            .spec
            .validate()
            .map_err(VfsError::unsupported)?;
        let conn = Connection::new(self.connector.clone(), self.rt.clone())?;
        if self.connector.spec.has_flag("blocks") {
            blocks::probe(&conn)?;
        }
        let _ = self.conn.set(Arc::new(conn));
        Ok(())
    }

    fn validate_absent_path(&self, rel: &str) -> VfsResult<()> {
        // Windows OpenSSH can report both a successful listing and "not
        // found" for a real entry beyond the Win32 path limit. Neither
        // observation can authorize deletion of the other device's copy.
        let root = self
            .conn
            .get()
            .map_or(self.connector.spec.root.as_str(), |c| &c.root_abs)
            .trim_matches('/');
        const WIN32_LIMIT: usize = 260;
        if root.len() + 1 + rel.len() >= WIN32_LIMIT
            && super::spec::looks_like_drive_path(root)
            && root.encode_utf16().count() + 1 + rel.encode_utf16().count() >= WIN32_LIMIT
        {
            return Err(VfsError::new(
                VfsErrorKind::Protocol,
                format!(
                    "Windows SFTP cannot confirm that '{rel}' is missing. \
                     Shorten the folder or file path on Windows and run Compare again."
                ),
            ));
        }
        Ok(())
    }

    fn stat(&self, rel: &str) -> VfsResult<Option<VMeta>> {
        let conn = self.conn()?;
        let p = self.abs(rel);
        match conn.read(|sftp| self.block(sftp, "stat", sftp.api.symlink_metadata(&p))) {
            Ok(a) => meta_of(&a).map(Some),
            Err(e) if e.kind == VfsErrorKind::NotFound => {
                if rel.is_empty() {
                    return Ok(None); // the root itself missing needs no parent check
                }
                self.confirm_absent(rel)?;
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    fn read_dir(&self, rel: &str) -> VfsResult<Vec<VDirEntry>> {
        let conn = self.conn()?;
        let p = self.abs(rel);
        let dir = self.checked_lookup(
            rel,
            conn.read(|sftp| self.block(sftp, "read_dir", sftp.api.read_dir(&p))),
        )?;
        let mut out = Vec::new();
        for e in dir {
            let name = e.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let name = crate::foundation::path::EntryName::try_from(name).map_err(|e| {
                VfsError::new(
                    VfsErrorKind::Protocol,
                    format!("SFTP server returned an invalid directory entry: {e}"),
                )
            })?;
            out.push(VDirEntry {
                name,
                meta: meta_of(&e.metadata())?,
            });
        }
        Ok(out)
    }

    fn directory_proofs(
        &self,
        listings: Vec<crate::model::chunk::directory::Listing>,
        pages: Vec<crate::model::chunk::directory::Page>,
        checkpoint: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> VfsResult<Option<Vec<crate::model::chunk::directory::Reply>>> {
        blocks::directories::fetch(self.conn()?, listings, pages, checkpoint)
    }

    fn file_proof(
        &self,
        rel: &str,
        size: u64,
        index: bool,
        progress: &mut dyn FnMut(u64) -> std::io::Result<()>,
    ) -> VfsResult<Option<crate::model::chunk::FileProof>> {
        blocks::proof(self.conn()?, rel, size, index, progress, None)
    }

    fn open_read(&self, rel: &str) -> VfsResult<Box<dyn ReadStream>> {
        self.checked_lookup(
            rel,
            SftpRead::open(self.conn()?, self.abs(rel), resume::ReadPurpose::Evidence),
        )
    }

    fn open_transfer_read(&self, rel: &str, verify_full: bool) -> VfsResult<Box<dyn ReadStream>> {
        self.checked_lookup(
            rel,
            SftpRead::open(
                self.conn()?,
                self.abs(rel),
                resume::ReadPurpose::Transfer {
                    parallel: verify_full && self.caps().block_proofs,
                },
            ),
        )
    }

    fn read_range(&self, rel: &str, off: u64, len: u32) -> VfsResult<Vec<u8>> {
        use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
        let conn = self.conn()?;
        let p = self.abs(rel);
        self.checked_lookup(
            rel,
            conn.read(|sftp| {
                self.block(sftp, "read_range", async {
                    let mut f = sftp.api.open(&p).await?;
                    let mut bytes = Vec::with_capacity(len as usize);
                    let read = async {
                        f.seek(std::io::SeekFrom::Start(off)).await?;
                        (&mut f).take(u64::from(len)).read_to_end(&mut bytes).await
                    }
                    .await;
                    let closed = f.shutdown().await;
                    read?;
                    closed?;
                    Ok(bytes)
                })
            }),
        )
    }

    fn read_link(&self, rel: &str) -> VfsResult<String> {
        let conn = self.conn()?;
        let p = self.abs(rel);
        conn.read(|sftp| self.block(sftp, "read_link", sftp.api.read_link(&p)))
    }

    // ---- write side ----

    fn mkdir_all(&self, rel: &str) -> VfsResult<()> {
        let sftp = self.conn()?.session()?;
        let mut prefix = String::new();
        for seg in rel.split('/').filter(|s| !s.is_empty()) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(seg);
            let abs = self.abs(&prefix);
            match self.block(&sftp, "mkdir", sftp.api.create_dir(abs)) {
                Ok(()) => {}
                Err(e) => {
                    // v3 answers a generic Failure for "already exists" — confirm before propagating
                    match self.stat(&prefix)? {
                        Some(m) if m.kind == VfsEntryKind::Directory => {}
                        _ => return Err(e),
                    }
                }
            }
        }
        Ok(())
    }

    fn open_write(&self, rel: &str, hint: &WriteHint) -> VfsResult<Box<dyn WriteStaged>> {
        self.create_stage(rel, hint, None)
    }

    fn open_transfer_write(
        &self,
        rel: &str,
        hint: &WriteHint,
        before_retry: &mut super::StageRecovery<'_>,
    ) -> VfsResult<Box<dyn WriteStaged>> {
        self.create_stage(rel, hint, Some(before_retry))
    }

    fn reopen_write(
        &self,
        rel: &str,
        hint: &WriteHint,
        stage: &super::PartialStage,
        offset: u64,
        overlap: &[u8],
    ) -> VfsResult<Box<dyn WriteStaged>> {
        let conn = self.conn()?;
        if let Some(ms) = hint.mtime_ms {
            seconds(ms)?;
        }
        let tmp_rel = stage.relative(rel, false)?.as_str().to_owned();
        let tmp_abs = self.abs(&tmp_rel);
        let (upload, sftp, file) = resume::Upload::restart(conn, &tmp_abs, offset, overlap)?;
        Ok(Box::new(SftpStaged {
            connection: conn.clone(),
            sftp,
            upload,
            verified_session: Arc::default(),
            copier: None,
            reused: false,
            tmp_rel,
            abandoned: self.abandoned.clone(),
            tmp_abs,
            dst_abs: self.abs(rel),
            file: Some(file),
            fsync_supported: conn.extensions.fsync.yes(),
            hint: hint.clone(),
            committed: false,
            retain_partial: true,
        }))
    }

    fn rename(&self, from_rel: &str, to_rel: &str) -> VfsResult<()> {
        let sftp = self.conn()?.session()?;
        let (f, t) = (self.abs(from_rel), self.abs(to_rel));
        // v3 semantics: refuses an existing target (declared in caps as rename_overwrite: No, and
        // relied upon). It signals that refusal with the same generic Failure it uses for
        // everything else, so — exactly as `remove_dir` below does with a non-empty directory —
        // classify by looking, never by guessing. Callers are entitled to tell "the destination is
        // occupied" apart from "the link broke": the first is an ordinary outcome they recover
        // from by staging elsewhere, the second is not.
        match self.block(&sftp, "rename", sftp.api.rename(f, t)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind == VfsErrorKind::Protocol => match self.stat(to_rel) {
                Ok(Some(_)) => Err(VfsError::new(
                    VfsErrorKind::AlreadyExists,
                    format!("rename target already exists: {to_rel}"),
                )),
                _ => Err(e),
            },
            Err(e) => Err(e),
        }
    }

    fn remove_file(&self, rel: &str) -> VfsResult<()> {
        let sftp = self.conn()?.session()?;
        let p = self.abs(rel);
        self.block(&sftp, "remove_file", sftp.api.remove_file(p))
    }

    fn remove_dir(&self, rel: &str) -> VfsResult<()> {
        let sftp = self.conn()?.session()?;
        let p = self.abs(rel);
        match self.block(&sftp, "remove_dir", sftp.api.remove_dir(p)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind == VfsErrorKind::Protocol => {
                // v3's generic Failure: a non-empty directory is the overwhelmingly
                // common cause — classify by looking, never by guessing
                match self.read_dir_names(rel) {
                    Ok(l) if !l.is_empty() => Err(VfsError::new(
                        VfsErrorKind::NotEmpty,
                        format!("directory not empty: {rel}"),
                    )),
                    _ => Err(e),
                }
            }
            Err(e) => Err(e),
        }
    }

    fn set_mtime(&self, rel: &str, mtime_ms: i64) -> VfsResult<()> {
        let sftp = self.conn()?.session()?;
        let p = self.abs(rel);
        let secs = seconds(mtime_ms)?;
        // setstat by PATH, after any handle is closed — fsetstat corrupts on some
        // servers (Synology; the FFS finding)
        let attrs = FileAttributes {
            mtime: Some(secs),
            atime: Some(secs),
            ..attrs_none()
        };
        self.block(&sftp, "set_mtime", sftp.api.set_metadata(p, attrs))
    }

    fn set_mode(&self, rel: &str, mode: u32) -> VfsResult<()> {
        if self.caps().unix_mode == Support::No {
            return Err(VfsError::unsupported(
                "a Windows drive cannot preserve Unix permissions",
            ));
        }
        let sftp = self.conn()?.session()?;
        let p = self.abs(rel);
        let attrs = FileAttributes {
            permissions: Some(mode),
            ..attrs_none()
        };
        self.block(&sftp, "chmod", sftp.api.set_metadata(p, attrs))
    }

    fn make_symlink(&self, rel: &str, target: &str) -> VfsResult<()> {
        let sftp = self.conn()?.session()?;
        let link = self.abs(rel);
        let t = target.to_string();
        self.block(&sftp, "symlink", sftp.api.symlink(t, link))
    }

    fn free_space(&self) -> VfsResult<Option<(u64, u64)>> {
        if !self.space_support().yes() {
            return Ok(None);
        }
        self.conn()?.available_space().map(Some)
    }
}

async fn open_system(connector: &Connector) -> VfsResult<Conn> {
    let spec = &connector.spec;
    let (client, sftp, extensions, host) = openssh::open(connector).await?;
    connected(spec, client, sftp, extensions, "system OpenSSH", Some(host)).await
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn isolated_ssh(
    spec: EndpointSpec,
    config: &std::path::Path,
) -> VfsResult<Arc<dyn Vfs>> {
    let mut backend = SftpBackend::new(spec);
    backend.connector.config = Some(config.to_owned());
    backend.connect()?;
    Ok(Arc::new(backend))
}

async fn connect_and_open(connector: &Connector) -> VfsResult<Conn> {
    let spec = &connector.spec;
    if spec.scheme == "ssh" {
        return open_system(connector).await;
    }
    let user = spec
        .user
        .as_deref()
        .ok_or_else(|| VfsError::new(VfsErrorKind::Auth, "missing SFTP username"))?;
    let creds = super::cred::credentials_for(spec)?;
    let session = crate::fs::ssh::connect(
        &spec.host,
        spec.port.unwrap_or(22),
        user,
        &creds,
        spec.timeout(),
        &spec.display(),
    )
    .await?;
    let auth = session.auth_summary();
    let channel = session.handle.channel_open_session().await.map_err(|e| {
        VfsError::new(
            VfsErrorKind::Transient,
            format!("cannot open an SSH channel: {e}"),
        )
    })?;
    channel.request_subsystem(true, "sftp").await.map_err(|e| {
        VfsError::new(
            VfsErrorKind::Protocol,
            format!("the server refused the SFTP subsystem: {e}"),
        )
    })?;
    let (sftp, extensions) = handshake::start(channel.into_stream(), spec.timeout()).await?;
    connected(spec, session.handle, sftp, extensions, &auth, None).await
}

async fn connected(
    spec: &EndpointSpec,
    transport: impl Send + Sync + 'static,
    sftp: Session,
    extensions: handshake::Extensions,
    auth: &str,
    resolved_host: Option<String>,
) -> VfsResult<Conn> {
    let root_abs = if spec.root.is_empty() {
        sftp.channel
            .watch(async {
                sftp.api
                    .canonicalize(".")
                    .await
                    .map_err(|e| map_sftp_err("canonicalize home", e))
            })
            .await?
    } else {
        format!("/{}", spec.root)
    };
    let server_line = format!(
        "SFTP v3 via SSH, auth: {auth}, hardlink@openssh.com: {}, fsync@openssh.com: {}, copy-data: {}, block proofs: {}",
        extensions.hardlink.as_str(),
        extensions.fsync.as_str(),
        extensions.copy_data.as_str(),
        if spec.has_flag("blocks") { "verified" } else { "off" }
    );
    Ok(Conn {
        _transport: Box::new(transport),
        extensions,
        server_line,
        resolved_host,
        root_abs,
        sftp: Arc::new(sftp),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::vfs::spec::{parse, RootSpec};

    fn backend(s: &str) -> SftpBackend {
        let RootSpec::Endpoint(r) = parse(s) else {
            panic!()
        };
        SftpBackend::new(r)
    }

    #[test]
    fn reject_incomplete_file_metadata_and_out_of_range_timestamps() {
        let mut file = attrs_none();
        assert!(meta_of(&file).is_err());
        file.permissions = Some(0o100644);
        file.mtime = Some(1);
        assert!(meta_of(&file).is_err());
        file.size = Some(0);
        assert_eq!(meta_of(&file).unwrap().size, 0);
        file.mtime = None;
        assert!(meta_of(&file).is_err());
        assert!(seconds(-1).is_err());
        assert_eq!(seconds(1_999).unwrap(), 1);
        assert!(seconds((i64::from(u32::MAX) + 1) * 1000).is_err());
    }

    #[test]
    fn caps_declare_the_sftp_profile() {
        let b = backend("sftp://ben@host/data");
        let c = b.caps();
        assert_eq!(c.mtime_precision_ms, 1000);
        assert_eq!(c.rename_overwrite, Support::No);
        assert_eq!(c.exclusive_staged_file_publish, Support::Unknown);
        assert_eq!(c.exclusive_entry_rename, Support::Unknown);
        assert_eq!(c.free_space, Support::No);
        assert!(b.free_space().unwrap().is_none());
        assert_eq!(
            backend("ssh://studio/srv/data").caps().free_space,
            Support::Unknown
        );
        assert!(c.ranged_read.yes());
    }

    #[test]
    fn openssh_profile_is_local_and_never_falls_back_to_a_different_config() {
        let mut backend = backend("ssh://cloud/srv/data");
        let connector = &mut backend.connector;
        connector.config = None;
        assert!(!connector
            .system_command()
            .unwrap()
            .get_args()
            .any(|arg| arg == "-F"));

        let profile = std::env::current_exe().unwrap();
        let dir = profile.parent().unwrap();
        connector.config = Some(profile.clone());
        let command = connector.system_command().unwrap();
        assert!(command
            .get_args()
            .eq([std::ffi::OsStr::new("-F"), profile.as_os_str()]));
        for path in [
            dir.to_owned(),
            dir.join("missing ssh profile"),
            "relative-profile".into(),
        ] {
            connector.config = Some(path);
            let e = connector.system_command().unwrap_err();
            assert_eq!(e.kind, VfsErrorKind::Unsupported);
            assert!(!e.detail.contains("missing ssh profile"));
        }
        for option in [
            "config=/tmp/profile",
            "proxycommand=echo",
            "remotecommand=echo",
        ] {
            let RootSpec::Endpoint(spec) = parse(&format!("ssh://cloud/srv/data|{option}")) else {
                panic!()
            };
            assert!(spec.validate().is_err());
        }
    }

    #[test]
    fn an_overlong_windows_path_cannot_authorize_a_delete_after_a_silent_listing_omission() {
        for phrase in ["ssh://cloud/D:/data", "sftp://ben@host/c:/data/"] {
            let backend = backend(phrase);
            let name = "x".repeat(251);
            assert!(backend.validate_absent_path(&name).is_ok());
            assert!(backend.validate_absent_path(&format!("{name}x")).is_err());
            assert!(backend.validate_absent_path(&"中".repeat(251)).is_ok());
            assert!(backend.validate_absent_path(&"🗂".repeat(126)).is_err());
        }
        assert!(backend("ssh://win/srv/data")
            .validate_absent_path(&"z".repeat(260))
            .is_ok());
    }

    #[test]
    fn windows_drive_roots_do_not_claim_to_preserve_unix_permissions() {
        use crate::fs::vfs::NameRules;
        for phrase in ["ssh://cloud/D:/data", "sftp://ben@host/c:/"] {
            let backend = backend(phrase);
            assert_eq!(backend.caps().unix_mode, Support::No);
            assert_eq!(backend.caps().name_rules, NameRules::Windows);
            assert_eq!(
                backend.set_mode("x", 0o755).unwrap_err().kind,
                VfsErrorKind::Unsupported
            );
        }
        for phrase in ["ssh://win/data", "sftp://ben@host/c:other"] {
            let caps = backend(phrase).caps();
            assert_eq!(caps.unix_mode, Support::Yes);
            assert_eq!(caps.name_rules, NameRules::Unknown);
        }
    }

    #[test]
    fn unconnected_backend_reports_transient_not_missing() {
        let b = backend("sftp://ben@host/data");
        let e = b.stat("x").unwrap_err();
        assert_eq!(e.kind, VfsErrorKind::Transient);
    }

    #[test]
    fn write_side_still_needs_a_connection_first() {
        let b = backend("sftp://ben@host/data");
        let e = b.remove_file("x").unwrap_err();
        assert_eq!(
            e.kind,
            VfsErrorKind::Transient,
            "unconnected is a transient state, never a judgment about files"
        );
    }
}
