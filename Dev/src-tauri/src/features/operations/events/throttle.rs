use std::sync::atomic::{AtomicU64, Ordering};

use syncdash::model::event::Phase;

fn phase_slot(phase: Phase) -> usize {
    match phase {
        Phase::ScanSource => 0,
        Phase::ScanTarget => 1,
        Phase::Compare => 2,
        Phase::Apply => 3,
        Phase::Pack => 4,
        Phase::Ship => 5,
        Phase::Refresh => 6,
        Phase::Archive => 7,
    }
}

pub(super) struct ProgressThrottle {
    last_ms: [AtomicU64; 8],
}

impl Default for ProgressThrottle {
    fn default() -> Self {
        Self {
            last_ms: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }
}

impl ProgressThrottle {
    pub(super) fn allows(&self, phase: Phase, ts_ms: u64) -> bool {
        let slot = &self.last_ms[phase_slot(phase)];
        let mut last = slot.load(Ordering::Relaxed);
        while ts_ms.saturating_sub(last) >= 100 {
            match slot.compare_exchange_weak(last, ts_ms, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return true,
                Err(observed) => last = observed,
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_phases_are_throttled_independently() {
        let throttle = ProgressThrottle::default();
        assert!(throttle.allows(Phase::ScanSource, 1_000));
        assert!(throttle.allows(Phase::ScanTarget, 1_001));
        assert!(!throttle.allows(Phase::ScanSource, 1_050));
        assert!(throttle.allows(Phase::ScanSource, 1_100));
    }

    #[test]
    fn stale_timestamps_do_not_move_the_interval_backwards() {
        let throttle = ProgressThrottle::default();
        assert!(!throttle.allows(Phase::Apply, 99));
        assert!(throttle.allows(Phase::Apply, 100));
        assert!(!throttle.allows(Phase::Apply, 1));
        assert!(!throttle.allows(Phase::Apply, 199));
        assert!(throttle.allows(Phase::Apply, 200));
    }

    #[test]
    fn simultaneous_events_claim_a_phase_interval_once() {
        let throttle = ProgressThrottle::default();
        let start = std::sync::Barrier::new(4);
        let accepted = std::thread::scope(|scope| {
            let workers = [(); 4].map(|_| {
                scope.spawn(|| {
                    start.wait();
                    throttle.allows(Phase::Compare, 1_000)
                })
            });
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .filter(|&allowed| allowed)
                .count()
        });
        assert_eq!(accepted, 1);
    }
}
