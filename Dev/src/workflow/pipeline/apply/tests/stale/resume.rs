//! Apply must reconcile a resumed transfer before preserving or publishing any files.

use super::*;
use crate::fs::vfs::Support;
use std::sync::atomic::AtomicUsize;

#[test]
fn resumed_updates_use_the_exact_spelling_on_each_root() {
    let source = Arc::new(MemVfs::new("resume-spelling-source").resuming_transfers());
    let target = Arc::new(MemVfs::new("resume-spelling-target"));
    source.seed_bytes("folder/cafe\u{301}.wav", b"new", 1);
    target.seed_bytes("Folder/caf\u{e9}.wav", b"old", 1);
    let plan = mirror(&source, &target);
    assert_eq!(plan.ops.len(), 1);
    assert_eq!(plan.ops[0].action, Action::Update);
    let out = execute(&source, &target, &plan.ops);
    assert_eq!((out.done, out.errors), (1, 0));
    assert_eq!(
        target.read_range("Folder/caf\u{e9}.wav", 0, 3).unwrap(),
        b"new"
    );
    assert!(target.stat("folder").unwrap().is_none());
    assert!(mirror(&source, &target).ops.is_empty());
}

#[test]
fn a_resumed_download_rejects_a_changed_source_outside_the_samples() {
    let source = Arc::new(MemVfs::new("download-source").resuming_transfers());
    let target = Arc::new(MemVfs::new("download-target"));
    let mut bytes = vec![1u8; crate::pipeline::scan::digest::SAMPLE_MIN as usize];
    source.seed_bytes("file", &bytes, 1);
    let plan = mirror(&source, &target);
    assert!(plan.ops[0]
        .hash
        .as_deref()
        .is_some_and(crate::model::digest::is_sampled_digest));
    bytes[1024 * 1024] = 2;
    let changed = Arc::downgrade(&source);
    let once = AtomicBool::new(false);
    source.set_read_hook(move |path, _| {
        if path == "file" && !once.swap(true, Ordering::Relaxed) {
            changed.upgrade().unwrap().seed_bytes(path, &bytes, 1);
        }
    });

    let out = execute(&source, &target, &plan.ops);
    assert_eq!((out.done, out.errors), (0, 1));
    assert!(target.stat("file").unwrap().is_none());
}

#[test]
fn a_resumed_upload_keeps_a_same_size_same_mtime_destination_edit() {
    let source = Arc::new(MemVfs::new("update-source"));
    let target = Arc::new(MemVfs::new("update-target").resuming_transfers());
    source.seed_bytes("file", b"new", 1);
    target.seed_bytes("file", b"old", 1);
    let plan = mirror(&source, &target);
    let edited = target.clone();
    source.set_read_hook(move |path, _| {
        if path == "file" {
            edited.seed_bytes(path, b"own", 1);
        }
    });

    let out = execute(&source, &target, &plan.ops);
    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(target.read_range("file", 0, 3).unwrap(), b"own");
}

#[test]
fn a_resumed_upload_requires_readback_even_when_optional_verification_is_off() {
    let source = Arc::new(MemVfs::new("readback-source"));
    let target = Arc::new(
        MemVfs::new("readback-target")
            .resuming_transfers()
            .without(|caps| caps.read_back = Support::No),
    );
    source.seed_bytes("file", b"abc", 1);
    assert!(!options().verify);
    let out = execute(&source, &target, &[copy_op("file", 3)]);
    assert_eq!((out.done, out.errors), (0, 1));
    assert!(target.stat("file").unwrap().is_none());
}

#[test]
fn resumed_quick_copy_requires_the_planned_mtime_and_a_stable_full_source_read() {
    let source = Arc::new(MemVfs::new("quick-source"));
    let target = Arc::new(MemVfs::new("quick-target").resuming_transfers());
    let ops = [copy_op("file", 3)];
    source.seed_bytes("file", b"abc", 2);
    let out = execute(&source, &target, &ops);
    assert_eq!((out.done, out.errors), (0, 1));
    assert!(target.stat("file").unwrap().is_none());

    source.seed_bytes("file", b"abc", 1);
    let edited = Arc::downgrade(&source);
    let reads = AtomicUsize::new(0);
    source.set_read_hook(move |path, _| {
        if path == "file" && reads.fetch_add(1, Ordering::Relaxed) == 1 {
            edited.upgrade().unwrap().seed_bytes(path, b"xyz", 2);
        }
    });
    let out = execute(&source, &target, &ops);
    assert_eq!((out.done, out.errors), (0, 1));
    assert!(target.stat("file").unwrap().is_none());
}

#[test]
fn a_resumed_update_with_full_compare_evidence_needs_one_source_read() {
    let source = Arc::new(MemVfs::new("full-source").resuming_transfers());
    let target = Arc::new(MemVfs::new("full-target"));
    source.seed_bytes("file", b"new", 1);
    target.seed_bytes("file", b"old", 1);
    let plan = mirror(&source, &target);
    let reads = Arc::new(AtomicUsize::new(0));
    let count = reads.clone();
    source.set_read_hook(move |path, _| {
        if path == "file" {
            count.fetch_add(1, Ordering::Relaxed);
        }
    });
    let out = execute(&source, &target, &plan.ops);
    assert_eq!((out.done, out.errors), (1, 0));
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    assert_eq!(target.read_range("file", 0, 3).unwrap(), b"new");
}

#[test]
fn late_reconnect_requires_readback_before_moving_a_predecessor() {
    let source = Arc::new(MemVfs::new("source"));
    let target = Arc::new(
        MemVfs::new("target")
            .reconnecting_before_publish()
            .without(|caps| caps.read_back = Support::No),
    );
    source.seed_bytes("file", b"new", 1);
    target.seed_bytes("file", b"old", 1);
    let plan = mirror(&source, &target);
    assert!(!options().verify);
    let out = execute(&source, &target, &plan.ops);
    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(target.read_range("file", 0, 3).unwrap(), b"old");
}

#[test]
fn late_reconnect_checks_both_full_digests_even_with_unchanged_metadata() {
    for edit in ["neither", "source", "target"] {
        let source = Arc::new(MemVfs::new("source"));
        let target = Arc::new(MemVfs::new("target").reconnecting_before_publish());
        source.seed_bytes("file", b"new", 1);
        target.seed_bytes("file", b"old", 1);
        let plan = mirror(&source, &target);
        assert_eq!(plan.ops[0].action, Action::Update);
        let reads = Arc::new(AtomicUsize::new(0));
        let observed = reads.clone();
        let left = Arc::downgrade(&source);
        let right = Arc::downgrade(&target);
        source.set_read_hook(move |path, _| {
            if path == "file" {
                match (observed.fetch_add(1, Ordering::Relaxed), edit) {
                    (0, "source") => left.upgrade().unwrap().seed_bytes(path, b"src", 1),
                    (1, "target") => right.upgrade().unwrap().seed_bytes(path, b"own", 1),
                    _ => (),
                }
            }
        });
        let out = execute(&source, &target, &plan.ops);
        assert_eq!(reads.load(Ordering::Relaxed), 2, "{edit}");
        let (counts, retained) = match edit {
            "source" => ((0, 1), b"old"),
            "target" => ((0, 1), b"own"),
            _ => ((1, 0), b"new"),
        };
        assert_eq!((out.done, out.errors), counts, "{edit}");
        assert_eq!(target.read_range("file", 0, 3).unwrap(), retained, "{edit}");
    }
}

#[test]
fn interrupted_create_moves_only_a_confirmed_empty_private_file_to_trash() {
    let source = Arc::new(MemVfs::new("source"));
    let target = Arc::new(MemVfs::new("target").interrupting_create(|vfs, path| {
        vfs.seed_bytes(path, &[], 1);
    }));
    source.seed_bytes("file", b"new", 1);
    let out = execute(&source, &target, &[copy_op("file", 3)]);
    assert_eq!((out.done, out.errors), (1, 0));
    assert_eq!(target.read_range("file", 0, 3).unwrap(), b"new");
    let trash = target.read_dir(".syncdash/trash").unwrap();
    assert_eq!(trash.len(), 1);
    let retained = target
        .read_dir(&format!(".syncdash/trash/{}", trash[0].name.as_str()))
        .unwrap();
    assert_eq!(retained.len(), 1);
    assert!(retained[0].name.as_str().starts_with("interrupted-"));
    assert_eq!(retained[0].meta.size, 0);
}

#[test]
fn interrupted_create_rejects_a_substituted_file_or_link_before_preservation() {
    let source = Arc::new(MemVfs::new("source"));
    source.seed_bytes("file", b"new", 1);
    for link in [false, true] {
        let target = Arc::new(MemVfs::new("target").interrupting_create(if link {
            |vfs, path| vfs.make_symlink(path, "file").unwrap()
        } else {
            |vfs, path| vfs.seed_bytes(path, b"own", 1)
        }));
        target.seed_bytes("file", b"old", 1);
        let out = execute(&source, &target, &mirror(&source, &target).ops);
        assert_eq!((out.done, out.errors), (0, 1));
        assert_eq!(target.read_range("file", 0, 3).unwrap(), b"old");
        let stage = target
            .read_dir("")
            .unwrap()
            .into_iter()
            .find(|e| {
                e.name
                    .as_str()
                    .starts_with(crate::foundation::names::TEMP_PREFIX)
            })
            .unwrap();
        if link {
            assert_eq!(target.read_link(stage.name.as_str()).unwrap(), "file");
        } else {
            assert_eq!(
                target.read_range(stage.name.as_str(), 0, 3).unwrap(),
                b"own"
            );
        }
    }
}
