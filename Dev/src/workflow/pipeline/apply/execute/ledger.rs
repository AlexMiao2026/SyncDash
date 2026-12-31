//! What each op did: one record to the event stream and the run log.

use super::schedule::{Counters, Shared};
use crate::model::event::ItemOutcome;
use crate::model::plan::Op;
use crate::obs::progress::PhaseProgress;
use std::sync::atomic::Ordering;

/// Accumulate per-operation errors and report each through the event sink and CLI stderr.
pub(super) fn record(
    sh: &Shared,
    op: &Op,
    res: std::io::Result<()>,
    pp: &PhaseProgress,
    acc: &Counters,
    ms: u64,
) {
    let label = || crate::pipeline::apply::reporting::op_label(op);
    let side = op.side.as_str();
    // Emit `ItemResult` here because the aggregate counters cannot reconstruct the execution
    // ledger.
    let ledger = |outcome: ItemOutcome| {
        sh.ctx
            .sink
            .emit(crate::model::event::ProgressEvent::ItemResult {
                ts_ms: crate::foundation::time::now_ms(),
                path: op.path.clone(),
                action: format!("{:?}", op.action),
                side: side.to_string(),
                outcome,
                // The item's own size (a delta update actually writes fewer bytes — that is a link metric, not a ledger metric)
                bytes: op.size.unwrap_or(0),
                ms,
            });
    };
    match res {
        Ok(_) => {
            acc.done.fetch_add(1, Ordering::Relaxed);
            if sh.opt.verbose {
                println!("OK   {}", label());
            }
            ledger(ItemOutcome::Ok);
            pp.item_done(&op.path);
        }
        Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
            // Keeping the directory is not an error (protecting a filtered file is correct), but it must be visible
            acc.skipped.fetch_add(1, Ordering::Relaxed);
            println!("KEPT      {} ({e})", op.path);
            ledger(ItemOutcome::Kept);
            pp.item_done(&op.path);
        }
        Err(e) if crate::obs::progress::is_cancelled(&e) && sh.ctx.ctl.cancelled() => {
            // User cancelled: this op not completing is not an error — cancelled=true in the summary says it all.
            // But it must leave a trace in the ledger, or "why wasn't this one done" has no answer after the fact.
            ledger(ItemOutcome::Cancelled);
        }
        Err(e) => {
            acc.errors.fetch_add(1, Ordering::Relaxed);
            if sh.lease_lost() {
                acc.lease_failure_recorded.store(true, Ordering::Relaxed);
            }
            // Use stderr for the CLI. `log_error!` would duplicate the desktop's structured error
            // event (2075 failures displayed as 4150).
            eprintln!("ERR  {}: {e}", label());
            pp.error(&op.path, &format!("{:?}", op.action), side, &e.to_string());
            ledger(ItemOutcome::Failed);
            pp.item_done(&op.path);
        }
    }
}
