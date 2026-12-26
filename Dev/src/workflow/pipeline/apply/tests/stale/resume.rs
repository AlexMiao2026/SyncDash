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
