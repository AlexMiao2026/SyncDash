use super::*;

fn collecting_ctx() -> (RunCtx, Arc<Mutex<Vec<ProgressEvent>>>) {
    let store: Arc<Mutex<Vec<ProgressEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let s2 = store.clone();
    let sink = move |ev: ProgressEvent| {
        s2.lock().unwrap().push(ev);
    };
    (RunCtx::new(RunCtl::new(), Arc::new(sink)), store)
}

/// Parallel and sequential must produce byte-identical result trees (including the set preserved in trash)
#[test]
fn parallel_and_sequential_agree() {
    let run = |tag: &str, parallel: usize| -> (PathBuf, PathBuf, (u64, u64, u64)) {
        let base = tmproot(&format!("par-{tag}"));
        let (s, t) = (base.join("s"), base.join("t"));
        std::fs::create_dir_all(&s).unwrap();
        std::fs::create_dir_all(&t).unwrap();
        let mut ops = Vec::new();
        for i in 0..12 {
            let name = format!("f{i:02}.bin");
            std::fs::write(s.join(&name), vec![i as u8; 20_000 + i * 1000]).unwrap();
            ops.push(op(Action::Copy, &name));
        }
        // Mix in one update (old content goes to trash) and one delete
        std::fs::write(s.join("up.txt"), b"NEW").unwrap();
        std::fs::write(t.join("up.txt"), b"OLD").unwrap();
        ops.push(op(Action::Update, "up.txt"));
        std::fs::write(t.join("gone.txt"), b"bye").unwrap();
        ops.push(op(Action::Delete, "gone.txt"));

        let mut o = opts(base.join("trash"));
        o.parallel = parallel;
        let r = apply::apply(&ops, &s, &t, &o);
        (base.clone(), t, r)
    };
    let (b1, t1, r1) = run("seq", 1);
    let (b2, t2, r2) = run("par", 4);
    assert_eq!(r1, r2, "counts must match");
    let user_files = |root: &std::path::Path| {
        std::fs::read_dir(root)
            .unwrap()
            .flatten()
            .filter(|entry| {
                !entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(syncdash::foundation::names::LOCK_NAME)
            })
            .map(|entry| {
                let name = entry.file_name();
                let bytes = std::fs::read(entry.path()).unwrap();
                (name, bytes)
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!(
        user_files(&t1),
        user_files(&t2),
        "parallel and sequential runs must produce the same user-visible files"
    );
    let _ = std::fs::remove_dir_all(&b1);
    let _ = std::fs::remove_dir_all(&b2);
}

/// Errors don't abort: 10 good, 1 bad → 10 applied + 1 Error event, byte ledger = Σ of the successful files
#[test]
fn errors_accumulate_without_aborting() {
    let base = tmproot("errs");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    let mut ops = Vec::new();
    let mut expect_bytes = 0u64;
    for i in 0..10 {
        let name = format!("g{i}.bin");
        let body = vec![9u8; 5_000];
        std::fs::write(s.join(&name), &body).unwrap();
        expect_bytes += body.len() as u64;
        let mut o = op(Action::Copy, &name);
        o.size = Some(body.len() as u64);
        ops.push(o);
    }
    ops.push(op(Action::Copy, "missing-on-source.bin")); // guaranteed to fail

    let (ctx, store) = collecting_ctx();
    let out = apply::apply_with(&ops, &s, &t, &opts(base.join("trash")), &ctx);
    assert_eq!(out.done, 10);
    assert_eq!(out.errors, 1);
    assert!(!out.cancelled);
    assert_eq!(
        out.bytes_copied, expect_bytes,
        "byte ledger must equal the sum of successful copies"
    );
    let evs = store.lock().unwrap();
    assert_eq!(
        evs.iter()
            .filter(|e| matches!(e, ProgressEvent::Error { .. }))
            .count(),
        1,
        "exactly one Error event"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// Cancel mid-copy of a big file: honored between chunks, no half file at the destination, zero .syncdash.tmp debris
#[test]
fn cancel_mid_copy_leaves_no_debris() {
    let base = tmproot("cancel");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    std::fs::write(s.join("big.bin"), vec![3u8; 2 * 1024 * 1024]).unwrap();
    let mut o = op(Action::Copy, "big.bin");
    o.size = Some(2 * 1024 * 1024);

    let ctl = RunCtl::new();
    let ctl2 = ctl.clone();
    // Request the cancel right after the first Progress event (= the first 1MiB chunk)
    let sink = move |ev: ProgressEvent| {
        if matches!(ev, ProgressEvent::Progress { .. }) {
            ctl2.request_cancel();
        }
    };
    let ctx = RunCtx::new(ctl, Arc::new(sink));
    let out = apply::apply_with(&[o], &s, &t, &opts(base.join("trash")), &ctx);
    assert!(out.cancelled);
    assert_eq!(out.done, 0);
    assert_eq!(out.errors, 0, "cancellation is not an error");
    assert!(
        !t.join("big.bin").exists(),
        "no partial file may reach the destination"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&t)
        .unwrap()
        .flatten()
        .filter(|e| syncdash::fs::staged::is_temp_name(&e.file_name().to_string_lossy()))
        .collect();
    assert!(leftovers.is_empty(), "temp files must be cleaned on cancel");
    let _ = std::fs::remove_dir_all(&base);
}

/// The copy lane's width is a negotiation, not a preference.
///
/// A backend that declares `max_parallel_streams: 1` means it: FTP carries one control connection,
/// so a second concurrent transfer does not queue behind the first, it fails with "Data connection
/// is already open" and that file never lands. Verified against a live server — before the clamp a
/// three-file mirror over `ftp://` reported "1 done, 2 error(s)".
#[test]
fn the_copy_lane_never_exceeds_what_a_backend_declares() {
    use syncdash::fs::vfs::{Vfs, VfsCaps};

    // Borrow a real backend's sheet and vary only the one field under test, so the case cannot
    // drift out of shape when `VfsCaps` gains a member.
    let base = syncdash::fs::vfs::local::LocalVfs::open(std::env::temp_dir())
        .unwrap()
        .caps();
    let caps = |n: usize| VfsCaps {
        max_parallel_streams: n,
        ..base.clone()
    };
    let w = |pref, s, t| apply::copy_width(pref, &caps(s), &caps(t), false);

    assert_eq!(w(4, 1, 4), 1, "a single-stream source governs the pair");
    assert_eq!(w(4, 4, 1), 1, "and so does a single-stream target");
    assert_eq!(
        w(4, 16, 16),
        4,
        "a generous backend leaves the job's preference alone"
    );
    assert_eq!(
        w(8, 4, 4),
        4,
        "asking for more than the backends allow is still clamped"
    );
    assert_eq!(
        w(1, 16, 16),
        1,
        "asking for less is honoured — the clamp is a ceiling, not a floor"
    );
    assert_eq!(
        w(0, 16, 16),
        1,
        "width is never zero, or the lane would do nothing at all"
    );
    assert_eq!(
        apply::copy_width(4, &caps(16), &caps(16), true),
        1,
        "a duplicate (side, path) still forces sequential: two workers would race on one write"
    );
}
