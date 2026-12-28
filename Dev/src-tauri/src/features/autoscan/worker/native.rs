//! Journal detection, checkpoint continuity, and polling fallback policy.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syncdash::run::watch::roots::Watches;
use syncdash::run::watch::{FullScanReason, RigorPolicy, WatchConfig, WatchTrigger, WorkCoverage};
use syncdash::store::watch::{CheckpointLoad, CheckpointStore};

use super::super::model::{AutoScanBinding, AutoScanDetectionMode, AutoScanTriggerReason};
use super::super::runtime::{AutoScanExecutionServices, WorkerCommand};
use super::super::state::AutoScanShared;
use super::configuration::next_ticket_id;
use super::observation::{
    publish_status, publish_trigger, stop_for_ticket_cursor_exhaustion, TriggerObservation,
};

pub(super) enum NativeExit {
    Stopped,
    PollingRequired { detail: String, next_ticket: u64 },
}

pub(super) fn run(
    app: &tauri::AppHandle,
    generation: u64,
    binding: &AutoScanBinding,
    job: &syncdash::job::SingleTargetJob,
    commands: &crossbeam_channel::Receiver<WorkerCommand>,
    shared: &Arc<Mutex<AutoScanShared>>,
    execution: &AutoScanExecutionServices,
) -> NativeExit {
    let last_ticket = shared.lock().unwrap().status.latest_ticket_id;
    let Some(mut next_ticket) = next_ticket_id(last_ticket) else {
        stop_for_ticket_cursor_exhaustion(app, shared);
        return NativeExit::Stopped;
    };
    let checkpoint = CheckpointStore::for_job(binding.checkpoint_owner());
    let resume = match checkpoint.load() {
        Ok(CheckpointLoad::Valid(position)) => Some(position),
        Ok(CheckpointLoad::Missing) => None,
        Ok(CheckpointLoad::Invalid(reason)) => {
            syncdash::log_warn!("autoscan", "Ignoring invalid watch checkpoint: {reason}");
            None
        }
        Err(error) => {
            syncdash::log_warn!("autoscan", "Cannot read watch checkpoint: {error}");
            None
        }
    };
    // Login and native subscription can block on a server or a busy volume.
    // Stop remains responsive even before the initial subscription is ready.
    let (ready, opening) = crossbeam_channel::bounded(1);
    let initial = resume.clone();
    let selected = job.clone();
    let setup = std::thread::Builder::new()
        .name("syncdash-watch-setup".into())
        .spawn(move || {
            let _ = ready.send(Watches::arm(&selected, initial.as_ref()));
        });
    let Ok(_setup) = setup else {
        return NativeExit::PollingRequired {
            detail: "Unable to start journal worker. Polling both folders.".into(),
            next_ticket,
        };
    };
    let opened = crossbeam_channel::select! {
        recv(commands) -> _ => return NativeExit::Stopped,
        recv(opening) -> result => result.unwrap_or_else(|_| Err(std::io::Error::other("Journal setup stopped"))),
    };
    let mut watcher = match opened {
        Ok(watcher) => watcher,
        Err(error) => {
            return NativeExit::PollingRequired {
                detail: format!(
                    "Could not watch both folders ({error}); polling while SyncDash is open"
                ),
                next_ticket,
            }
        }
    };
    let policy = match binding.rigor.as_str() {
        "quick" => RigorPolicy::Quick,
        "fast" => RigorPolicy::Fast,
        "standard" => RigorPolicy::Standard,
        "paranoid" => RigorPolicy::Paranoid,
        _ => RigorPolicy::Balanced,
    };
    let mut trigger = WatchTrigger::starting_at(policy, WatchConfig::default(), next_ticket);
    if let Some(position) = resume {
        if let Err(error) = trigger.restore_checkpoint(position) {
            syncdash::log_warn!("autoscan", "Cannot restore watch checkpoint: {error}");
        }
    }
    if let Err(error) = trigger.arm(watcher.position()) {
        return NativeExit::PollingRequired {
            detail: format!(
                "Journal returned an invalid cursor ({error}); polling while SyncDash is open"
            ),
            next_ticket,
        };
    }
    let mode = if watcher.remote {
        AutoScanDetectionMode::SshJournal
    } else {
        AutoScanDetectionMode::NativeJournal
    };
    publish_status(app, shared, mode, watcher.detail.clone());

    let interval = binding.interval();
    let mut periodic_deadline = Instant::now() + interval;
    let started = Instant::now();
    let mut retry_not_before = started;
    let mut active_full = None;
    loop {
        let now = Instant::now();
        let until_periodic = periodic_deadline.saturating_duration_since(now);
        let wait = trigger
            .work_deadline_ms()
            .map_or(until_periodic, |deadline| {
                let debounce =
                    Duration::from_millis(deadline).saturating_sub(now.duration_since(started));
                debounce
                    .max(retry_not_before.saturating_duration_since(now))
                    .min(until_periodic)
            });
        if !wait.is_zero() {
            watcher.wait(commands, wait);
        }
        loop {
            match commands.try_recv() {
                Ok(WorkerCommand::Stop) | Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    return NativeExit::Stopped
                }
                Ok(WorkerCommand::VerificationPublished { ticket_id }) => {
                    let completed =
                        trigger.complete_success(ticket_id, |position| checkpoint.save(position));
                    retry_not_before = if let Err(error) = completed {
                        syncdash::log_warn!("autoscan", "AutoScan work was not committed: {error}");
                        Instant::now() + interval
                    } else {
                        Instant::now()
                    };
                    // A full scan longer than the interval must not queue another
                    // scan of its own. Incremental checks never move this deadline.
                    if active_full == Some(ticket_id) {
                        active_full = None;
                        periodic_deadline = Instant::now() + interval;
                    }
                }
                Ok(WorkerCommand::VerificationTerminated { ticket_id }) => {
                    let completed = trigger
                        .complete_failure(ticket_id)
                        .map_err(std::io::Error::other);
                    if let Err(error) = completed {
                        syncdash::log_warn!("autoscan", "AutoScan work was not committed: {error}");
                    }
                    retry_not_before = Instant::now() + interval;
                    if active_full == Some(ticket_id) {
                        active_full = None;
                        periodic_deadline = retry_not_before;
                    }
                }
                Err(crossbeam_channel::TryRecvError::Empty) => break,
            }
        }

        let at_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let observed = watcher.changes().and_then(|changes| {
            if let Some(changes) = changes {
                trigger
                    .observe(changes, at_ms)
                    .map_err(std::io::Error::other)?;
            }
            if Instant::now() >= periodic_deadline {
                if active_full.is_none() {
                    trigger
                        .request_periodic(watcher.position(), at_ms)
                        .map_err(std::io::Error::other)?;
                }
                periodic_deadline = Instant::now() + interval;
            }
            Ok(())
        });
        if let Err(error) = observed {
            return NativeExit::PollingRequired {
                detail: format!("Journal interrupted ({error}). Polling with full scans."),
                next_ticket,
            };
        }
        if Instant::now() < retry_not_before {
            continue;
        }
        let now_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let ticket = match trigger.next_work(now_ms) {
            Ok(Some(ticket)) => ticket,
            Ok(None) => continue,
            Err(error) => {
                return NativeExit::PollingRequired {
                    detail: format!(
                        "Journal orchestration failed ({error}); polling while SyncDash is open"
                    ),
                    next_ticket,
                }
            }
        };
        let reason = match &ticket.coverage {
            WorkCoverage::FullTree {
                reason: FullScanReason::Bootstrap,
            } => AutoScanTriggerReason::Bootstrap,
            WorkCoverage::FullTree {
                reason: FullScanReason::Periodic,
            } => AutoScanTriggerReason::PeriodicVerification,
            WorkCoverage::FullTree {
                reason: FullScanReason::WatchInvalidated(_),
            }
            | WorkCoverage::FullTree {
                reason: FullScanReason::ChangeSetTooLarge { .. },
            } => AutoScanTriggerReason::WatchInvalidated,
            WorkCoverage::FullTree { .. } | WorkCoverage::IncrementalEligible { .. } => {
                AutoScanTriggerReason::FilesystemChange
            }
        };
        let Some(successor_ticket) = next_ticket_id(ticket.id) else {
            stop_for_ticket_cursor_exhaustion(app, shared);
            return NativeExit::Stopped;
        };
        next_ticket = next_ticket.max(successor_ticket);
        if matches!(&ticket.coverage, WorkCoverage::FullTree { .. }) {
            active_full = Some(ticket.id);
        }
        shared.lock().unwrap().coverage = Some((ticket.id, ticket.coverage));
        if !publish_trigger(
            app,
            shared,
            execution,
            binding,
            TriggerObservation {
                generation,
                ticket_id: ticket.id,
                mode,
                reason,
            },
        ) {
            return NativeExit::Stopped;
        }
    }
}
