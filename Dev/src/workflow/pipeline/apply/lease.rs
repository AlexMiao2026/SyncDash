//! Root-lock ownership monitoring across the complete mutation phase.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::fs::local_root::LocalRoot;
use crate::fs::lock::RootLock;
use crate::fs::vfs::Vfs;
use crate::model::plan::Side;
use crate::obs::progress::{PhaseProgress, RunCtx};

pub(super) struct ApplyLeaseGuard {
    locks: (RootLock, RootLock),
    source_lost: std::sync::Arc<AtomicBool>,
    target_lost: std::sync::Arc<AtomicBool>,
    stop_watcher: std::sync::Arc<AtomicBool>,
    loss_announced: std::sync::Arc<AtomicBool>,
    ctx: RunCtx,
    watcher: Option<std::thread::JoinHandle<()>>,
}

pub(super) fn recovery_store(
    source: &dyn Vfs,
    target: &dyn Vfs,
) -> std::io::Result<Option<LocalRoot>> {
    let directory = if [source, target]
        .iter()
        .any(|vfs| vfs.caps().protocol == "sftp")
    {
        "sftp-recovery"
    } else if source.local_root().is_some() && target.local_root().is_some() {
        "local-recovery"
    } else {
        return Ok(None);
    };
    let path = crate::foundation::dirs::data_dir().join(directory);
    let ancestor = path
        .ancestors()
        .find(|p| p.exists())
        .ok_or_else(|| std::io::Error::other("cannot locate the Apply recovery directory"))?
        .canonicalize()?;
    for local in [source, target].into_iter().filter_map(Vfs::local_root) {
        if ancestor.starts_with(local.display_path().canonicalize()?) {
            return Err(std::io::Error::other(
                "Apply recovery storage must be outside the sync roots",
            ));
        }
    }
    LocalRoot::create(path).map(Some)
}

fn lease_loss_error() -> std::io::Error {
    std::io::Error::other("root lock ownership was lost; apply stopped before the next mutation")
}

/// Count a failed release and ownership loss on the same root only once.
pub(super) fn finish_root(lock: &mut RootLock, side: Side, pp: &PhaseProgress<'_>) -> u64 {
    if let Err(error) = lock.finish() {
        let side = side.as_str();
        let message = format!("could not release the {side} root lock: {error}");
        eprintln!("ERR  {message}");
        pp.error("", "release-lock", side, &message);
        return 1;
    }
    u64::from(lock.lease_lost())
}

#[cfg(test)]
#[test]
fn only_scheduled_reconnects_yield_and_unknown_writes_block_retry() {
    let ctl = crate::obs::progress::RunCtl::new();
    ctl.reconnect_pending();
    assert!(!ctl.cancelled());
    ctl.schedule_background();
    ctl.reconnect_pending();
    assert!(ctl.cancelled() && ctl.retry_offline());
    ctl.require_review();
    assert!(!ctl.retry_offline());
}

impl ApplyLeaseGuard {
    pub(super) fn new(source: RootLock, target: RootLock, ctx: &RunCtx) -> Self {
        let source_lost = source.lease_loss_signal();
        let target_lost = target.lease_loss_signal();
        let stop_watcher = std::sync::Arc::new(AtomicBool::new(false));
        let loss_announced = std::sync::Arc::new(AtomicBool::new(false));
        let watcher_source = source_lost.clone();
        let watcher_target = target_lost.clone();
        let watcher_stop = stop_watcher.clone();
        let watcher_announced = loss_announced.clone();
        let watcher_ctx = ctx.clone();
        let reconnect_stops = [source.guard.stop.clone(), target.guard.stop.clone()];
        for (stop, side) in reconnect_stops.iter().zip([Side::Source, Side::Target]) {
            let sink = ctx.sink.clone();
            let control = ctx.ctl.clone();
            stop.monitor(move |attempt, delay_ms, diagnostic| {
                if delay_ms.is_some() {
                    control.reconnect_pending();
                }
                sink.emit(crate::model::event::ProgressEvent::SshReconnect {
                    ts_ms: crate::foundation::time::now_ms(),
                    side: side.clone(),
                    attempt,
                    delay_ms,
                    diagnostic: Some(diagnostic),
                });
            });
        }
        let watcher = std::thread::spawn(move || {
            while !watcher_stop.load(Ordering::Acquire) {
                let lost = watcher_source.load(Ordering::Acquire)
                    || watcher_target.load(Ordering::Acquire);
                if lost || watcher_ctx.ctl.cancelled() {
                    for stop in &reconnect_stops {
                        stop.request();
                    }
                    watcher_ctx.ctl.set_paused(false);
                    if !lost {
                        break;
                    }
                    if !watcher_announced.swap(true, Ordering::AcqRel) {
                        watcher_ctx.log(
                            crate::model::event::LogLevel::Error,
                            "apply",
                            "root lock ownership was lost; stopping before further mutations",
                        );
                    }
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        Self {
            locks: (source, target),
            source_lost,
            target_lost,
            stop_watcher,
            loss_announced,
            ctx: ctx.clone(),
            watcher: Some(watcher),
        }
    }

    pub(super) fn recovery(&self) -> Option<(&LocalRoot, &str, &str)> {
        let (root, source) = self.locks.0.recovery()?;
        let (_, target) = self.locks.1.recovery()?;
        Some((root, source, target))
    }

    pub(super) fn generations(&self) -> [u64; 2] {
        [self.locks.0.generation(), self.locks.1.generation()]
    }

    pub(super) fn lost(&self) -> bool {
        self.source_lost.load(Ordering::Acquire) || self.target_lost.load(Ordering::Acquire)
    }

    fn announce_loss(&self) {
        self.ctx.ctl.set_paused(false);
        if !self.loss_announced.swap(true, Ordering::AcqRel) {
            self.ctx.log(
                crate::model::event::LogLevel::Error,
                "apply",
                "root lock ownership was lost; stopping before further mutations",
            );
        }
    }

    pub(super) fn checkpoint(&self, pp: &PhaseProgress<'_>) -> std::io::Result<()> {
        if self.lost() {
            self.announce_loss();
            return Err(lease_loss_error());
        }
        pp.checkpoint()?;
        if self.lost() {
            self.announce_loss();
            return Err(lease_loss_error());
        }
        Ok(())
    }

    pub(super) fn check_before_mutation(&self) -> std::io::Result<()> {
        if !self.locks.0.verify_lease_identity() || !self.locks.1.verify_lease_identity() {
            self.announce_loss();
            Err(lease_loss_error())
        } else {
            Ok(())
        }
    }

    /// Finish both roots before Apply reports success and permits archive refresh.
    pub(super) fn finish(mut self, pp: &PhaseProgress<'_>) -> u64 {
        let source_errors = finish_root(&mut self.locks.0, Side::Source, pp);
        let target_errors = finish_root(&mut self.locks.1, Side::Target, pp);
        if self.lost() {
            self.announce_loss();
        }
        source_errors + target_errors
    }
}

impl Drop for ApplyLeaseGuard {
    fn drop(&mut self) {
        self.stop_watcher.store(true, Ordering::Release);
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}
