use super::*;

#[test]
fn readonly_files_delete_and_update_like_git_objects() {
    // Windows rejects read-only Git objects unless both delete and overwrite clear the attribute.
    let base = tmproot("readonly");
    let (s, t, tr) = (base.join("s"), base.join("t"), base.join("trash"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(s.join("upd.bin"), b"new").unwrap();
    for name in ["gone.bin", "upd.bin"] {
        let p = t.join(name);
        std::fs::write(&p, b"old").unwrap();
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        // Model Git's exact mode even when the invoking shell masks group and other reads.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(0o444);
        }
        #[cfg(not(unix))]
        perms.set_readonly(true);
        std::fs::set_permissions(&p, perms).unwrap();
    }

    let (done, _, errors) = apply::apply(
        &[
            op(Action::Delete, "gone.bin"),
            op(Action::Update, "upd.bin"),
        ],
        &s,
        &t,
        &opts(tr.clone()),
    );
    assert_eq!(errors, 0, "read-only originals must not fail the ops");
    assert_eq!(done, 2);
    assert!(
        !t.join("gone.bin").exists(),
        "the read-only file must really be gone"
    );
    assert_eq!(std::fs::read(t.join("upd.bin")).unwrap(), b"new");
    assert_eq!(std::fs::read(tr.join("target/gone.bin")).unwrap(), b"old");
    assert_eq!(std::fs::read(tr.join("target/upd.bin")).unwrap(), b"old");

    // Unix permits unlinking 0444 files. Check preserved modes because set_readonly(false)
    // adds group and world write permissions even when the operation succeeds.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in ["gone.bin", "upd.bin"] {
            let mode = std::fs::metadata(tr.join("target").join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(
                mode, 0o444,
                "preserving {name} must not widen it (0o{mode:o}); on Unix the retry must not run"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn delete_dir_reports_kept_contents_instead_of_silence() {
    let base = tmproot("deldir");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(t.join("d")).unwrap();
    std::fs::write(t.join("d").join("protected.log"), b"x").unwrap();

    let (done, skipped, errors) = apply::apply(
        &[op(Action::DeleteDir, "d")],
        &s,
        &t,
        &opts(base.join("trash")),
    );
    assert_eq!(done, 0, "the directory was not actually removed");
    assert_eq!(
        skipped, 1,
        "it must be reported, not silently counted as done"
    );
    assert_eq!(errors, 0, "keeping a protected file is not an error");
    assert!(t.join("d").is_dir());
    let _ = std::fs::remove_dir_all(&base);
}

/// Excluded symlinks appear in neither snapshot. Treat them as content during directory removal
/// or the last link can be unlinked without a preservation record.
#[cfg(unix)]
#[test]
fn delete_dir_will_not_silently_unlink_symlinks() {
    let base = tmproot("deldir-link");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(t.join("d")).unwrap();
    // A regular file would protect the directory by itself and hide the symlink case.
    std::fs::write(t.join("payload.txt"), b"payload").unwrap();
    std::os::unix::fs::symlink("../payload.txt", t.join("d").join("Current")).unwrap();
    std::os::unix::fs::symlink("../payload.txt", t.join("d").join("Latest")).unwrap();

    let (done, skipped, errors) = apply::apply(
        &[op(Action::DeleteDir, "d")],
        &s,
        &t,
        &opts(base.join("trash")),
    );
    assert_eq!(
        done, 0,
        "the directory must not be removed over a leftover symlink"
    );
    assert_eq!(
        skipped, 1,
        "it must be reported, exactly as a protected file is"
    );
    assert_eq!(errors, 0);
    assert!(
        t.join("d").join("Current").symlink_metadata().is_ok(),
        "the symlink must still be there"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn delete_dir_removes_when_leftovers_are_deletable() {
    let base = tmproot("deldir2");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(t.join("d")).unwrap();
    std::fs::write(t.join("d").join("cache.tmp"), b"x").unwrap();

    let mut o = opts(base.join("trash"));
    o.filter = Some(syncdash::pipeline::filter::PathFilter::build_full(
        &[],
        &[],
        &["*/*.tmp".to_string()],
    ));
    let (done, _, errors) = apply::apply(&[op(Action::DeleteDir, "d")], &s, &t, &o);
    assert_eq!((done, errors), (1, 0));
    assert!(
        !t.join("d").exists(),
        "deletable leftovers must not block the directory removal"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn delete_dirs_deepest_first_regardless_of_input_order() {
    let base = tmproot("depth");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(t.join("a").join("b").join("c")).unwrap();
    let ops = vec![
        op(Action::DeleteDir, "a"),
        op(Action::DeleteDir, "a/b"),
        op(Action::DeleteDir, "a/b/c"),
    ];
    let (done, _, errors) = apply::apply(&ops, &s, &t, &opts(base.join("trash")));
    assert_eq!((done, errors), (3, 0), "all three directories must go");
    assert!(!t.join("a").exists());
    let _ = std::fs::remove_dir_all(&base);
}

/// Central trash can turn a failed rename into a full download from the share,
/// consuming local space that preflight never checked.
#[test]
fn an_off_machine_root_preserves_in_place_instead_of_downloading() {
    let base = tmproot("offmachine");
    let (s, t, tr) = (base.join("s"), base.join("t"), base.join("trash"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(s.join("f.txt"), b"new").unwrap();
    std::fs::write(t.join("f.txt"), b"old").unwrap();

    let sv: Arc<dyn syncdash::fs::vfs::Vfs> =
        Arc::new(syncdash::fs::vfs::local::LocalVfs::open(s.clone()).unwrap());
    let tv: Arc<dyn syncdash::fs::vfs::Vfs> = Arc::new(RouteFixture(
        syncdash::fs::vfs::local::LocalVfs::open(t.clone()).unwrap(),
        Medium::NetworkShare,
        false,
    ));
    let out = apply::apply_vfs(
        &[op(Action::Update, "f.txt")],
        &sv,
        &tv,
        &opts(tr.clone()),
        &RunCtx::null(),
    );
    assert_eq!((out.done, out.errors), (1, 0));
    assert_eq!(std::fs::read(t.join("f.txt")).unwrap(), b"new");

    assert!(
        !tr.join("target/f.txt").exists(),
        "the original must not be copied off the root"
    );

    let kept = std::fs::read_dir(t.join(".syncdash").join("trash"))
        .expect("in-root retention area must exist")
        .filter_map(|e| e.ok())
        .map(|e| e.path().join("f.txt"))
        .find(|p| p.exists())
        .expect("the original must be kept under <root>/.syncdash/trash/<run>/");
    assert_eq!(
        std::fs::read(kept).unwrap(),
        b"old",
        "old version must still be recoverable"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_protocol_root_reports_the_in_root_preservation_path() {
    let base = tmproot("external-retention-report");
    let (s, t, tr) = (
        base.join("s"),
        base.join("external"),
        base.join("central-trash"),
    );
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(s.join("f.txt"), b"new").unwrap();
    std::fs::write(t.join("f.txt"), b"old").unwrap();

    let sv: Arc<dyn syncdash::fs::vfs::Vfs> =
        Arc::new(syncdash::fs::vfs::local::LocalVfs::open(s).unwrap());
    let tv: Arc<dyn syncdash::fs::vfs::Vfs> = Arc::new(RouteFixture(
        syncdash::fs::vfs::local::LocalVfs::open(t.clone()).unwrap(),
        Medium::RemovableDisk,
        false,
    ));
    let events: Arc<Mutex<Vec<ProgressEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let copy = events.clone();
    let ctx = RunCtx::new(
        RunCtl::new(),
        Arc::new(move |event| copy.lock().unwrap().push(event)),
    );
    let out = apply::apply_vfs(
        &[op(Action::Update, "f.txt")],
        &sv,
        &tv,
        &opts(tr.clone()),
        &ctx,
    );
    assert_eq!((out.done, out.errors), (1, 0));

    let messages: Vec<String> = events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            ProgressEvent::Log { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect();
    let report = messages
        .iter()
        .find(|message| message.starts_with("trash (target in-root;"))
        .expect("the actual in-root route must be reported");
    assert!(
        report.contains(&t.join(".syncdash").join("trash").display().to_string()),
        "{report}"
    );
    assert!(
        !report.contains(&tr.display().to_string()),
        "the central path was not used: {report}"
    );
    assert!(
        !messages
            .iter()
            .any(|message| message.starts_with("trash (central;")),
        "no central-trash report may be emitted when preservation stayed in-root: {messages:?}"
    );

    let kept = std::fs::read_dir(t.join(".syncdash").join("trash"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("f.txt"))
        .find(|path| path.exists())
        .expect("the reported in-root original must exist");
    assert_eq!(std::fs::read(kept).unwrap(), b"old");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn an_on_machine_root_still_uses_the_central_trash_store() {
    let base = tmproot("onmachine");
    let (s, t, tr) = (base.join("s"), base.join("t"), base.join("trash"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(s.join("f.txt"), b"new").unwrap();
    std::fs::write(t.join("f.txt"), b"old").unwrap();

    let events: Arc<Mutex<Vec<ProgressEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let copy = events.clone();
    let ctx = RunCtx::new(
        RunCtl::new(),
        Arc::new(move |event| copy.lock().unwrap().push(event)),
    );
    let out = apply::apply_with(
        &[op(Action::Update, "f.txt")],
        &s,
        &t,
        &opts(tr.clone()),
        &ctx,
    );
    assert_eq!((out.done, out.errors), (1, 0));
    assert_eq!(std::fs::read(tr.join("target/f.txt")).unwrap(), b"old");
    assert!(
        !t.join(".syncdash").exists(),
        "a local root needs no in-root retention area"
    );
    assert!(events
        .lock()
        .unwrap()
        .iter()
        .any(|event| matches!(event, ProgressEvent::Log {
        message,
        ..
    } if message.starts_with("trash (central;") && message.contains(&tr.display().to_string()))));
    let _ = std::fs::remove_dir_all(&base);
}

/// local_trash describes the default store only. A custom path may still allow a same-device rename.
#[test]
fn a_custom_same_volume_trash_is_not_blocked_by_the_default_store_capability() {
    let base = tmproot("custom-same-volume-trash");
    let (s, t, tr) = (
        base.join("s"),
        base.join("external"),
        base.join("external-trash"),
    );
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(s.join("f.txt"), b"new").unwrap();
    std::fs::write(t.join("f.txt"), b"old").unwrap();

    let sv: Arc<dyn syncdash::fs::vfs::Vfs> =
        Arc::new(syncdash::fs::vfs::local::LocalVfs::open(s).unwrap());
    let tv: Arc<dyn syncdash::fs::vfs::Vfs> = Arc::new(RouteFixture(
        syncdash::fs::vfs::local::LocalVfs::open(t.clone()).unwrap(),
        Medium::RemovableDisk,
        true,
    ));
    assert!(
        !tv.caps().local_trash,
        "the fixture models an external root whose default store is unreachable"
    );

    let out = apply::apply_vfs(
        &[op(Action::Update, "f.txt")],
        &sv,
        &tv,
        &opts(tr.clone()),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (1, 0));
    assert_eq!(std::fs::read(t.join("f.txt")).unwrap(), b"new");
    assert_eq!(std::fs::read(tr.join("target/f.txt")).unwrap(), b"old");
    assert!(
        !t.join(".syncdash").exists(),
        "same-volume custom trash should not use in-root retention"
    );
    let _ = std::fs::remove_dir_all(&base);
}
