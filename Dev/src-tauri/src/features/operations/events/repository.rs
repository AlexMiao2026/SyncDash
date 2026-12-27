use std::collections::VecDeque;
use std::sync::Mutex;

use syncdash::model::event::ProgressEvent;

use crate::contracts::events::{RunEventDto, RunEventPurposeDto};

const MAX_REPLAY_DIAGNOSTICS: usize = 256;

#[derive(Default)]
struct RunEventStore {
    run_id: Option<u64>,
    purpose: Option<RunEventPurposeDto>,
    next_sequence: u64,
    events: VecDeque<RunEventDto>,
    diagnostics: usize,
}

#[derive(Default)]
pub(crate) struct RunEventRepository(Mutex<RunEventStore>);

impl RunEventRepository {
    pub(super) fn record(
        &self,
        run_id: u64,
        purpose: RunEventPurposeDto,
        ev: ProgressEvent,
    ) -> RunEventDto {
        let mut store = self.0.lock().unwrap();
        if store.run_id != Some(run_id) {
            store.run_id = Some(run_id);
            store.purpose = Some(purpose);
            store.events.clear();
            store.diagnostics = 0;
        }
        store.next_sequence = store.next_sequence.saturating_add(1);
        let event = RunEventDto {
            sequence: store.next_sequence,
            run_id,
            purpose,
            ev,
        };
        compact_for(&mut store.events, &event.ev);
        if replayable(&event.ev) {
            if diagnostic(&event.ev) {
                if store.diagnostics == MAX_REPLAY_DIAGNOSTICS {
                    // Phase compaction never removes diagnostics. Evict just the oldest one.
                    let oldest = store
                        .events
                        .iter()
                        .position(|item| diagnostic(&item.ev))
                        .expect("the replay buffer contains its counted diagnostics");
                    store.events.remove(oldest);
                } else {
                    store.diagnostics += 1;
                }
            }
            store.events.push_back(event.clone());
        }
        event
    }

    pub(crate) fn replay(
        &self,
        purpose: RunEventPurposeDto,
        after_sequence: u64,
    ) -> Vec<RunEventDto> {
        let store = self.0.lock().unwrap();
        if store.purpose != Some(purpose) {
            return Vec::new();
        }
        store
            .events
            .iter()
            .filter(|event| event.sequence > after_sequence)
            .cloned()
            .collect()
    }
}

fn replayable(ev: &ProgressEvent) -> bool {
    !matches!(
        ev,
        ProgressEvent::ItemResult { .. }
            | ProgressEvent::Log {
                level: syncdash::model::event::LogLevel::Info,
                ..
            }
    )
}

fn compact_for(events: &mut VecDeque<RunEventDto>, next: &ProgressEvent) {
    match next {
        // Keep the latest snapshot per active file and at most one finished
        // file. Thousands of completed copies must not grow window replay.
        ProgressEvent::Transfer { side, path, state, .. } => events.retain(|event| {
            !matches!(&event.ev, ProgressEvent::Transfer {
                side: old_side, path: old_path, state: old_state, ..
            } if (state.terminal() && old_state.terminal()) || (old_side == side && old_path == path))
        }),
        ProgressEvent::SshReconnect { side, .. } => events.retain(|event| {
            !matches!(&event.ev, ProgressEvent::SshReconnect { side: old, .. } if old == side)
        }),
        ProgressEvent::Progress { phase, .. } => events.retain(|event| {
            !matches!(&event.ev, ProgressEvent::Progress { phase: old, .. } if old == phase)
        }),
        ProgressEvent::Totals { phase, .. } => events.retain(|event| {
            !matches!(
                &event.ev,
                ProgressEvent::Progress { phase: old, .. }
                    | ProgressEvent::Totals { phase: old, .. }
                    if old == phase
            )
        }),
        // A reconnect during a later pause needs the cumulative time from the last resume.
        ProgressEvent::Paused { .. } => {
            events.retain(|event| !matches!(&event.ev, ProgressEvent::Paused { .. }))
        }
        ProgressEvent::Resumed { .. } => events.retain(|event| {
            !matches!(&event.ev, ProgressEvent::Paused { .. } | ProgressEvent::Resumed { .. })
        }),
        _ => {}
    }
}

fn diagnostic(ev: &ProgressEvent) -> bool {
    matches!(
        ev,
        ProgressEvent::Error { .. }
            | ProgressEvent::Log {
                level: syncdash::model::event::LogLevel::Warn
                    | syncdash::model::event::LogLevel::Error,
                ..
            }
    )
}

#[cfg(test)]
mod tests {
    use syncdash::model::event::{Phase, ProgressEvent};

    use super::*;

    #[test]
    fn diagnostic_limit_preserves_control_events_and_resets_per_run() {
        let repository = RunEventRepository::default();
        let purpose = RunEventPurposeDto::Apply;
        repository.record(1, purpose, ProgressEvent::Paused { ts_ms: 1 });
        let warning = |ts_ms| ProgressEvent::Log {
            ts_ms,
            level: syncdash::model::event::LogLevel::Warn,
            scope: "apply".into(),
            message: "unread".into(),
        };
        for timestamp in 0..(MAX_REPLAY_DIAGNOSTICS as u64 + 3) {
            repository.record(1, purpose, warning(timestamp));
        }
        let replay = repository.replay(purpose, 0);
        assert_eq!(replay.len(), MAX_REPLAY_DIAGNOSTICS + 1);
        assert!(matches!(replay[0].ev, ProgressEvent::Paused { .. }));
        assert!(matches!(replay[1].ev, ProgressEvent::Log { ts_ms: 3, .. }));
        repository.record(2, purpose, warning(1));
        assert_eq!(repository.replay(purpose, 0).len(), 1);
    }

    #[test]
    fn replay_bounds_transfer_history_and_restores_independent_ssh_roots() {
        use syncdash::model::event::{TransferDirection, TransferState};
        use syncdash::model::plan::Side;
        let repository = RunEventRepository::default();
        let purpose = RunEventPurposeDto::Apply;
        let transfer = |path: &str, state| ProgressEvent::Transfer {
            ts_ms: 23,
            path: path.to_owned(),
            state,
            side: Side::Target,
            direction: TransferDirection::Upload,
            size: 50_000_000_000,
            position: 10_000_000_000,
            payload: 20,
            reused: 19,
            resumed_at: Some(9_999_999_961),
        };
        repository.record(
            11,
            purpose,
            transfer("still live", TransferState::Transferring),
        );
        for n in 0..4_096 {
            repository.record(
                11,
                purpose,
                transfer(&n.to_string(), TransferState::Complete),
            );
        }
        assert_eq!(repository.replay(purpose, 0).len(), 2);
        let last = repository.record(11, purpose, transfer("new", TransferState::Matching));
        for attempt in 1..=30 {
            for side in [Side::Source, Side::Target] {
                repository.record(
                    11,
                    purpose,
                    ProgressEvent::SshReconnect {
                        ts_ms: 30,
                        side,
                        attempt,
                        delay_ms: Some(250),
                        diagnostic: None,
                    },
                );
            }
        }
        repository.record(
            11,
            purpose,
            ProgressEvent::SshReconnect {
                ts_ms: 31,
                side: Side::Source,
                attempt: 30,
                delay_ms: None,
                diagnostic: None,
            },
        );
        let replay = repository.replay(purpose, 0);
        assert_eq!(replay.len(), 5);
        assert!(matches!(&replay[0].ev, ProgressEvent::Transfer {
            resumed_at: Some(9_999_999_961), path, .. } if path == "still live"));
        assert!(matches!(&replay[1].ev, ProgressEvent::Transfer {
            state: TransferState::Complete, path, .. } if path == "4095"));
        assert_eq!(repository.replay(purpose, last.sequence).len(), 2);
        assert!(matches!(
            &replay[3].ev,
            ProgressEvent::SshReconnect {
                side: Side::Target,
                attempt: 30,
                delay_ms: Some(250),
                ..
            }
        ));
        assert!(matches!(
            &replay[4].ev,
            ProgressEvent::SshReconnect {
                side: Side::Source,
                delay_ms: None,
                ..
            }
        ));
    }

    #[test]
    fn replay_during_a_second_pause_preserves_cumulative_time() {
        let repository = RunEventRepository::default();
        let purpose = RunEventPurposeDto::Apply;
        repository.record(1, purpose, ProgressEvent::Paused { ts_ms: 10 });
        let resume = repository.record(
            1,
            purpose,
            ProgressEvent::Resumed {
                ts_ms: 30,
                paused_ms: 20,
            },
        );
        repository.record(1, purpose, ProgressEvent::Paused { ts_ms: 50 });
        let paused = repository.replay(purpose, 0);
        assert_eq!(paused.len(), 2);
        assert!(matches!(
            &paused[0].ev,
            ProgressEvent::Resumed { paused_ms: 20, .. }
        ));
        assert!(matches!(&paused[1].ev, ProgressEvent::Paused { ts_ms: 50 }));
        assert_eq!(repository.replay(purpose, resume.sequence).len(), 1);

        repository.record(
            1,
            purpose,
            ProgressEvent::Resumed {
                ts_ms: 60,
                paused_ms: 30,
            },
        );
        let resumed = repository.replay(purpose, 0);
        assert_eq!(resumed.len(), 1);
        assert!(matches!(
            &resumed[0].ev,
            ProgressEvent::Resumed { paused_ms: 30, .. }
        ));
    }

    #[test]
    fn replay_is_run_scoped_and_coalesces_progress_without_losing_boundaries() {
        let repository = RunEventRepository::default();
        repository.record(
            1,
            RunEventPurposeDto::Compare,
            ProgressEvent::PhaseStart {
                phase: Phase::ScanSource,
                ts_ms: 1,
                label: None,
                items_total: 0,
                bytes_total: 0,
            },
        );
        for done in [1, 2] {
            repository.record(
                1,
                RunEventPurposeDto::Compare,
                ProgressEvent::Progress {
                    phase: Phase::ScanSource,
                    ts_ms: done,
                    items_done: done,
                    items_total: 2,
                    bytes_done: done,
                    bytes_total: 2,
                    current_path: format!("{done}.txt"),
                },
            );
        }
        let replay = repository.replay(RunEventPurposeDto::Compare, 0);
        assert_eq!(replay.len(), 2);
        assert!(matches!(&replay[0].ev, ProgressEvent::PhaseStart { .. }));
        assert!(matches!(
            &replay[1].ev,
            ProgressEvent::Progress { items_done: 2, .. }
        ));
        assert!(repository.replay(RunEventPurposeDto::Apply, 0).is_empty());
        repository.record(
            2,
            RunEventPurposeDto::Apply,
            ProgressEvent::Paused { ts_ms: 3 },
        );
        assert!(repository.replay(RunEventPurposeDto::Compare, 0).is_empty());
        let next_run = repository.replay(RunEventPurposeDto::Apply, 0);
        assert_eq!(next_run.len(), 1);
        assert!(next_run[0].sequence > replay[1].sequence);
        assert!(repository
            .replay(RunEventPurposeDto::Apply, next_run[0].sequence)
            .is_empty());
    }
}
