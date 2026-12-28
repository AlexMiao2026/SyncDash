//! The virtual filesystem a sync root lives on.
//!
//! One `Vfs` instance = one root. Every path is a table rel: '/'-separated, no
//! leading or trailing '/', and `""` names the root itself. Ingress parses non-root values as
//! `RootRelativePath` before the engine walks, prunes, counts exclusions, or drives copy loops;
//! a backend only answers per-directory and per-file primitives.
//!
//! Filesystem entry kinds stay in this layer; table observations translate them into their own
//! closed artifact schema at the scan boundary.
//!
//! Backend contracts:
//! - capabilities are declared by `caps()`, so preflight can reject or report degradation;
//! - `stat` returning `Ok(None)` is a **confirmed** absence; ambiguous protocol
//!   errors resolve to `Transient`;
//! - writes stage into a temp name and land by rename (`WriteStaged`), so an
//!   interruption anywhere leaves either the old file or the new one, never half;
//! - an mtime that fails to stick is reported by `CommitReport`, not treated as a failed copy.

mod absence;
mod partial;
pub use partial::PartialStage;
pub(crate) use partial::OVERLAP;
pub mod error;
pub mod spec;

pub mod cred;
pub mod ftp;
pub mod local;
pub mod sftp;
pub mod smb;

#[cfg(test)]
pub mod conformance;
#[cfg(test)]
pub mod memory;

use crate::model::event::SshDiagnostic;
use std::sync::Arc;
use std::time::Duration;

use crate::foundation::path::EntryName;
use error::{VfsError, VfsErrorKind, VfsResult};
use spec::RootSpec;

pub(crate) fn random_name_token() -> VfsResult<String> {
    crate::foundation::token::random_token_128().map_err(|e| {
        VfsError::new(
            VfsErrorKind::Io,
            format!("could not generate a staged-name token: {e}"),
        )
    })
}

/// The staged temp name a protocol backend writes into: the destination's own directory (so the
/// landing rename stays same-volume) plus `TEMP_PREFIX` and a fresh token. One spelling for every
/// backend, because the filter rules and the debris sweeps recognize files by that prefix.
pub(crate) fn staged_temp_rel(rel: &str) -> VfsResult<String> {
    let (parent, base) = crate::foundation::path::split_parent(rel);
    let token = random_name_token()?;
    // Internal manifests already contain content IDs. Repeating the whole
    // name in a temporary path can exceed Win32 OpenSSH's path limit.
    let base = if parent.split('/').next() == Some(crate::foundation::names::APP_DIR) {
        "meta"
    } else {
        base
    };
    Ok(format!(
        "{parent}{}{base}.{token}",
        crate::foundation::names::TEMP_PREFIX,
    ))
}

/// The private tokio runtime a protocol backend drives its async client from: two worker threads,
/// entered only through `block_on` from engine threads, so the `Vfs` trait stays synchronous.
pub(crate) fn backend_runtime(thread_name: &str) -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_io()
        .enable_time()
        .thread_name(thread_name)
        .build()
        .expect("tokio runtime")
}

/// Run one backend operation under `timeout`. A timeout is connection trouble, i.e. `Transient` —
/// never anything a caller could read as "the file is gone". `endpoint` names the root when the
/// caller has its display spelling to hand.
pub(crate) fn block_with_timeout<F, T>(
    rt: &tokio::runtime::Handle,
    timeout: Duration,
    what: &str,
    endpoint: Option<&str>,
    fut: F,
) -> VfsResult<T>
where
    F: std::future::Future<Output = VfsResult<T>>,
{
    // The timeout future must be BUILT inside the runtime (it grabs the timer at construction),
    // hence the async block rather than a bare block_on(timeout(..)).
    match rt.block_on(async { tokio::time::timeout(timeout, fut).await }) {
        Ok(result) => result,
        Err(_) => Err(VfsError::new(
            VfsErrorKind::Transient,
            match endpoint {
                Some(endpoint) => format!("{what} timed out after {timeout:?} on '{endpoint}'"),
                None => format!("{what} timed out after {timeout:?}"),
            },
        )
        .with_issue(crate::model::event::SshIssue::Timeout)),
    }
}

/// A live probe result. `model::table::ObservedEntry` is the artifact format; `VMeta` is what
/// the filesystem said just now.
#[derive(Clone, Debug)]
pub struct VMeta {
    pub kind: VfsEntryKind,
    pub size: u64,
    pub mtime_ms: i64,
    /// Unix permission bits. None = the backend genuinely has none (says so, rather
    /// than inventing 0o644).
    pub mode: Option<u32>,
    /// Stable file identity (`dev:inode` on unix). Only ever corroborates move
    /// detection; None is normal.
    pub file_id: Option<String>,
    /// Symlink target. None does **not** mean "no target" — it means "fetching it
    /// costs an extra round-trip, call read_link if you care" (FFS's
    /// tryGetAttributesFast Option-semantics).
    pub link: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfsEntryKind {
    File,
    Directory,
    Symlink,
}

#[derive(Clone, Debug)]
pub struct VDirEntry {
    pub name: EntryName,
    pub meta: VMeta,
}

/// Three-valued capability: `Unknown` is honest for "can't tell before connect()"
/// and preflight lists it as such instead of guessing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Yes,
    No,
    Unknown,
}

impl Support {
    pub fn yes(self) -> bool {
        self == Support::Yes
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Support::Yes => "yes",
            Support::No => "no",
            Support::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseSense {
    Sensitive,
    Insensitive,
    /// Declared by configuration, not probed at run time (syncthing's stance).
    Unknown,
}

/// What kind of storage a root sits on.
///
/// A local *path* says nothing about this: `D:\photos` and `\\nas\photos` are both
/// `RootSpec::Local` and both take the local fast path, yet only one of them can have its
/// deletions renamed into a trash store on this machine. Local roots probe it on first use
/// (`local::LocalVfs::volume`); protocol backends know it by construction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Medium {
    FixedDisk,
    RemovableDisk,
    /// Reached over a network — a mounted share, or a protocol backend's own link.
    NetworkShare,
    /// The probe could not tell. Treated as "assume nothing", never as "assume local".
    Unknown,
}

impl Medium {
    pub fn as_str(self) -> &'static str {
        match self {
            Medium::FixedDisk => "fixed disk",
            Medium::RemovableDisk => "removable disk",
            Medium::NetworkShare => "network share",
            Medium::Unknown => "unknown",
        }
    }
}

/// Which naming rules a write to this root is subject to.
///
/// **This is a property of the path layer the write travels through, not of the far machine.**
/// A Windows client writing to a Linux Samba box over a mounted `\\host\share` still gets Win32
/// parsing — `a:b` turns into an alternate-data-stream write on the client side before a single
/// packet leaves — and such a root is a plain `RootSpec::Local`, so it reports the host's rules.
/// The protocol backends bypass that layer entirely and put the name on the wire as spelled, so
/// what governs is the *server's* rules and its OS is not visible from here: smb, sftp and ftp
/// all report `Unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameRules {
    /// Reserved device names; no `< > : " | ? *`; no trailing dot or space.
    Windows,
    /// Anything except `/` and NUL.
    Posix,
    /// Not knowable from here. The engine warns instead of refusing, and says which.
    Unknown,
}

impl NameRules {
    pub fn as_str(self) -> &'static str {
        match self {
            NameRules::Windows => "windows",
            NameRules::Posix => "posix",
            NameRules::Unknown => "unknown",
        }
    }

    /// What a root reached through this process's own path layer is subject to. This is a true
    /// host fact, not a volume capability: Win32 name parsing applies to every path this process
    /// opens, including an SMB share served by Samba.
    pub fn host() -> NameRules {
        match crate::foundation::host::HostOs::CURRENT {
            crate::foundation::host::HostOs::Windows => NameRules::Windows,
            crate::foundation::host::HostOs::MacOs | crate::foundation::host::HostOs::Linux => {
                NameRules::Posix
            }
        }
    }
}

/// What a backend can do. Authoritative only after `connect()` — FTP learns MFMT/MLSD
/// from FEAT, while SFTP probes the hard-link extension used for exclusive staged-file publication.
#[derive(Clone, Debug)]
pub struct VfsCaps {
    pub protocol: &'static str,
    /// Storage granularity of mtimes, in ms. Feeds the compare window:
    /// local NTFS/APFS ≈ 1, FAT = 2000, SFTP = 1000, FTP+MLSD = 1000, FTP LIST-only = 60000.
    pub mtime_precision_ms: u32,
    pub set_mtime: Support,
    pub fsync: Support,
    /// No = the engine clears the destination first (it does anyway; this simply
    /// records whose job the overwrite is).
    pub rename_overwrite: Support,
    /// `WriteStaged::commit_noreplace` atomically publishes a regular file only while its final
    /// name remains absent. Root leases depend on this primitive on both sides of every apply.
    pub exclusive_staged_file_publish: Support,
    /// `rename_noreplace` moves an existing entry in one namespace operation only while the final
    /// name remains absent. `Yes` covers regular files, directories, and symlinks when `symlink`
    /// is also `Yes`; hard-link-plus-unlink is not this primitive.
    pub exclusive_entry_rename: Support,
    /// `make_symlink` atomically creates a link only while its name remains absent.
    pub exclusive_symlink_publish: Support,
    /// Namespace mutations requested with `fsync=true` can make their parent-directory changes
    /// crash-durable. This is distinct from flushing staged file content.
    pub durable_namespace: Support,
    /// Random-access reads (sampled evidence = 3 windows). No → preflight degrades
    /// the evidence tier, out loud.
    pub ranged_read: Support,
    /// A trusted server process can supply whole-file and per-block evidence.
    pub block_proofs: bool,
    /// The server can append a range from a regular file into our existing stage.
    pub copy_blocks: bool,
    /// Random-access writes into the staged file.
    pub write_at: Support,
    pub unix_mode: Support,
    pub symlink: Support,
    pub file_id: Support,
    pub free_space: Support,
    /// Re-reading the staged file before commit (verify_writes' strong form).
    pub read_back: Support,
    /// What kind of storage this root sits on. Local roots measure it; protocol backends
    /// report `NetworkShare` by construction.
    pub medium: Medium,
    /// The central trash store may take this root's deletions.
    ///
    /// False does **not** mean "cannot preserve" — it means "preserving here would copy the
    /// bytes off this root", so the originals are renamed into `<root>/.syncdash/trash/<run>/`
    /// instead. That prevents both network downloads and full cross-volume copies from removable
    /// or secondary disks.
    pub local_trash: bool,
    /// What this root measures about its own case handling. It never decides matching — the job's
    /// `case_sensitive` declaration does that, all the way through planning. Its one consumer is
    /// `guard::case_sensitivity`, which reports the single case where the two disagree on a fact:
    /// a declared-sensitive job against a measured `Insensitive` root.
    pub case_sensitivity: CaseSense,
    /// Naming rules writes to this root must satisfy. Drives the plan-time legality
    /// preflight; `Unknown` downgrades that from a refusal to a visible warning.
    pub name_rules: NameRules,
    /// Ceiling for concurrent streams the backend is comfortable with (pool width,
    /// scan hash width, apply copy width all clamp to it).
    pub max_parallel_streams: usize,
}

/// The metadata a staged write must end up carrying. The backend chooses when to apply what
/// (local sets mtime on the temp file; SFTP sets it after close by path; FTP can
/// only MFMT after rename) — the engine only states intent.
#[derive(Clone, Debug, Default)]
pub struct WriteHint {
    pub mtime_ms: Option<i64>,
    pub mode: Option<u32>,
}

/// What actually happened at commit. The engine may tolerate an mtime failure by recording a
/// correction, but a requested mode is part of the operation's exact result and its failure must
/// fail that operation even when publication itself already succeeded.
#[derive(Debug, Default)]
pub struct CommitReport {
    /// The mtime observed on the final file right after commit, when the backend
    /// can see it cheaply. Feeds the mtime-correction table.
    pub mtime_ondisk_ms: Option<i64>,
    pub mtime_error: Option<VfsError>,
    pub mode_error: Option<VfsError>,
}

/// Read stream: plain `std::io::Read` (feeds blake3 / io::copy unchanged) plus the
/// backend's preferred chunk size — FFS measured these per protocol (SFTP ≈ 480 KiB,
/// FTP ≈ 64 KiB, local 1 MiB) and the engine sizes its buffers accordingly.
pub trait ReadStream: std::io::Read + Send {
    fn block_size(&self) -> usize;
    /// Only transfer readers may skip a prefix authenticated by Apply.
    fn resume_at(&mut self, _offset: u64) -> VfsResult<()> {
        Err(VfsError::unsupported(
            "seeking a partial transfer is unavailable",
        ))
    }
    /// Advance a transfer past bytes independently verified against its block map.
    fn skip_verified(&mut self, _from: u64, _len: u64) -> VfsResult<()> {
        Err(VfsError::unsupported("block skipping is unavailable"))
    }
    /// Most recent byte position adopted after a checkpoint or reconnect.
    fn resume_offset(&self) -> Option<u64> {
        None
    }
    /// Apply must reconcile a source reopened partway through the copy.
    fn resumed(&self) -> bool {
        false
    }
}

/// A staged write: the abstract twin of `fs::staged::Staged`. Data goes to a temp
/// name (based on `foundation::names::TEMP_PREFIX` — never a `~` prefix, some FTP
/// servers silently rewrite those) and only `commit` makes it visible.
///
/// Drop removes an uncommitted temp unless Apply has explicitly retained it
/// under a durable checkpoint. Publication always requires a separate commit.
pub trait WriteStaged: Send {
    /// Opt in only from a copy lane that verifies recovered content before commit.
    fn enable_resume(&mut self) {}
    fn partial_stage(&self) -> VfsResult<PartialStage> {
        Err(VfsError::unsupported(
            "durable transfer staging is unavailable",
        ))
    }
    fn retain_partial(&mut self, _retain: bool) {}
    /// Reject a late reconnect before moving the predecessor out of the way.
    fn check_publish_session(&self) -> VfsResult<()> {
        Ok(())
    }
    /// Before the first attempt to publish, a sealed upload can recover a
    /// changed channel only by proving the private bytes on that channel.
    fn revalidate_publish_session(
        &mut self,
        _verify: &mut dyn FnMut(&dyn WriteStaged) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        Ok(self.check_publish_session()?)
    }
    /// Most recent verified length before replaying unacknowledged writes.
    fn resume_offset(&self) -> Option<u64> {
        None
    }
    /// Even with optional verification off, check a recovered stage before publication.
    fn resumed(&self) -> bool {
        false
    }
    /// Append a proven range from the predecessor. The return value excludes
    /// any suffix sent over the link while reconciling a lost acknowledgment.
    fn copy_from_prior(&mut self, _from: u64, _expected: &[u8]) -> VfsResult<u64> {
        Err(VfsError::unsupported(
            "server-side block reuse is unavailable",
        ))
    }
    fn write(&mut self, buf: &[u8]) -> VfsResult<()>;
    fn block_size(&self) -> usize;
    /// Flush (+fsync when asked and able) and close the data handle. Must precede
    /// commit — Windows renames fail with an open write handle.
    fn seal(&mut self, fsync: bool) -> VfsResult<()>;
    /// Bytes the backend actually holds for the staged file. The engine reconciles
    /// this against its own count (FFS's finalize check — it has caught corrupt
    /// SFTP downloads in the wild).
    fn staged_len(&self) -> VfsResult<u64>;
    /// Re-read the staged content (verify_writes). Only when `caps().read_back` says Yes.
    ///
    /// Read back the private stage without exposing an ambient descendant path.
    fn open_staged_read(&self) -> VfsResult<Box<dyn ReadStream>>;
    /// A block-enabled root can hash the stage on the host that owns its bytes.
    /// Only an unavailable capability permits falling back to streaming readback.
    fn staged_digest(
        &self,
        _size: u64,
        _checkpoint: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> VfsResult<Option<crate::model::digest::Blake3Digest>> {
        Ok(None)
    }
    /// Atomically move the staged file onto the destination. The engine has already
    /// cleared/preserved the old file per plan. Consumes self.
    fn commit(self: Box<Self>) -> VfsResult<CommitReport>;
    /// Atomically publish onto an absent destination, refusing if another writer created it
    /// after compare. Backends that cannot guarantee this must fail closed.
    fn commit_noreplace(self: Box<Self>) -> VfsResult<CommitReport> {
        Err(VfsError::unsupported(
            "exclusive staged-file publication is unavailable on this backend",
        ))
    }
}

type ReconnectNotice = Box<dyn Fn(u64, Option<u64>, SshDiagnostic) + Send + Sync>;

/// One reconnect can be in flight per root. A stop requested during ordinary
/// I/O also prevents the next retry from starting during teardown.
#[derive(Default)]
pub struct ReconnectStop {
    notice: std::sync::OnceLock<ReconnectNotice>,
    wake: tokio::sync::Notify,
    monitored: std::sync::atomic::AtomicBool,
}

impl std::fmt::Debug for ReconnectStop {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.debug_struct("ReconnectStop")
            .field("monitored", &self.monitored())
            .finish()
    }
}

impl ReconnectStop {
    fn report(&self, attempt: usize, delay_ms: Option<u64>, diagnostic: SshDiagnostic) {
        if let Some(notify) = self.notice.get() {
            notify(attempt as u64, delay_ms, diagnostic);
        }
    }

    /// Only a live Apply with a cancellation watcher can wait out a long outage.
    pub(crate) fn monitor(
        &self,
        notify: impl Fn(u64, Option<u64>, SshDiagnostic) + Send + Sync + 'static,
    ) {
        self.notice.get_or_init(|| Box::new(notify));
        self.monitored
            .store(true, std::sync::atomic::Ordering::Release);
    }

    fn monitored(&self) -> bool {
        self.monitored.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn request(&self) {
        self.monitored
            .store(false, std::sync::atomic::Ordering::Release);
        self.wake.notify_one();
    }
}

/// A replacement connection must see the unchanged anchor and claim, and confirm
/// the absence of the owner's release record before it can continue a live lease.
#[derive(Clone, Debug)]
pub struct ReconnectGuard {
    pub stop: Arc<ReconnectStop>,
    pub records: [(String, Vec<u8>); 2],
    pub release: String,
}

pub type StageRecovery<'a> = dyn FnMut(&PartialStage) -> std::io::Result<()> + 'a;

/// A batch never owns more than one such payload per active worker.
pub(crate) const SMALL_TRANSFER: u64 = 64 * 1024;

/// One sync root on some filesystem. All methods take `&self` and must be callable
/// from multiple threads; connection pooling is the backend's own affair.
pub trait Vfs: Send + Sync {
    // -------- identity & capability --------
    fn caps(&self) -> VfsCaps;

    /// An explicitly enabled, read-only remote subscription.
    fn change_journal(&self) -> std::io::Result<crate::fs::watch::journal::Subscription> {
        Err(std::io::Error::other("No remote change journal"))
    }

    /// Paired clients check helper features only on opted-in roots.
    fn check_helper(&self) -> VfsResult<()> {
        if self.caps().block_proofs {
            return Err(VfsError::unsupported(
                "The SSH helper cannot confirm its protocol",
            ));
        }
        Ok(())
    }

    /// Aggregate Apply payload ceiling, in bytes per second.
    fn payload_limit(&self) -> Option<u64> {
        None
    }

    /// Short streams with a full planned digest never need a partial receipt.
    fn open_small_transfer(&self, rel: &str, _size: u64) -> VfsResult<Box<dyn ReadStream>> {
        self.open_transfer_read(rel, true)
    }
    /// Credential-free display string: table headers, plan headers, logs, UI.
    fn display(&self) -> String;
    /// Credential-free canonical identity: hash-cache key, mtime-correction key,
    /// lock ownership. For a local root this is the root string exactly as spelled
    /// (existing caches must keep hitting).
    fn identity(&self) -> String;
    /// Opaque identity when an alias can resolve to a different endpoint between
    /// Compare and Apply. Other roots retain the scanning host in their snapshots.
    fn resolved_host(&self) -> Option<&str> {
        None
    }
    /// Exact private staging names this connection could not unlink on disconnect.
    /// Move holds and retained originals must never appear in this list.
    fn abandoned_stages(&self) -> Vec<String> {
        Vec::new()
    }
    /// A retained local-root capability. Callers may use its display spelling for diagnostics or
    /// OS-level volume classification, but descendant I/O must remain descriptor-relative.
    fn local_root(&self) -> Option<&crate::fs::local_root::LocalRoot> {
        None
    }
    /// One line of server truth for the log ("OpenSSH_9.6, fsync@openssh.com: yes").
    fn server_info(&self) -> Option<String> {
        None
    }

    // -------- session --------
    /// Establish and authenticate. Idempotent; cheap when already connected.
    /// Missing credentials are a hard `Auth` error — never an anonymous fallback.
    fn connect(&self) -> VfsResult<()>;
    /// Installed before the lease heartbeat starts and cleared after release.
    fn set_reconnect_guard(&self, _guard: Option<ReconnectGuard>) {}

    /// A multiplexed backend can verify the exact two records and absence of
    /// the release in one batch. None uses the ordinary ledger reader.
    fn check_lease_proof(&self, _guard: &ReconnectGuard) -> Option<VfsResult<()>> {
        None
    }

    // -------- read side --------
    /// lstat semantics (never follows links). `Ok(None)` = confirmed absent, see
    /// module docs. `rel = ""` probes the root itself.
    fn stat(&self, rel: &str) -> VfsResult<Option<VMeta>>;
    /// Reject a missing path when this transport could silently omit it
    /// from a successful listing. Existing entries still use normal stat.
    fn validate_absent_path(&self, _rel: &str) -> VfsResult<()> {
        Ok(())
    }
    /// One directory level, names + metadata in one round-trip.
    fn read_dir(&self, rel: &str) -> VfsResult<Vec<VDirEntry>>;
    /// Names-only listing for callers that need nothing else (delete-dir residue
    /// sampling). Default delegates; backends with a cheaper primitive override.
    fn read_dir_names(&self, rel: &str) -> VfsResult<Vec<(EntryName, VfsEntryKind)>> {
        Ok(self
            .read_dir(rel)?
            .into_iter()
            .map(|e| (e.name, e.meta.kind))
            .collect())
    }
    /// Verify ordered pages of small files on a cooperating SSH host. Missing
    /// support leaves the ordinary streaming scanner in control.
    fn directory_proofs(
        &self,
        _listings: Vec<crate::model::chunk::directory::Listing>,
        _pages: Vec<crate::model::chunk::directory::Page>,
        _checkpoint: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> VfsResult<Option<Vec<crate::model::chunk::directory::Reply>>> {
        Ok(None)
    }
    /// Evidence is always computed on a fresh handle. An unavailable capability
    /// returns None. A failed or incomplete proof must never imply a missing file.
    fn file_proof(
        &self,
        _rel: &str,
        _size: u64,
        _index: bool,
        _progress: &mut dyn FnMut(u64) -> std::io::Result<()>,
    ) -> VfsResult<Option<crate::model::chunk::FileProof>> {
        Ok(None)
    }
    fn open_read(&self, rel: &str) -> VfsResult<Box<dyn ReadStream>>;
    /// Only the copy lane can reconcile a resumed source against complete content
    /// evidence before publishing. Metadata readers do not have this guarantee.
    /// Multiple read handles require an independent whole-file digest at publication.
    fn open_transfer_read(&self, rel: &str, _verify_full: bool) -> VfsResult<Box<dyn ReadStream>> {
        self.open_read(rel)
    }
    /// Read `len` bytes at `off` (sampled evidence windows). Short only at EOF.
    /// Only when `caps().ranged_read` says Yes.
    fn read_range(&self, rel: &str, off: u64, len: u32) -> VfsResult<Vec<u8>>;
    fn read_link(&self, rel: &str) -> VfsResult<String>;

    // -------- write side --------
    fn mkdir_all(&self, rel: &str) -> VfsResult<()>;
    fn open_write(&self, rel: &str, hint: &WriteHint) -> VfsResult<Box<dyn WriteStaged>>;
    /// A transfer may start a fresh private stage after a lost CREATE reply
    /// only when Apply accounts for the prior name under renewed authority.
    fn open_transfer_write(
        &self,
        rel: &str,
        hint: &WriteHint,
        _before_retry: &mut StageRecovery<'_>,
    ) -> VfsResult<Box<dyn WriteStaged>> {
        self.open_write(rel, hint)
    }
    /// Reopen an existing private stage without creation or truncation.
    fn reopen_write(
        &self,
        _rel: &str,
        _hint: &WriteHint,
        _stage: &PartialStage,
        _offset: u64,
        _overlap: &[u8],
    ) -> VfsResult<Box<dyn WriteStaged>> {
        Err(VfsError::unsupported(
            "durable transfer resume is unavailable",
        ))
    }
    /// Pure rename inside the root. Overwrite behavior is whatever
    /// `caps().rename_overwrite` declares; the engine clears the target first when
    /// it needs the overwrite semantics.
    fn rename(&self, from_rel: &str, to_rel: &str) -> VfsResult<()>;
    /// Rename only while `to_rel` remains absent. The check and rename must be one filesystem
    /// operation; a `stat` followed by replacing `rename` does not satisfy this contract.
    fn rename_noreplace(&self, from_rel: &str, to_rel: &str) -> VfsResult<()> {
        if self.caps().rename_overwrite == Support::No {
            self.rename(from_rel, to_rel)
        } else {
            Err(VfsError::unsupported(
                "atomic no-replace rename is unavailable on this backend",
            ))
        }
    }
    fn remove_file(&self, rel: &str) -> VfsResult<()>;
    /// Empty directories only; `NotEmpty` otherwise (the engine classifies).
    fn remove_dir(&self, rel: &str) -> VfsResult<()>;
    fn set_mtime(&self, rel: &str, mtime_ms: i64) -> VfsResult<()>;
    fn set_mode(&self, rel: &str, mode: u32) -> VfsResult<()>;
    /// Create a symlink at an absent name. Backends advertising
    /// `exclusive_symlink_publish=Yes` must refuse an occupied name atomically.
    fn make_symlink(&self, rel: &str, target: &str) -> VfsResult<()>;

    // -------- root level --------
    /// (free, total) in bytes. `Ok(None)` = honestly unavailable (preflight says so
    /// instead of skipping the space gate silently).
    fn free_space(&self) -> VfsResult<Option<(u64, u64)>>;
}

/// What a backend needs to authenticate. Secrets stay in memory; nothing here is
/// ever serialized.
#[derive(Clone, Default)]
pub struct Credentials {
    pub password: Option<String>,
    pub keyfile: Option<std::path::PathBuf>,
    pub passphrase: Option<String>,
}

/// Route a root phrase to a live backend. Every scheme here is spoken in this process; an
/// unknown one is refused rather than quietly read as a local path.
///
/// Credentials are not a parameter: every backend resolves its own through `cred::credentials_for`
/// at connect time, and that lane never prompts. A prompting shell would have to change the
/// credential owner, not slip a different one past the router.
pub fn open(phrase: &str) -> VfsResult<Arc<dyn Vfs>> {
    let root = spec::parse(phrase);
    if let RootSpec::Endpoint(spec) = &root {
        spec.validate().map_err(VfsError::unsupported)?;
    }
    match root {
        RootSpec::Local(path) => Ok(Arc::new(local::LocalVfs::open(path)?)),
        // Needs a stored credential where `\\host\share` needs none — `smb`'s module doc has
        // the whole trade.
        RootSpec::Endpoint(r) if r.scheme == "smb" => {
            Ok(Arc::new(smb::SmbBackend::new(r)?))
        }
        RootSpec::Endpoint(r) if r.scheme == "sftp" || r.scheme == "ssh" => {
            Ok(Arc::new(sftp::SftpBackend::new(r)))
        }
        RootSpec::Endpoint(r) if r.scheme == "ftp" || r.scheme == "ftps" => {
            Ok(Arc::new(ftp::FtpBackend::new(r)))
        }
        // A peer root is not something this process opens: the far side's own syncdash reads and
        // writes it, and `run::peer` drives that over ssh. Reaching here means a caller took a
        // peer job down the in-process lane, which would sync against the wrong filesystem.
        RootSpec::Endpoint(r) if spec::is_peer_scheme(&r.scheme) => Err(VfsError::new(
            VfsErrorKind::Unsupported,
            format!(
                "{} names a peer root — the syncdash on the far side owns it, so there is no backend to open here (run::peer drives it)",
                r.display()
            ),
        )),
        RootSpec::Endpoint(r) => Err(VfsError::new(
            VfsErrorKind::Unsupported,
            format!("{}:// has no backend (root: {})", r.scheme, r.display()),
        )),
        RootSpec::UnknownScheme { scheme, .. } => Err(VfsError::new(
            VfsErrorKind::Unsupported,
            format!(
                "unknown scheme '{scheme}://' — refusing to treat it as a local path; known schemes: {}",
                spec::KNOWN_SCHEMES.join(", ")
            ),
        )),
    }
}
