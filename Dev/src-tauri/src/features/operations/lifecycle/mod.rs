//! Process-wide lifecycle for run preparation, progress-launch reservation, and engine control.

mod control;
pub(crate) mod lease;
pub(crate) mod model;
mod preparation;
pub(crate) mod progress_window;
mod reservation;
mod state;

#[cfg(test)]
mod tests;

use std::sync::Mutex;

use self::state::LifecycleState;

/// Keep active-run, command and progress-launch decisions under one lock.
#[derive(Default)]
pub(crate) struct RunLifecycle {
    state: Mutex<LifecycleState>,
}
