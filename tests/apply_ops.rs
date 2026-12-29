//! `pipeline::apply` against real directories.
//!
//! These were inline `#[cfg(test)]` tests, but every one of them builds a temp tree and drives
//! the public `apply` entry point — they are integration tests that happened to live inside the
//! module. Out here they keep `apply/mod.rs` to its actual production size, and they exercise the
//! crate the way a caller does.

use std::path::PathBuf;

use std::sync::{Arc, Mutex};
use syncdash::fs::vfs::error::{VfsError, VfsErrorKind, VfsResult};
use syncdash::fs::vfs::{Medium, ReadStream, VDirEntry, VMeta, VfsCaps, WriteHint, WriteStaged};
use syncdash::model::event::{ItemOutcome, ProgressEvent};
use syncdash::model::plan::{Action, Op, Side};
use syncdash::obs::progress::{RunCtl, RunCtx};
use syncdash::pipeline::apply::{self, ApplyOptions};

#[macro_use]
#[path = "apply_ops/vfs.rs"]
mod vfs;
use vfs::RouteFixture;

#[path = "apply_ops/copy.rs"]
mod copy;
#[path = "apply_ops/execution.rs"]
mod execution;
#[path = "apply_ops/move_failures.rs"]
mod move_failures;
#[path = "apply_ops/moves.rs"]
mod moves;
#[path = "apply_ops/retention.rs"]
mod retention;

fn tmproot(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("syncdash-apply-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn op(action: Action, path: &str) -> Op {
    Op {
        prior: None,
        side: Side::Target,
        action,
        path: path.into(),
        from: None,
        size: None,
        mtime_ms: None,
        hash: None,
        link: None,
        mode: None,
        reason: "test".into(),
    }
}

fn move_op(path: &str, from: &str, content: &[u8]) -> Op {
    let mut moving = op(Action::Move, path);
    moving.from = Some(from.into());
    moving.size = Some(content.len() as u64);
    moving.hash = Some(blake3::hash(content).to_hex().to_string());
    moving
}

fn opts(trash: PathBuf) -> ApplyOptions {
    ApplyOptions {
        dry_run: false,
        trash: Some(trash),
        fsync: false,
        ..Default::default()
    }
}

fn move_temp_files(root: &std::path::Path) -> Vec<PathBuf> {
    std::fs::read_dir(root)
        .unwrap()
        .flatten()
        .filter(|entry| syncdash::fs::staged::is_temp_name(&entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        .collect()
}

/// The recorded ledger entries: one `(path, outcome, bytes)` row per `ItemResult`.
type LedgerLog = std::sync::Arc<Mutex<Vec<(String, ItemOutcome, u64)>>>;

/// A ctx that collects ItemResult: the contents of the execution ledger (items.jsonl) are exactly these events
fn ledger_ctx() -> (RunCtx, LedgerLog) {
    let store: LedgerLog = std::sync::Arc::new(Mutex::new(Vec::new()));
    let s2 = store.clone();
    let sink = move |ev: syncdash::model::event::ProgressEvent| {
        if let syncdash::model::event::ProgressEvent::ItemResult {
            path,
            outcome,
            bytes,
            ..
        } = ev
        {
            s2.lock().unwrap().push((path, outcome, bytes));
        }
    };
    (
        RunCtx::new(
            syncdash::obs::progress::RunCtl::new(),
            std::sync::Arc::new(sink),
        ),
        store,
    )
}

#[test]
fn ledger_records_ok_kept_and_failed_per_item() {
    let base = tmproot("ledger");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(t.join("d")).unwrap();
    std::fs::write(s.join("a.txt"), b"hello").unwrap();
    std::fs::write(t.join("d").join("protected.log"), b"x").unwrap();

    let (ctx, log) = ledger_ctx();
    let ops = [
        op(Action::Copy, "a.txt"),       // → ok
        op(Action::DeleteDir, "d"),      // → kept (non-empty and its contents are not deletable)
        op(Action::Copy, "missing.txt"), // → failed (the source file does not exist)
    ];
    let out = apply::apply_with(&ops, &s, &t, &opts(base.join("trash")), &ctx);
    assert_eq!((out.done, out.skipped, out.errors), (1, 1, 1));

    let rows = log.lock().unwrap();
    // Key invariant: every entry in the plan leaves a trace in the ledger — not one more, not one fewer
    assert_eq!(
        rows.len(),
        ops.len(),
        "every op must leave a trace: {rows:?}"
    );
    let find = |p: &str| {
        rows.iter()
            .find(|(path, _, _)| path == p)
            .map(|(_, o, _)| *o)
    };
    assert_eq!(find("a.txt"), Some(ItemOutcome::Ok));
    assert_eq!(
        find("d"),
        Some(ItemOutcome::Kept),
        "keeping the directory is not an error, but it must be traceable"
    );
    assert_eq!(find("missing.txt"), Some(ItemOutcome::Failed));
    drop(rows);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn ledger_marks_untouched_items_as_cancelled() {
    let base = tmproot("ledgercancel");
    let (s, t) = (base.join("s"), base.join("t"));
    std::fs::create_dir_all(&s).unwrap();
    std::fs::create_dir_all(&t).unwrap();
    for i in 0..6 {
        std::fs::write(s.join(format!("f{i}.txt")), vec![b'x'; 4096]).unwrap();
    }
    let (ctx, log) = ledger_ctx();
    ctx.ctl.request_cancel(); // not a single one gets its turn to run
    let ops: Vec<Op> = (0..6)
        .map(|i| op(Action::Copy, &format!("f{i}.txt")))
        .collect();
    let out = apply::apply_with(&ops, &s, &t, &opts(base.join("trash")), &ctx);

    assert_eq!(out.done, 0);
    let rows = log.lock().unwrap();
    // Assert honestly: the checkpoint stopped things **before any work began**, so not a single op ran
    // and the ledger naturally holds no rows. `all()` is vacuously true on an empty set, which would
    // turn this into a false pass — the row count must be pinned explicitly, or a future missing emit in record would go unnoticed.
    assert_eq!(
        rows.len(),
        0,
        "the ledger must be empty when the cancel lands before any op: {rows:?}"
    );
    assert!(rows.iter().all(|(_, o, _)| *o == ItemOutcome::Cancelled));
    drop(rows);
    let _ = std::fs::remove_dir_all(&base);
}
