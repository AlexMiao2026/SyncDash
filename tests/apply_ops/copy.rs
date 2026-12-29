use super::*;

#[test]
fn copy_lands_atomically_and_leaves_no_temp_files() {
    let base = tmproot("copy");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(s.join("a.txt"), b"hello").unwrap();

    let (done, _, errors) = apply::apply(
        &[op(Action::Copy, "a.txt")],
        &s,
        &t,
        &opts(base.join("trash")),
    );
    assert_eq!((done, errors), (1, 0));
    assert_eq!(std::fs::read(t.join("a.txt")).unwrap(), b"hello");
    let leftovers: Vec<_> = std::fs::read_dir(&t)
        .unwrap()
        .flatten()
        .filter(|e| syncdash::fs::staged::is_temp_name(&e.file_name().to_string_lossy()))
        .collect();
    assert!(
        leftovers.is_empty(),
        "no temp files may survive a successful apply"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn failed_update_leaves_the_original_intact() {
    // The source file does not exist → the copy is bound to fail. The destination must be untouched, which is exactly what the atomic write guarantees:
    // fs::copy used to write the destination directly, so a failure left truncated content behind and the next sync propagated it back to source.
    let base = tmproot("fail");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(t.join("keep.txt"), b"precious original").unwrap();

    let (done, _, errors) = apply::apply(
        &[op(Action::Update, "keep.txt")],
        &s,
        &t,
        &opts(base.join("trash")),
    );
    assert_eq!(done, 0);
    assert_eq!(errors, 1);
    assert_eq!(
        std::fs::read(t.join("keep.txt")).unwrap(),
        b"precious original",
        "a failed update must never damage the destination"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn update_preserves_old_content_in_trash() {
    let base = tmproot("trash");
    let (s, t, tr) = (base.join("s"), base.join("t"), base.join("trash"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(s.join("f.txt"), b"new").unwrap();
    std::fs::write(t.join("f.txt"), b"old").unwrap();

    let (done, _, errors) = apply::apply(&[op(Action::Update, "f.txt")], &s, &t, &opts(tr.clone()));
    assert_eq!((done, errors), (1, 0));
    assert_eq!(std::fs::read(t.join("f.txt")).unwrap(), b"new");
    assert_eq!(
        std::fs::read(tr.join("target/f.txt")).unwrap(),
        b"old",
        "old version must be recoverable"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn central_trash_keeps_source_and_target_originals_in_separate_namespaces() {
    let base = tmproot("trash-sides");
    let (s, t, tr) = (base.join("s"), base.join("t"), base.join("trash"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(s.join("same.txt"), b"source original").unwrap();
    std::fs::write(t.join("same.txt"), b"target original").unwrap();
    let mut source_delete = op(Action::Delete, "same.txt");
    source_delete.side = Side::Source;

    let out = apply::apply_with(
        &[source_delete, op(Action::Delete, "same.txt")],
        &s,
        &t,
        &opts(tr.clone()),
        &RunCtx::null(),
    );

    assert_eq!((out.done, out.errors), (2, 0));
    assert_eq!(
        std::fs::read(tr.join("source/same.txt")).unwrap(),
        b"source original"
    );
    assert_eq!(
        std::fs::read(tr.join("target/same.txt")).unwrap(),
        b"target original"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn delta_update_produces_identical_content() {
    let base = tmproot("delta");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    // Larger than DELTA_MIN_SIZE, with only a short stretch in the middle differing
    let mut old = vec![0u8; syncdash::model::chunk::DELTA_MIN_SIZE as usize + 256 * 1024];
    for (i, b) in old.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    let mut new = old.clone();
    new[3_000_000..3_001_000].fill(0xAB);
    std::fs::write(s.join("big.bin"), &new).unwrap();
    std::fs::write(t.join("big.bin"), &old).unwrap();

    let mut o = opts(base.join("trash"));
    o.delta = true;
    let (done, _, errors) = apply::apply(&[op(Action::Update, "big.bin")], &s, &t, &o);
    assert_eq!((done, errors), (1, 0));
    assert_eq!(
        std::fs::read(t.join("big.bin")).unwrap(),
        new,
        "delta path must be byte-exact"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn delta_update_handles_shrinking_files() {
    let base = tmproot("delta2");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    let old = vec![7u8; 5 * 1024 * 1024];
    let new = vec![7u8; syncdash::model::chunk::DELTA_MIN_SIZE as usize + 64 * 1024];
    std::fs::write(s.join("shrink.bin"), &new).unwrap();
    std::fs::write(t.join("shrink.bin"), &old).unwrap();

    let mut o = opts(base.join("trash"));
    o.delta = true;
    let (done, _, errors) = apply::apply(&[op(Action::Update, "shrink.bin")], &s, &t, &o);
    assert_eq!((done, errors), (1, 0));
    assert_eq!(
        std::fs::read(t.join("shrink.bin")).unwrap().len(),
        new.len(),
        "tail must be truncated"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// The paranoid tier on a local root: both lanes read the staged file back in chunks. The payloads
/// are deliberately larger than the 8 MiB read granularity so the loop runs more than once — a
/// single-shot read would satisfy a smaller fixture either way.
#[test]
fn verify_reads_the_staged_file_back_in_both_lanes() {
    let base = tmproot("verify");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();

    let mut fresh = vec![0u8; 10 * 1024 * 1024];
    for (i, b) in fresh.iter_mut().enumerate() {
        *b = (i % 253) as u8;
    }
    // The delta lane needs an existing target that differs from the source only in a short stretch
    let mut updated = fresh.clone();
    updated[7_000_000..7_002_000].fill(0xCD);
    std::fs::write(s.join("new.bin"), &fresh).unwrap();
    std::fs::write(s.join("patched.bin"), &updated).unwrap();
    std::fs::write(t.join("patched.bin"), &fresh).unwrap();

    let mut o = opts(base.join("trash"));
    o.verify = true;
    o.delta = true;
    let ops = [
        op(Action::Copy, "new.bin"),
        op(Action::Update, "patched.bin"),
    ];
    let (done, _, errors) = apply::apply(&ops, &s, &t, &o);

    assert_eq!(
        (done, errors),
        (2, 0),
        "a readback matching the copy stream is not an error"
    );
    assert_eq!(
        std::fs::read(t.join("new.bin")).unwrap(),
        fresh,
        "generic lane must land byte-exact under verify"
    );
    assert_eq!(
        std::fs::read(t.join("patched.bin")).unwrap(),
        updated,
        "delta lane must land byte-exact under verify"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn copy_refuses_source_content_that_no_longer_matches_the_plan() {
    let base = tmproot("copy-source-content-drift");
    let (source, target) = (base.join("source"), base.join("target"));
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(source.join("file.bin"), b"newer-content").unwrap();

    let mut planned = op(Action::Copy, "file.bin");
    planned.size = Some(b"older-content".len() as u64);
    planned.hash = Some(blake3::hash(b"older-content").to_hex().to_string());
    let (done, _, errors) = apply::apply(&[planned], &source, &target, &opts(base.join("trash")));

    assert_eq!((done, errors), (0, 1));
    assert!(!target.join("file.bin").exists());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn copy_refuses_source_length_that_no_longer_matches_the_plan() {
    let base = tmproot("copy-source-length-drift");
    let (source, target) = (base.join("source"), base.join("target"));
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(source.join("file.bin"), b"changed length").unwrap();

    let mut planned = op(Action::Copy, "file.bin");
    planned.size = Some(3);
    let (done, _, errors) = apply::apply(&[planned], &source, &target, &opts(base.join("trash")));

    assert_eq!((done, errors), (0, 1));
    assert!(!target.join("file.bin").exists());
    let _ = std::fs::remove_dir_all(base);
}
