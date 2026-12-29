//! Cooperative cancellation and pause accounting for all workers in one run.
use super::{cancelled_err, RunCtl, RunCtx};
use crate::model::event::ProgressEvent;
use std::sync::atomic::Ordering;
use std::sync::Arc;

impl RunCtl {
    pub fn new() -> Arc<RunCtl> {
        Arc::new(RunCtl::default())
    }
    pub fn schedule_background(&self) {
        self.scheduled.store(true, Ordering::Release);
    }

    pub(crate) fn scheduled(&self) -> bool {
        self.scheduled.load(Ordering::Acquire)
    }

    pub(crate) fn reconnect_pending(&self) {
        if self.scheduled.load(Ordering::Acquire) && !self.cancelled() {
            self.offline.store(true, Ordering::Release);
            self.request_cancel();
        }
    }

    pub(crate) fn require_review(&self) {
        self.uncertain.store(true, Ordering::Release);
    }

    pub fn retry_offline(&self) -> bool {
        self.offline.load(Ordering::Acquire) && !self.uncertain.load(Ordering::Acquire)
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn paused_total_ms(&self) -> u64 {
        self.paused_total_ms.load(Ordering::SeqCst)
    }
}

impl RunCtx {
    /// Cooperation point: cancel → Err(Interrupted); pause → a 100ms nap loop (Paused/Resumed emitted once each, CAS-deduped).
    /// PhaseProgress::checkpoint delegates here; the peer pipeline's between-stage cooperation points (no counter context) use it directly.
    pub fn checkpoint(&self) -> std::io::Result<()> {
        let ctl = &self.ctl;
        if ctl.cancel.load(Ordering::Relaxed) {
            return Err(cancelled_err());
        }
        if ctl.paused.load(Ordering::Relaxed) {
            if !ctl.pause_announced.swap(true, Ordering::SeqCst) {
                ctl.paused_since_ms
                    .store(crate::foundation::time::now_ms(), Ordering::SeqCst);
                self.sink.emit(ProgressEvent::Paused {
                    ts_ms: crate::foundation::time::now_ms(),
                });
            }
            while ctl.paused.load(Ordering::Relaxed) {
                if ctl.cancel.load(Ordering::Relaxed) {
                    return Err(cancelled_err());
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            if ctl.pause_announced.swap(false, Ordering::SeqCst) {
                let since = ctl.paused_since_ms.swap(0, Ordering::SeqCst);
                if since > 0 {
                    let dur = crate::foundation::time::now_ms().saturating_sub(since);
                    ctl.paused_total_ms.fetch_add(dur, Ordering::SeqCst);
                }
                self.sink.emit(ProgressEvent::Resumed {
                    ts_ms: crate::foundation::time::now_ms(),
                    paused_ms: ctl.paused_total_ms.load(Ordering::SeqCst),
                });
            }
        }
        Ok(())
    }
}
