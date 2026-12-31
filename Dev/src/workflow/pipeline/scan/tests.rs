use super::*;
use crate::fs::vfs::{memory::MemVfs, Vfs};
use crate::model::event::{Phase, ProgressEvent};
use crate::obs::progress::{is_cancelled, RunCtl, RunCtx};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

fn mk_tree(tag: &str, n: usize) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("syncdash-scanctx-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sub")).unwrap();
    for i in 0..n {
        std::fs::write(
            root.join("sub").join(format!("f{i}.dat")),
            vec![i as u8; 100],
        )
        .unwrap();
    }
    root
}

fn opts() -> ScanOptions {
    ScanOptions {
        hash: true,
        sampled: false,
        use_cache: false,
        symlinks_direct: false,
        filter: crate::pipeline::filter::PathFilter::build(&[], &[]),
    }
}

fn saw_intermediate_bytes(events: &[ProgressEvent], total: u64) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            ProgressEvent::Progress {
                bytes_done,
                bytes_total,
                ..
            } if *bytes_total == total && *bytes_done > 0 && *bytes_done < total
        )
    })
}

/// The base timestamp both fixtures stamp on their files, so a mtime difference between the
/// two tables can only come from the lanes rather than from when the test happened to run.
const DIFFERENTIAL_MTIME_MS: i64 = 1_700_000_000_000;

/// Use identical bytes for the local directory and `MemVfs` so hashes are comparable.
fn differential_files() -> Vec<(&'static str, Vec<u8>, i64)> {
    vec![
        ("empty.dat", Vec::new(), DIFFERENTIAL_MTIME_MS),
        (
            "large.bin",
            crate::fs::vfs::memory::filler(
                crate::pipeline::scan::digest::SAMPLE_MIN + 1024,
                (crate::pipeline::scan::digest::SAMPLE_MIN + 1024) as usize,
            ),
            DIFFERENTIAL_MTIME_MS + 1_000,
        ),
        (
            "notes.bak",
            b"excluded by mask".to_vec(),
            DIFFERENTIAL_MTIME_MS + 2_000,
        ),
        (
            "skip/inside.dat",
            b"inside a pruned subtree".to_vec(),
            DIFFERENTIAL_MTIME_MS + 3_000,
        ),
        (
            "sub/deep/leaf.dat",
            b"leaf contents".to_vec(),
            DIFFERENTIAL_MTIME_MS + 4_000,
        ),
    ]
}

/// Symlinks join the differential fixture only where creating one needs no privilege.
#[cfg(unix)]
const DIFFERENTIAL_LINK: (&str, &str) = ("link.rel", "sub/deep/leaf.dat");

fn differential_local_root(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "syncdash-differential-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    for (relative, bytes, mtime_ms) in differential_files() {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        filetime::set_file_mtime(
            &path,
            filetime::FileTime::from_unix_time(mtime_ms / 1_000, 0),
        )
        .unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(DIFFERENTIAL_LINK.1, root.join(DIFFERENTIAL_LINK.0)).unwrap();
    root
}

fn differential_memory_root(tag: &str) -> Arc<MemVfs> {
    let memory = Arc::new(MemVfs::new(&format!(
        "differential-{tag}-{}",
        std::process::id()
    )));
    for (relative, bytes, mtime_ms) in differential_files() {
        memory.seed_bytes(relative, &bytes, mtime_ms);
    }
    #[cfg(unix)]
    memory
        .make_symlink(DIFFERENTIAL_LINK.0, DIFFERENTIAL_LINK.1)
        .unwrap();
    memory
}

/// Compare only shared observations. `MemVfs` lacks file IDs and seeded modes and stamps
/// directories and symlinks with zero time.
fn comparable_rows(table: &TableArtifact) -> Vec<String> {
    use crate::model::table::{FileIdentityObservation, ObservedEntry};
    table
        .entries
        .iter()
        .map(|entry| match entry {
            ObservedEntry::Directory(directory) => format!("dir {}", directory.path.as_str()),
            ObservedEntry::Symlink(link) => {
                format!("link {} -> {}", link.path.as_str(), link.target)
            }
            ObservedEntry::File(file) => {
                let identity = match &file.identity {
                    FileIdentityObservation::SizeAndMtime => "size-and-mtime".to_owned(),
                    FileIdentityObservation::Unreadable => "unreadable".to_owned(),
                    FileIdentityObservation::SampledBlake3 { digest } => {
                        format!("sampled:{digest}")
                    }
                    FileIdentityObservation::FullBlake3 { digest } => format!("full:{digest}"),
                };
                format!(
                    "file {} size={} mtime={} identity={identity}",
                    file.path.as_str(),
                    file.size,
                    file.mtime_ms,
                )
            }
        })
        .collect()
}

/// The four header counters the UI reports, plus the evidence tier that decides how a
/// difference is judged.
fn comparable_header(table: &TableArtifact) -> (u64, u64, u64, u64, u64, TableEvidence) {
    (
        table.header.entry_count,
        table.header.excluded_dirs,
        table.header.excluded_files,
        table.header.walk_errors,
        table.header.skipped_symlinks,
        table.header.evidence,
    )
}

#[test]
fn both_lanes_produce_the_same_table_for_the_same_tree() {
    let root = differential_local_root("table");
    let memory = differential_memory_root("table");
    let vfs: Arc<dyn Vfs> = memory;
    let expected_links = if cfg!(unix) { 1 } else { 0 };

    let configurations: [(&str, bool, bool, bool); 3] = [
        ("full hash, symlinks recorded", true, false, true),
        ("sampled hash, symlinks recorded", true, true, true),
        ("no hash, symlinks skipped", false, false, false),
    ];
    for (label, hash, sampled, symlinks_direct) in configurations {
        let options = ScanOptions {
            hash,
            sampled,
            use_cache: false,
            symlinks_direct,
            filter: crate::pipeline::filter::PathFilter::build(
                &[],
                &["/skip/".into(), "*.bak".into()],
            ),
        };
        let local = scan_ctx(&root, &options, &RunCtx::null(), ScanStage::Source).unwrap();
        let generic = scan_root(&vfs, &options, &RunCtx::null(), ScanStage::Source).unwrap();

        assert_eq!(
            comparable_rows(&local),
            comparable_rows(&generic),
            "{label}: the two lanes disagree about the same tree"
        );
        assert_eq!(
            comparable_header(&local),
            comparable_header(&generic),
            "{label}: the two lanes disagree about the header the UI reports"
        );

        // Both lanes agreeing on a wrong answer would still pass the comparison above.
        assert_eq!(
            comparable_header(&local),
            (
                // empty.dat, large.bin, sub/deep/leaf.dat, sub, sub/deep — and the symlink
                // only when the run was asked to record it.
                5 + if symlinks_direct { expected_links } else { 0 },
                1, // the whole skip/ subtree, pruned without being listed
                1, // notes.bak, matched by mask
                0,
                if symlinks_direct { 0 } else { expected_links },
                evidence_tier(hash, sampled),
            ),
            "{label}: the expected accounting for this fixture"
        );
        assert!(
            comparable_rows(&local)
                .iter()
                .all(|row| !row.contains("skip/") && !row.contains("notes.bak")),
            "{label}: an excluded path reached the table"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn scan_ctx_reports_exact_totals() {
    let root = mk_tree("totals", 20);
    let (ctx, store) = RunCtx::collecting();
    let snap = scan_ctx(&root, &opts(), &ctx, ScanStage::Source).unwrap();
    assert_eq!(
        snap.entries
            .iter()
            .filter(|entry| entry.as_file().is_some())
            .count(),
        20
    );
    let evs = store.lock().unwrap();
    let totals = evs.iter().find_map(|e| match e {
        ProgressEvent::Totals {
            reset: true,
            items_total,
            bytes_total,
            ..
        } => Some((*items_total, *bytes_total)),
        _ => None,
    });
    assert_eq!(
        totals,
        Some((20, 2000)),
        "the end of the walk must yield exact totals"
    );
    assert!(
        matches!(
            evs.last(),
            Some(ProgressEvent::PhaseEnd {
                phase: Phase::ScanSource,
                status: crate::model::event::PhaseStatus::Completed,
                items_done: 20,
                items_total: 20,
                bytes_done: 2000,
                bytes_total: 2000,
                ..
            })
        ),
        "a successful scan must end explicitly with its final counters"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn local_large_file_reports_intermediate_hash_bytes() {
    const SIZE: usize = 9 * 1024 * 1024;
    let root = std::env::temp_dir().join(format!(
        "syncdash-local-chunk-progress-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("large.bin"), vec![7u8; SIZE]).unwrap();

    let (ctx, events) = RunCtx::collecting();

    scan_ctx(&root, &opts(), &ctx, ScanStage::Source).unwrap();
    assert!(
        saw_intermediate_bytes(&events.lock().unwrap(), SIZE as u64),
        "a multi-chunk local read must advance bytes before the file completes",
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn failed_local_open_does_not_credit_the_planned_file_size() {
    const SIZE: usize = 4096;
    let root = std::env::temp_dir().join(format!(
        "syncdash-local-failed-read-progress-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("vanishes.bin");
    std::fs::write(&file, vec![3u8; SIZE]).unwrap();

    let events: Arc<Mutex<Vec<ProgressEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let copy = events.clone();
    let ctx = RunCtx::new(
        RunCtl::new(),
        Arc::new(move |event| {
            if matches!(&event, ProgressEvent::Totals { reset: true, .. }) {
                let _ = std::fs::remove_file(&file);
            }
            copy.lock().unwrap().push(event);
        }),
    );

    let snapshot = scan_ctx(&root, &opts(), &ctx, ScanStage::Source).unwrap();
    assert!(snapshot.entries.iter().any(|entry| {
        entry
            .as_file()
            .is_some_and(|file| file.identity.is_unreadable())
    }));
    assert!(matches!(
        events.lock().unwrap().last(),
        Some(ProgressEvent::PhaseEnd {
            bytes_done: 0,
            bytes_total,
            ..
        }) if *bytes_total == SIZE as u64
    ));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn refresh_reports_the_side_being_scanned_in_both_lanes() {
    let root = mk_tree("target-refresh", 1);
    let vfs: Arc<dyn Vfs> = Arc::new(MemVfs::new("target-refresh"));
    let stage = ScanStage::Refresh(crate::model::plan::Side::Target);
    let (ctx, events) = RunCtx::collecting();
    scan_ctx(&root, &opts(), &ctx, stage.clone()).unwrap();
    scan_root(&vfs, &opts(), &ctx, stage).unwrap();
    std::fs::remove_dir_all(root).unwrap();
    let events = events.lock().unwrap();
    for lane in ["local", "vfs"] {
        let prefix = format!("scan metrics: side=target lane={lane} ");
        assert!(events
            .iter()
            .any(|e| matches!(e, ProgressEvent::Log { message, .. }
            if message.starts_with(&prefix))));
    }
}

#[test]
fn vfs_large_file_reports_intermediate_hash_bytes() {
    const SIZE: usize = 200_000;
    let memory = Arc::new(MemVfs::new("scan-vfs-chunk-progress"));
    memory.seed_file("large.bin", SIZE, 1_700_000_000_000);
    let vfs: Arc<dyn Vfs> = memory;
    let (ctx, events) = RunCtx::collecting();

    scan_root(&vfs, &opts(), &ctx, ScanStage::Source).unwrap();
    assert!(
        saw_intermediate_bytes(&events.lock().unwrap(), SIZE as u64),
        "a multi-chunk VFS read must advance bytes before the file completes",
    );
}

#[test]
fn failed_vfs_open_does_not_credit_the_planned_file_size() {
    const SIZE: usize = 4096;
    let memory = Arc::new(MemVfs::new("scan-vfs-failed-read-progress"));
    memory.seed_file("vanishes.bin", SIZE, 1_700_000_000_000);
    let remover = memory.clone();
    let vfs: Arc<dyn Vfs> = memory;
    let events: Arc<Mutex<Vec<ProgressEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let copy = events.clone();
    let ctx = RunCtx::new(
        RunCtl::new(),
        Arc::new(move |event| {
            if matches!(&event, ProgressEvent::Totals { reset: true, .. }) {
                remover.remove_file("vanishes.bin").unwrap();
            }
            copy.lock().unwrap().push(event);
        }),
    );

    let snapshot = scan_root(&vfs, &opts(), &ctx, ScanStage::Source).unwrap();
    assert!(snapshot.entries.iter().any(|entry| {
        entry
            .as_file()
            .is_some_and(|file| file.identity.is_unreadable())
    }));
    assert!(matches!(
        events.lock().unwrap().last(),
        Some(ProgressEvent::PhaseEnd {
            bytes_done: 0,
            bytes_total,
            ..
        }) if *bytes_total == SIZE as u64
    ));
}

#[test]
fn filtered_no_cache_vfs_scan_retains_hashes_outside_its_domain() {
    let memory = Arc::new(MemVfs::new(&format!(
        "filtered-no-cache-vfs-{}",
        std::process::id()
    )));
    memory.seed_bytes("included.bin", b"old!", 1_700_000_000_000);
    memory.seed_bytes("excluded/keep.bin", b"outside", 1_700_000_000_000);
    let vfs: Arc<dyn Vfs> = memory.clone();

    let first = scan_root(&vfs, &opts(), &RunCtx::null(), ScanStage::Source).unwrap();
    let old_hash = first
        .entries
        .iter()
        .find(|entry| entry.path().as_str() == "included.bin")
        .and_then(|entry| entry.as_file())
        .and_then(|file| file.identity.digest().cloned())
        .unwrap();

    memory.seed_bytes("included.bin", b"new!", 1_700_000_000_000);
    let mut filtered = opts();
    filtered.filter = crate::pipeline::filter::PathFilter::build(&[], &["/excluded/".into()]);
    let second = scan_root(&vfs, &filtered, &RunCtx::null(), ScanStage::Source).unwrap();
    let new_hash = second
        .entries
        .iter()
        .find(|entry| entry.path().as_str() == "included.bin")
        .and_then(|entry| entry.as_file())
        .and_then(|file| file.identity.digest())
        .unwrap();
    assert_ne!(new_hash, &old_hash);

    let cache = crate::store::hashcache::load_by_key(&vfs.identity());
    assert!(cache.contains_key("excluded/keep.bin"));
}

/// A replacement can retain the raw timestamp and reproduce the old corrected cache key. A
/// correction match must therefore invalidate hash reuse.
#[test]
fn vfs_corrected_mtime_never_reuses_a_hash_for_a_replacement_object() {
    let memory = Arc::new(MemVfs::new(&format!(
        "vfs-corrected-cache-replacement-{}",
        std::process::id()
    )));
    let raw_ms = 1_700_000_000_000i64;
    let intended_ms = raw_ms + 1_500;
    memory.seed_bytes("same.bin", b"old!", raw_ms);
    let vfs: Arc<dyn Vfs> = memory.clone();

    assert_ne!(
        crate::store::mtimefix::record_by_key(
            &vfs.identity(),
            &[("same.bin".into(), raw_ms, intended_ms)],
        ),
        crate::store::StateWriteStatus::Failed,
    );

    let mut options = opts();
    options.use_cache = true;
    let first = scan_root(&vfs, &options, &RunCtx::null(), ScanStage::Source).unwrap();
    assert_eq!(first.entries[0].mtime_ms(), intended_ms);
    let first_hash = first.entries[0]
        .as_file()
        .and_then(|file| file.identity.digest())
        .cloned()
        .unwrap();

    memory.seed_bytes("same.bin", b"new!", raw_ms);
    let second = scan_root(&vfs, &options, &RunCtx::null(), ScanStage::Source).unwrap();
    assert_eq!(second.entries[0].mtime_ms(), intended_ms);
    assert_ne!(
        second.entries[0]
            .as_file()
            .and_then(|file| file.identity.digest()),
        Some(&first_hash),
        "a same-size replacement with the same raw mtime must be re-read on this lane too",
    );
}

/// Without hashing, the walk count is final. Resetting the item epoch would report zero progress.
#[test]
fn no_hash_vfs_scan_ends_with_all_discovered_items_done() {
    let memory = Arc::new(MemVfs::new(&format!(
        "vfs-no-hash-progress-{}",
        std::process::id()
    )));
    for index in 0..7 {
        memory.seed_file(&format!("sub/f{index}.dat"), 100, 1_700_000_000_000);
    }
    let vfs: Arc<dyn Vfs> = memory;
    let (ctx, store) = RunCtx::collecting();
    let mut opt = opts();
    opt.hash = false;

    scan_root(&vfs, &opt, &ctx, ScanStage::Source).unwrap();
    let evs = store.lock().unwrap();
    assert!(evs.iter().any(|ev| matches!(
        ev,
        ProgressEvent::Totals {
            reset: false,
            items_done: 7,
            items_total: 7,
            ..
        }
    )));
    assert!(matches!(
        evs.last(),
        Some(ProgressEvent::PhaseEnd {
            status: crate::model::event::PhaseStatus::Completed,
            items_done: 7,
            items_total: 7,
            bytes_done: 0,
            bytes_total: 0,
            ..
        })
    ));
}

#[test]
fn no_hash_scan_ends_with_all_discovered_items_done() {
    let root = mk_tree("no-hash-progress", 7);
    let (ctx, store) = RunCtx::collecting();
    let mut opt = opts();
    opt.hash = false;
    scan_ctx(&root, &opt, &ctx, ScanStage::Source).unwrap();
    let evs = store.lock().unwrap();
    assert!(evs.iter().any(|ev| matches!(
        ev,
        ProgressEvent::Totals {
            reset: false,
            items_done: 7,
            items_total: 7,
            ..
        }
    )));
    assert!(matches!(
        evs.last(),
        Some(ProgressEvent::PhaseEnd {
            status: crate::model::event::PhaseStatus::Completed,
            items_done: 7,
            items_total: 7,
            bytes_done: 0,
            bytes_total: 0,
            ..
        })
    ));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn no_hash_cancellation_at_final_totals_does_not_return_a_snapshot() {
    let root = mk_tree("no-hash-cancel-boundary", 7);
    let events: Arc<Mutex<Vec<ProgressEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let copy = events.clone();
    let ctl = RunCtl::new();
    let cancel = ctl.clone();
    let ctx = RunCtx::new(
        ctl,
        Arc::new(move |ev| {
            if matches!(
                &ev,
                ProgressEvent::Totals {
                    phase: Phase::ScanSource,
                    ..
                }
            ) {
                cancel.request_cancel();
            }
            copy.lock().unwrap().push(ev);
        }),
    );
    let mut opt = opts();
    opt.hash = false;

    match scan_ctx(&root, &opt, &ctx, ScanStage::Source) {
        Err(e) => assert!(is_cancelled(&e)),
        Ok(_) => panic!("a cancelled scan must not return a snapshot"),
    }
    assert!(matches!(
        events.lock().unwrap().last(),
        Some(ProgressEvent::PhaseEnd {
            phase: Phase::ScanSource,
            status: crate::model::event::PhaseStatus::Cancelled,
            ..
        })
    ));
    let _ = std::fs::remove_dir_all(&root);
}

/// An unread directory can appear empty when only its parent was listed. Suppress both sides to
/// prevent mirror deletions. On macOS, TCC can deny Desktop, Documents or external volume access
/// independently of mode bits.
#[cfg(unix)]
#[test]
fn an_unreadable_subdirectory_is_named_rather_than_read_as_empty() {
    use std::os::unix::fs::PermissionsExt;
    let root = mk_tree("denied", 3);
    let locked = root.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("secret.txt"), b"x").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

    // root ignores the mode bits, so the precondition would be silently absent there. Say so
    // rather than reporting a pass that proved nothing.
    let denied = std::fs::read_dir(&locked).is_err();
    if denied {
        let snapshot = scan(&root, &opts()).expect("a denied subtree must not fail the scan");
        assert!(
            snapshot
                .header
                .unread_paths
                .iter()
                .any(|path| path.as_str() == "locked"),
            "the scan must name what it could not read: {:?}",
            snapshot.header.unread_paths
        );
        assert!(
            snapshot
                .entries
                .iter()
                .any(|entry| entry.path().as_str().starts_with("sub/")),
            "one denied subtree must not cost its readable siblings"
        );
        // Not a walk error: that channel means "was listed, now gone", which compare is right
        // to read as a deletion. This one is suppressed instead, so conflating them would
        // produce a warning about deletions that cannot happen.
        assert_eq!(snapshot.header.walk_errors, 0);
    }

    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        denied,
        "precondition absent: this process can read a 0o000 directory (running as root?)"
    );
}

/// The complaint that motivated the change: aborting at the first denial means fixing one
/// permission, re-walking the whole root, and only then learning about the second.
#[cfg(unix)]
#[test]
fn every_unreadable_subdirectory_is_reported_in_one_pass() {
    use std::os::unix::fs::PermissionsExt;
    let root = mk_tree("denied-many", 2);
    for name in ["locked_a", "locked_b"] {
        let locked = root.join(name);
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("secret.txt"), b"x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    }

    let denied = std::fs::read_dir(root.join("locked_a")).is_err();
    if denied {
        let snapshot = scan(&root, &opts()).unwrap();
        let named: Vec<&str> = snapshot
            .header
            .unread_paths
            .iter()
            .map(|path| path.as_str())
            .collect();
        assert_eq!(
            named,
            vec!["locked_a", "locked_b"],
            "one pass must name every denied subtree, in sorted order"
        );
    }

    for name in ["locked_a", "locked_b"] {
        std::fs::set_permissions(root.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        denied,
        "precondition absent: 0o000 directories are readable"
    );
}

/// Excluding the denied path has to work, and used to not: the walk stat-ed every child while
/// listing its parent, so the failure landed before the filter was ever consulted.
#[cfg(unix)]
#[test]
fn an_excluded_unreadable_subdirectory_is_not_reported_at_all() {
    use std::os::unix::fs::PermissionsExt;
    let root = mk_tree("denied-excluded", 2);
    let locked = root.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

    let denied = std::fs::read_dir(&locked).is_err();
    if denied {
        let mut options = opts();
        options.filter = crate::pipeline::filter::PathFilter::build(&[], &["*/locked/".into()]);
        let snapshot = scan(&root, &options).unwrap();
        assert!(
            snapshot.header.unread_paths.is_empty(),
            "a path the user excluded is not evidence anyone is missing: {:?}",
            snapshot.header.unread_paths
        );
    }

    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        denied,
        "precondition absent: 0o000 directories are readable"
    );
}

#[test]
fn a_clean_scan_reports_no_walk_errors() {
    let root = mk_tree("clean", 4);
    let snap = scan(&root, &opts()).unwrap();
    assert_eq!(snap.header.walk_errors, 0);
    assert!(snap.header.walk_err_samples.is_empty());
    assert_eq!(snap.header.icloud_stubs, 0);
    let _ = std::fs::remove_dir_all(&root);
}

/// An evicted file leaves a real plist under another name. Missing the stub could lead mirror to
/// delete the original on the other root.
#[test]
fn an_icloud_placeholder_is_counted_and_sampled() {
    let root = mk_tree("icloud", 1);
    std::fs::write(root.join("sub").join(".Report.pdf.icloud"), b"<plist/>").unwrap();
    std::fs::write(root.join("sub").join("notes.icloud.txt"), b"x").unwrap();
    let snap = scan(&root, &opts()).unwrap();
    assert_eq!(
        snap.header.icloud_stubs, 1,
        "exactly the placeholder, not its neighbour"
    );
    assert!(
        snap.header
            .icloud_stub_samples
            .iter()
            .any(|s| s.ends_with(".Report.pdf.icloud")),
        "the sample must name the placeholder: {:?}",
        snap.header.icloud_stub_samples
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn scan_ctx_cancels_midway() {
    let root = mk_tree("cancel", 50);
    let ctl = RunCtl::new();
    let ctl2 = ctl.clone();
    let sink = move |ev: ProgressEvent| {
        if matches!(ev, ProgressEvent::Progress { .. }) {
            ctl2.cancel.store(true, Ordering::SeqCst);
        }
    };
    let ctx = RunCtx::new(ctl, Arc::new(sink));
    match scan_ctx(&root, &opts(), &ctx, ScanStage::Source) {
        Err(e) => assert!(is_cancelled(&e)),
        Ok(_) => panic!("expected cancellation"),
    }
    let _ = std::fs::remove_dir_all(&root);
}
