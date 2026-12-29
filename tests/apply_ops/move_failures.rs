use super::*;

struct RenameDrift(RouteFixture);

impl syncdash::fs::vfs::Vfs for RenameDrift {
    fn rename(&self, from_rel: &str, to_rel: &str) -> VfsResult<()> {
        if from_rel == "old.txt" && to_rel == "new.txt" {
            std::fs::write(
                self.local_root().unwrap().display_path().join(to_rel),
                b"raced occupant",
            )?;
            return Err(VfsError::new(
                VfsErrorKind::Io,
                "forced rename fallback after destination drift",
            ));
        }
        self.0.rename(from_rel, to_rel)
    }
    fn rename_noreplace(&self, from_rel: &str, to_rel: &str) -> VfsResult<()> {
        if syncdash::fs::staged::is_temp_rel(from_rel) && to_rel == "new.txt" {
            std::fs::write(
                self.local_root().unwrap().display_path().join(to_rel),
                b"raced occupant",
            )?;
        }
        self.0.rename_noreplace(from_rel, to_rel)
    }
    forward_vfs!(0;
        caps, display, identity, local_root, connect, stat, read_dir, open_read, read_range,
        read_link, mkdir_all, open_write, remove_file, remove_dir, set_mtime, set_mode,
        make_symlink, free_space,
    );
}

#[derive(Clone, Copy)]
enum MoveFault {
    ReplaceOriginalDuringCopy,
    TruncateCopyStream,
    RefuseHoldCleanup,
    DriftAfterClaim,
    DriftDuringSameVolumePublish,
    /// Only the Unix mode-preservation test needs a fault-free cross-device fallback.
    #[cfg(unix)]
    CrossDeviceOnly,
}

struct FaultMoveVfs {
    inner: RouteFixture,
    root: PathBuf,
    fault: MoveFault,
    hold_opens: std::sync::atomic::AtomicUsize,
}

impl FaultMoveVfs {
    fn new(root: PathBuf, fault: MoveFault) -> FaultMoveVfs {
        FaultMoveVfs {
            inner: RouteFixture(
                syncdash::fs::vfs::local::LocalVfs::open(root.clone()).unwrap(),
                Medium::FixedDisk,
                true,
            ),
            root,
            fault,
            hold_opens: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

struct FaultRead {
    inner: Box<dyn ReadStream>,
    replacement_root: Option<PathBuf>,
    remaining: Option<u64>,
    fired: bool,
}

impl std::io::Read for FaultRead {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == Some(0) {
            return Ok(0);
        }
        let width = self.remaining.map_or(buf.len(), |remaining| {
            remaining.min(buf.len() as u64) as usize
        });
        let n = std::io::Read::read(&mut self.inner, &mut buf[..width])?;
        if let Some(remaining) = &mut self.remaining {
            *remaining = remaining.saturating_sub(n as u64);
        }
        if n == 0 && !self.fired {
            self.fired = true;
            if let Some(root) = &self.replacement_root {
                std::fs::write(root.join("old.txt"), b"replacement writer")?;
            }
        }
        Ok(n)
    }
}

impl ReadStream for FaultRead {
    fn block_size(&self) -> usize {
        self.inner.block_size()
    }
}

impl syncdash::fs::vfs::Vfs for FaultMoveVfs {
    fn open_read(&self, rel: &str) -> VfsResult<Box<dyn ReadStream>> {
        let inner = self.inner.open_read(rel)?;
        if !syncdash::fs::staged::is_temp_rel(rel) {
            return Ok(inner);
        }
        let call = self
            .hold_opens
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if call != 1 {
            return Ok(inner); // first open verifies evidence; second is the fallback copy
        }
        match self.fault {
            MoveFault::ReplaceOriginalDuringCopy => Ok(Box::new(FaultRead {
                inner,
                replacement_root: Some(self.root.clone()),
                remaining: None,
                fired: false,
            })),
            MoveFault::TruncateCopyStream => Ok(Box::new(FaultRead {
                inner,
                replacement_root: None,
                remaining: Some(4),
                fired: false,
            })),
            _ => Ok(inner),
        }
    }
    fn rename_noreplace(&self, from_rel: &str, to_rel: &str) -> VfsResult<()> {
        if syncdash::fs::staged::is_temp_rel(from_rel)
            && to_rel == "new.txt"
            && !matches!(self.fault, MoveFault::DriftDuringSameVolumePublish)
        {
            return Err(VfsError::new(
                VfsErrorKind::CrossDevice,
                "injected cross-volume move",
            ));
        }
        let result = self.inner.rename_noreplace(from_rel, to_rel);
        if result.is_ok()
            && from_rel == "old.txt"
            && syncdash::fs::staged::is_temp_rel(to_rel)
            && matches!(self.fault, MoveFault::DriftAfterClaim)
        {
            std::fs::write(self.root.join(to_rel), b"external drift")?;
        }
        if result.is_ok()
            && syncdash::fs::staged::is_temp_rel(from_rel)
            && to_rel == "new.txt"
            && matches!(self.fault, MoveFault::DriftDuringSameVolumePublish)
        {
            std::fs::write(self.root.join(to_rel), b"publish-window drift")?;
        }
        result
    }
    fn remove_file(&self, rel: &str) -> VfsResult<()> {
        if syncdash::fs::staged::is_temp_rel(rel)
            && matches!(self.fault, MoveFault::RefuseHoldCleanup)
        {
            return Err(VfsError::new(
                VfsErrorKind::PermissionDenied,
                "injected move-hold cleanup refusal",
            ));
        }
        self.inner.remove_file(rel)
    }
    forward_vfs!(inner;
        caps, display, identity, local_root, connect, stat, read_dir, read_range, read_link,
        mkdir_all, open_write, rename, remove_dir, set_mtime, set_mode, make_symlink, free_space,
    );
}

#[test]
fn move_fallback_rechecks_destination_before_staging_a_copy() {
    let base = tmproot("move-fallback-drift");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("old.txt"), b"planned source").unwrap();
    let source: Arc<dyn syncdash::fs::vfs::Vfs> =
        Arc::new(syncdash::fs::vfs::local::LocalVfs::open(s).unwrap());
    let target: Arc<dyn syncdash::fs::vfs::Vfs> = Arc::new(RenameDrift(RouteFixture(
        syncdash::fs::vfs::local::LocalVfs::open(t.clone()).unwrap(),
        Medium::FixedDisk,
        true,
    )));
    let moving = move_op("new.txt", "old.txt", b"planned source");

    let out = apply::apply_vfs(
        &[moving],
        &source,
        &target,
        &opts(base.join("trash")),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(std::fs::read(t.join("old.txt")).unwrap(), b"planned source");
    assert_eq!(std::fs::read(t.join("new.txt")).unwrap(), b"raced occupant");
    let _ = std::fs::remove_dir_all(&base);
}

fn run_fault_move(
    base: &std::path::Path,
    fault: MoveFault,
    moving: Op,
) -> syncdash::obs::progress::ApplyOutcome {
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    let source: Arc<dyn syncdash::fs::vfs::Vfs> =
        Arc::new(syncdash::fs::vfs::local::LocalVfs::open(s).unwrap());
    let target: Arc<dyn syncdash::fs::vfs::Vfs> = Arc::new(FaultMoveVfs::new(t, fault));
    apply::apply_vfs(
        &[moving],
        &source,
        &target,
        &opts(base.join("trash")),
        &RunCtx::null(),
    )
}

#[test]
fn replacement_at_the_original_name_survives_cross_volume_move_cleanup() {
    let base = tmproot("move-source-replacement");
    let t = base.join("t");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("old.txt"), b"planned source").unwrap();

    let out = run_fault_move(
        &base,
        MoveFault::ReplaceOriginalDuringCopy,
        move_op("new.txt", "old.txt", b"planned source"),
    );

    assert_eq!((out.done, out.errors), (1, 0));
    assert_eq!(std::fs::read(t.join("new.txt")).unwrap(), b"planned source");
    assert_eq!(
        std::fs::read(t.join("old.txt")).unwrap(),
        b"replacement writer",
        "cleanup must unlink only the claimed hold, never a replacement at the original path"
    );
    assert!(move_temp_files(&t).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_truncated_fallback_stream_cannot_publish_and_restores_the_claim() {
    let base = tmproot("move-truncated-stream");
    let t = base.join("t");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("old.txt"), b"planned source").unwrap();

    let out = run_fault_move(
        &base,
        MoveFault::TruncateCopyStream,
        move_op("new.txt", "old.txt", b"planned source"),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(std::fs::read(t.join("old.txt")).unwrap(), b"planned source");
    assert!(!t.join("new.txt").exists());
    assert!(move_temp_files(&t).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn failed_hold_cleanup_reports_a_recoverable_duplicate_after_publication() {
    let base = tmproot("move-hold-cleanup");
    let t = base.join("t");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("old.txt"), b"planned source").unwrap();

    let out = run_fault_move(
        &base,
        MoveFault::RefuseHoldCleanup,
        move_op("new.txt", "old.txt", b"planned source"),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(std::fs::read(t.join("new.txt")).unwrap(), b"planned source");
    assert!(!t.join("old.txt").exists());
    let holds = move_temp_files(&t);
    assert_eq!(holds.len(), 1, "the source hold is the recoverable copy");
    assert_eq!(std::fs::read(&holds[0]).unwrap(), b"planned source");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn same_volume_source_drift_fails_before_destination_publication() {
    let base = tmproot("move-drift-after-claim");
    let t = base.join("t");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("old.txt"), b"planned source").unwrap();

    let out = run_fault_move(
        &base,
        MoveFault::DriftAfterClaim,
        move_op("new.txt", "old.txt", b"planned source"),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(std::fs::read(t.join("old.txt")).unwrap(), b"external drift");
    assert!(!t.join("new.txt").exists());
    assert!(move_temp_files(&t).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn same_volume_publish_window_drift_is_detected_and_rolled_back() {
    let base = tmproot("move-drift-during-publish");
    let t = base.join("t");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("old.txt"), b"planned source").unwrap();

    let out = run_fault_move(
        &base,
        MoveFault::DriftDuringSameVolumePublish,
        move_op("new.txt", "old.txt", b"planned source"),
    );

    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(
        std::fs::read(t.join("old.txt")).unwrap(),
        b"publish-window drift"
    );
    assert!(!t.join("new.txt").exists());
    assert!(move_temp_files(&t).is_empty());
    let _ = std::fs::remove_dir_all(base);
}

#[cfg(unix)]
#[test]
fn cross_volume_move_fallback_preserves_executable_mode() {
    use std::os::unix::fs::PermissionsExt;

    let base = tmproot("move-mode");
    let t = base.join("t");
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("old.txt"), b"planned source").unwrap();
    std::fs::set_permissions(t.join("old.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut moving = move_op("new.txt", "old.txt", b"planned source");
    moving.mode = Some(0o755);

    let out = run_fault_move(&base, MoveFault::CrossDeviceOnly, moving);

    assert_eq!((out.done, out.errors), (1, 0));
    assert_eq!(
        std::fs::metadata(t.join("new.txt"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    assert!(!t.join("old.txt").exists());
    assert!(move_temp_files(&t).is_empty());
    let _ = std::fs::remove_dir_all(base);
}
