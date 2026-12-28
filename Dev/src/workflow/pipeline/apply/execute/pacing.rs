//! All directions and workers of one Apply draw from a single payload budget.
//! The adaptive window changes admission only. It never retries a failed op,
//! changes its destination or cancels a worker that already owns a stage.

use std::io;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::fs::vfs::Vfs;

pub(in crate::pipeline::apply) struct Budget {
    rate: Option<u64>,
    next: Mutex<Instant>,
}

impl Budget {
    pub(in crate::pipeline::apply) fn new(source: &dyn Vfs, target: &dyn Vfs) -> Self {
        Self {
            rate: source
                .payload_limit()
                .into_iter()
                .chain(target.payload_limit())
                .min(),
            next: Mutex::new(Instant::now()),
        }
    }

    pub(super) fn block_size(&self, requested: usize) -> usize {
        self.rate.map_or(requested, |rate| {
            requested.min((rate / 8).clamp(1024, 512 * 1024) as usize)
        })
    }

    pub(super) fn charge(
        &self,
        bytes: u64,
        mut check: impl FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        let Some(rate) = self.rate.filter(|_| bytes > 0) else {
            return Ok(());
        };
        let deadline = {
            let mut slot = self.next.lock().unwrap();
            let duration = Duration::from_secs_f64(bytes as f64 / rate as f64);
            *slot = (*slot).max(Instant::now()) + duration;
            *slot
        };
        loop {
            check()?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            std::thread::park_timeout(remaining.min(Duration::from_millis(50)));
        }
    }
}

struct Window {
    limit: usize,
    active: usize,
    successes: usize,
    latency: Option<Duration>,
}

pub(super) struct Admission {
    ceiling: usize,
    adaptive: bool,
    state: Mutex<Window>,
    available: Condvar,
}

impl Admission {
    pub(super) fn new(ceiling: usize, adaptive: bool) -> Self {
        Self {
            ceiling,
            adaptive,
            state: Mutex::new(Window {
                limit: ceiling.min(4),
                active: 0,
                successes: 0,
                latency: None,
            }),
            available: Condvar::new(),
        }
    }

    pub(super) fn enter(&self) -> Permit<'_> {
        let mut window = self.state.lock().unwrap();
        while window.active >= window.limit {
            window = self.available.wait(window).unwrap();
        }
        window.active += 1;
        Permit {
            admission: self,
            started: Instant::now(),
            ok: false,
        }
    }

    fn leave(&self, ok: bool, elapsed: Duration) {
        let mut w = self.state.lock().unwrap();
        w.active -= 1;
        if !self.adaptive {
            self.available.notify_one();
            return;
        }
        let typical = w.latency.unwrap_or(elapsed);
        let congested = elapsed > (typical * 3).max(Duration::from_millis(250));
        if !ok || congested {
            w.limit = w.limit.div_ceil(2);
            w.successes = 0;
        } else {
            w.successes += 1;
            if w.successes >= w.limit * 2 {
                w.limit = (w.limit + 1).min(self.ceiling);
                w.successes = 0;
            }
        }
        if ok {
            w.latency = Some((typical * 7 + elapsed) / 8);
        }
        self.available.notify_all();
    }
}

pub(super) struct Permit<'a> {
    admission: &'a Admission,
    started: Instant,
    pub(super) ok: bool,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.admission.leave(self.ok, self.started.elapsed());
    }
}
