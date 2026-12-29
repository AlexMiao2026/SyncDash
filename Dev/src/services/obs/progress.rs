//! Pipeline-wide progress, cancellation, and pause control.
//!
//! Counters are monotonic; terminal and total events are exact. Periodic snapshots are throttled,
//! while rate, ETA, and percentage remain UI-derived. Cancellation uses
//! `io::ErrorKind::Interrupted`; pause stays cooperative so the active root lease remains alive.

mod control;
mod phase;

use crate::model::event::{LogLevel, Phase, ProgressEvent};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;

pub trait ProgressSink: Send + Sync {
    fn emit(&self, ev: ProgressEvent);

    /// Fan-out checks interest before copying an event with owned paths or diagnostic text.
    fn wants_event(&self, event: &ProgressEvent) -> bool {
        !matches!(event, ProgressEvent::Progress { .. }) || self.wants_progress()
    }

    fn wants_progress(&self) -> bool {
        true
    }
}

pub struct NullSink;
impl ProgressSink for NullSink {
    fn emit(&self, _ev: ProgressEvent) {}

    fn wants_event(&self, _event: &ProgressEvent) -> bool {
        false
    }

    fn wants_progress(&self) -> bool {
        false
    }
}

/// Any thread-safe event closure can be used as a sink.
impl<F: Fn(ProgressEvent) + Send + Sync> ProgressSink for F {
    fn emit(&self, ev: ProgressEvent) {
        self(ev)
    }
}

type Slot = std::sync::RwLock<Option<Arc<dyn ProgressSink>>>;
static CURRENT: std::sync::OnceLock<Slot> = std::sync::OnceLock::new();

fn slot() -> &'static Slot {
    CURRENT.get_or_init(|| std::sync::RwLock::new(None))
}

/// Install the "current run" sink; when the guard lands the sink is removed and the previous one restored.
///
/// **Must be RAII**: leaking the guard cross-contaminates the next run's log directory.
/// The desktop's `RunLifecycle` permits one active-run lease and the CLI runs `run --all`
/// sequentially, so a process-wide single slot is safe.
#[must_use = "the sink is removed the moment the guard lands — bind it to the run's lifetime"]
pub struct SinkGuard {
    prev: Option<Arc<dyn ProgressSink>>,
}

/// The current sink, if any. `run::history::Recorder` uses it to thread the **existing** sink into its own
/// MultiSink — capturing to file during a run is **layered on top of**, not a replacement for, what
/// is already there: the StderrSink the CLI installs at process start must keep talking during apply.
pub fn current() -> Option<Arc<dyn ProgressSink>> {
    slot().read().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn install(sink: Arc<dyn ProgressSink>) -> SinkGuard {
    let mut g = slot().write().unwrap_or_else(|e| e.into_inner());
    let prev = g.take();
    *g = Some(sink);
    SinkGuard { prev }
}

impl Drop for SinkGuard {
    fn drop(&mut self) {
        let mut g = slot().write().unwrap_or_else(|e| e.into_inner());
        *g = self.prev.take();
    }
}

/// Cooperative run control. Tauri/CLI hold the Arc; engine loops respond at checkpoints.
#[derive(Default)]
pub struct RunCtl {
    pub cancel: AtomicBool,
    scheduled: AtomicBool,
    offline: AtomicBool,
    uncertain: AtomicBool,
    pub paused: AtomicBool,
    paused_since_ms: AtomicU64,
    paused_total_ms: AtomicU64,
    /// With N worker threads blocked at once, Paused/Resumed are each emitted exactly once (CAS dedup)
    pause_announced: AtomicBool,
}

pub fn cancelled_err() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled by user")
}

pub fn is_cancelled(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::Interrupted
}

/// Display and navigation hints. Root identity and lease evidence remain
/// the only authority for detecting and adopting a partial transfer.
pub(crate) struct RunLabel {
    pub name: String,
    pub job_id: Option<String>,
    pub target_index: Option<usize>,
}

/// Everything an engine function needs to carry around. Cloning shares the
/// control, event sink and any recorded run label.
#[derive(Clone)]
pub struct RunCtx {
    pub ctl: Arc<RunCtl>,
    pub sink: Arc<dyn ProgressSink>,
    pub(crate) label: Option<Arc<RunLabel>>,
}

impl RunCtx {
    /// No-UI case: no cancel, no pause — every thin shim over an old signature uses this.
    ///
    /// Events go into the void, but **diagnostics do not**: the sink picks up the process's ambient
    /// sink (the StderrSink the CLI installs at startup) and only falls back to NullSink when none is
    /// installed. "No interface" does not mean "no need to talk" — this used to hard-code NullSink,
    /// which is exactly how the mount-point warning during a CLI compare got lost.
    pub fn null() -> RunCtx {
        RunCtx {
            ctl: RunCtl::new(),
            sink: current().unwrap_or_else(|| Arc::new(NullSink)),
            label: None,
        }
    }
    pub fn new(ctl: Arc<RunCtl>, sink: Arc<dyn ProgressSink>) -> RunCtx {
        RunCtx {
            ctl,
            sink,
            label: None,
        }
    }

    /// A context whose sink records every event, for tests that assert on the emitted stream.
    /// Owned here so the recording rule stays one definition rather than one per test module.
    #[cfg(test)]
    pub(crate) fn collecting() -> (RunCtx, Arc<std::sync::Mutex<Vec<ProgressEvent>>>) {
        RunCtx::collecting_with(RunCtl::new())
    }

    /// The same recording sink over a caller-supplied control, for tests that pre-cancel the run
    /// or hold the control to cancel it later.
    #[cfg(test)]
    pub(crate) fn collecting_with(
        ctl: Arc<RunCtl>,
    ) -> (RunCtx, Arc<std::sync::Mutex<Vec<ProgressEvent>>>) {
        let events: Arc<std::sync::Mutex<Vec<ProgressEvent>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = events.clone();
        let sink = move |event: ProgressEvent| {
            recorded
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(event);
        };
        (RunCtx::new(ctl, Arc::new(sink)), events)
    }

    /// Emit one line of pipeline narration. Use this wherever ctx is in hand; where it is not
    /// (trash / version / lock), the `logging::log_*!` macros reach the same bus via the process registry.
    pub fn log(&self, level: LogLevel, scope: &str, message: impl Into<String>) {
        self.sink.emit(ProgressEvent::Log {
            ts_ms: crate::foundation::time::now_ms(),
            level,
            scope: scope.to_string(),
            message: message.into(),
        });
    }
}

/// Result of an apply-class run (the old tuple interface goes through into_tuple)
#[derive(Clone, Copy, Debug, Default)]
pub struct ApplyOutcome {
    pub done: u64,
    pub skipped: u64,
    pub errors: u64,
    pub bytes_copied: u64,
    pub cancelled: bool,
}

impl ApplyOutcome {
    pub fn into_tuple(self) -> (u64, u64, u64) {
        (self.done, self.skipped, self.errors)
    }

    /// Emit this run's one terminal event and return the outcome it reported.
    ///
    /// Every apply invocation has exactly one Summary, including failures that never reach
    /// `Phase::Apply`. The progress window derives its running state from this boundary: without
    /// it a refused run keeps spinning after the engine has already released the run slot.
    ///
    /// The rule lives on the type that owns the counters so both lanes must pass through it. It
    /// was previously written out once per lane, which is one place too many for "exactly one".
    ///
    /// The cancellation fold is applied here rather than by the caller. `|=` makes it idempotent,
    /// so a lane that already folded its own cancellation loses nothing.
    pub fn finish(mut self, ctx: &RunCtx, started: std::time::Instant) -> Self {
        self.cancelled |= ctx.ctl.cancelled();
        ctx.sink.emit(crate::model::event::ProgressEvent::Summary {
            ts_ms: crate::foundation::time::now_ms(),
            done: self.done,
            skipped: self.skipped,
            errors: self.errors,
            bytes_done: self.bytes_copied,
            elapsed_ms: started.elapsed().as_millis() as u64,
            paused_ms: ctx.ctl.paused_total_ms(),
            cancelled: self.cancelled,
        });
        self
    }
}

/// Single-phase counters plus emitter. Worker threads only borrow &self (everything inside is atomic).
pub struct PhaseProgress<'a> {
    ctx: &'a RunCtx,
    phase: Phase,
    ended: bool,
    items_done: AtomicU64,
    items_total: AtomicU64,
    bytes_done: AtomicU64,
    bytes_total: AtomicU64,
    last_progress_ms: AtomicU64,
}

#[cfg(test)]
mod tests;
