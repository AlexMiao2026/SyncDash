//! Per-phase counters and event emission share the same lifecycle, including Drop.
use super::{cancelled_err, PhaseProgress, RunCtx};
use crate::model::event::{Phase, PhaseStatus, ProgressEvent};
use std::sync::atomic::{AtomicU64, Ordering};

const PROGRESS_INTERVAL_MS: u64 = 100;

impl<'a> PhaseProgress<'a> {
    pub fn begin(
        ctx: &'a RunCtx,
        phase: Phase,
        label: Option<String>,
        items_total: u64,
        bytes_total: u64,
    ) -> Self {
        ctx.sink.emit(ProgressEvent::PhaseStart {
            phase,
            ts_ms: crate::foundation::time::now_ms(),
            label,
            items_total,
            bytes_total,
        });
        PhaseProgress {
            ctx,
            phase,
            ended: false,
            items_done: AtomicU64::new(0),
            items_total: AtomicU64::new(items_total),
            bytes_done: AtomicU64::new(0),
            bytes_total: AtomicU64::new(bytes_total),
            last_progress_ms: AtomicU64::new(0),
        }
    }

    /// Shift gears atomically within a phase: scan discovery counts found files, then hashing
    /// starts a new processed-file epoch with exact totals.
    pub fn restart_items_with_totals(&self, items: u64, bytes: u64) {
        self.items_done.store(0, Ordering::Relaxed);
        self.items_total.store(items, Ordering::Relaxed);
        self.bytes_total.store(bytes, Ordering::Relaxed);
        self.last_progress_ms.store(0, Ordering::Relaxed);
        self.emit_totals(true);
    }

    pub fn set_totals(&self, items: u64, bytes: u64) {
        self.items_total.store(items, Ordering::Relaxed);
        self.bytes_total.store(bytes, Ordering::Relaxed);
        self.emit_totals(false);
    }

    fn snapshot(&self, current: &str, ts_ms: u64) -> ProgressEvent {
        ProgressEvent::Progress {
            phase: self.phase,
            ts_ms,
            items_done: self.items_done.load(Ordering::Relaxed),
            items_total: self.items_total.load(Ordering::Relaxed),
            bytes_done: self.bytes_done.load(Ordering::Relaxed),
            bytes_total: self.bytes_total.load(Ordering::Relaxed),
            current_path: current.to_string(),
        }
    }

    fn emit_progress(&self, current: &str) {
        if !self.ctx.sink.wants_progress() {
            return;
        }
        let now = crate::foundation::time::now_ms();
        let mut last = self.last_progress_ms.load(Ordering::Relaxed);
        loop {
            if last != 0 && now.saturating_sub(last) < PROGRESS_INTERVAL_MS {
                return;
            }
            match self.last_progress_ms.compare_exchange_weak(
                last,
                now,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    self.ctx.sink.emit(self.snapshot(current, now));
                    return;
                }
                Err(observed) => last = observed,
            }
        }
    }

    pub fn item_done(&self, current: &str) {
        self.items_done.fetch_add(1, Ordering::Relaxed);
        self.emit_progress(current);
    }

    pub fn add_bytes(&self, n: u64, current: &str) {
        self.bytes_done.fetch_add(n, Ordering::Relaxed);
        self.emit_progress(current);
    }

    /// Add work discovered only while applying (for example an external-volume trash copy).
    /// The Totals snapshot carries the current done counters, so changing the denominator is
    /// atomic for consumers and never fabricates a counter reset.
    pub fn add_total_bytes(&self, n: u64) {
        if n == 0 {
            return;
        }
        self.bytes_total.fetch_add(n, Ordering::Relaxed);
        self.emit_totals(false);
    }

    /// Replace one operation's planned byte contribution with the source size observed at apply
    /// time. A source may have changed since compare, and missing plan sizes contribute zero.
    pub fn revise_total_bytes(&self, planned: u64, actual: u64) {
        if planned == actual {
            return;
        }
        if actual > planned {
            self.bytes_total
                .fetch_add(actual - planned, Ordering::Relaxed);
        } else {
            let decrease = planned - actual;
            // Recompute the saturated total after a concurrent revision. A plain
            // fetch_sub could wrap, and try_update is newer than our minimum Rust.
            let mut total = self.bytes_total.load(Ordering::Relaxed);
            while let Err(observed) = self.bytes_total.compare_exchange_weak(
                total,
                total.saturating_sub(decrease),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                total = observed;
            }
        }
        self.emit_totals(false);
    }

    /// Mark an opaque successful stage complete when its worker only returns aggregate totals
    /// (peer pack/apply). Ordinary file/chunk loops must keep using item_done/add_bytes.
    pub fn complete(&self, current: &str) {
        self.items_done
            .store(self.items_total.load(Ordering::Relaxed), Ordering::Relaxed);
        self.bytes_done
            .store(self.bytes_total.load(Ordering::Relaxed), Ordering::Relaxed);
        let now = crate::foundation::time::now_ms();
        if self.ctx.sink.wants_progress() {
            self.ctx.sink.emit(self.snapshot(current, now));
        }
    }

    pub fn error(&self, path: &str, action: &str, side: &str, message: &str) {
        self.ctx.sink.emit(ProgressEvent::Error {
            phase: self.phase,
            ts_ms: crate::foundation::time::now_ms(),
            path: path.to_string(),
            action: action.to_string(),
            side: side.to_string(),
            message: message.to_string(),
        });
    }

    /// Cooperation point: cancel → Err(Interrupted); pause → a 100ms nap loop (Paused/Resumed emitted once each, CAS-deduped).
    /// Drop it between every walk iteration, every file about to be hashed, every 1MiB copy chunk.
    pub fn checkpoint(&self) -> std::io::Result<()> {
        self.ctx.checkpoint()
    }

    /// (items_done, items_total, bytes_done, bytes_total)
    pub fn counts(&self) -> (u64, u64, u64, u64) {
        (
            self.items_done.load(Ordering::Relaxed),
            self.items_total.load(Ordering::Relaxed),
            self.bytes_done.load(Ordering::Relaxed),
            self.bytes_total.load(Ordering::Relaxed),
        )
    }

    fn emit_end(&self, status: PhaseStatus) {
        let (items_done, items_total, bytes_done, bytes_total) = self.counts();
        self.ctx.sink.emit(ProgressEvent::PhaseEnd {
            phase: self.phase,
            status,
            ts_ms: crate::foundation::time::now_ms(),
            items_done,
            items_total,
            bytes_done,
            bytes_total,
        });
    }

    /// Emit one authoritative, unthrottled boundary. Consuming self makes it impossible for a call
    /// site to announce the same phase end twice; Drop covers early `?` exits as failed/cancelled.
    pub fn finish(mut self) -> std::io::Result<()> {
        self.ended = true;
        let cancelled = self.ctx.ctl.cancelled();
        let status = if cancelled {
            PhaseStatus::Cancelled
        } else {
            PhaseStatus::Completed
        };
        self.emit_end(status);
        if cancelled {
            Err(cancelled_err())
        } else {
            Ok(())
        }
    }

    /// End a phase that returned a handled failure rather than unwinding through `?`.
    pub fn fail(mut self) {
        self.ended = true;
        self.emit_end(PhaseStatus::Failed);
    }

    fn emit_totals(&self, reset: bool) {
        self.ctx.sink.emit(ProgressEvent::Totals {
            phase: self.phase,
            reset,
            ts_ms: crate::foundation::time::now_ms(),
            items_done: self.items_done.load(Ordering::Relaxed),
            items_total: self.items_total.load(Ordering::Relaxed),
            bytes_done: self.bytes_done.load(Ordering::Relaxed),
            bytes_total: self.bytes_total.load(Ordering::Relaxed),
        });
    }
}

impl Drop for PhaseProgress<'_> {
    fn drop(&mut self) {
        if !self.ended {
            let status = if self.ctx.ctl.cancelled() {
                PhaseStatus::Cancelled
            } else {
                PhaseStatus::Failed
            };
            self.emit_end(status);
        }
    }
}
