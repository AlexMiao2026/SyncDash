//! Sleep on schedule changes or the next due time. Waiting for another
//! desktop operation never consumes the job or freezes its controls.
use super::{model, ActiveJob, Queue, QueueStatus, RunLifecycle};
use crate::features::operations::lifecycle::lease::RunCommandLease;
use std::{sync::Arc, time::Duration};
use syncdash::foundation::time::now_ms;
use tauri::Manager;

impl Queue {
    pub(crate) fn start(self: &Arc<Self>, app: tauri::AppHandle) {
        let owner = self.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("syncdash-queue".into())
            .spawn(move || {
                if let Err(error) = owner.run(&app) {
                    syncdash::log_error!("queue", "Background scheduling stopped: {error}");
                    owner.state.lock().unwrap().store = Err(error);
                    Self::notify(&app);
                }
            })
        {
            self.state.lock().unwrap().store = Err(error.to_string());
        }
    }

    fn run(&self, app: &tauri::AppHandle) -> Result<(), String> {
        let lifecycle = app.state::<Arc<RunLifecycle>>();
        while let Some((job, command)) = self.take_due(&lifecycle)? {
            Self::notify(app);
            let result = job.execute(app, &command);
            let mut state = self.state.lock().unwrap();
            let offline = state.control.take().is_some_and(|ctl| ctl.retry_offline());
            let outcome = match result {
                _ if offline => model::Outcome::Retry(
                    "Offline. Saved transfers will resume after a fresh Compare in one minute."
                        .into(),
                ),
                Ok(outcome) => outcome,
                Err(_) if job.transient.get() => model::Outcome::Retry(
                    "Connection interrupted. Retrying with a fresh Compare in one minute.".into(),
                ),
                Err(reason) => model::Outcome::Review(reason),
            };
            let mut next = state.entries.clone();
            if let Some(entry) = next.iter_mut().find(|entry| job.owns(entry)) {
                model::complete(entry, outcome, now_ms())?;
                state.commit(next)?;
            }
            drop(command);
            drop(state);
            Self::notify(app);
        }
        Ok(())
    }

    pub(super) fn take_due(
        &self,
        lifecycle: &Arc<RunLifecycle>,
    ) -> Result<Option<(ActiveJob<'_>, RunCommandLease)>, String> {
        let mut state = self.state.lock().unwrap();
        loop {
            if state.closing || state.store.is_err() {
                return Ok(None);
            }
            if state.options.paused {
                state = self.changed.wait(state).unwrap();
                continue;
            }
            let now = now_ms();
            let delay = if let Some(index) = model::next(&state.entries, now) {
                if let Some(command) = lifecycle.background_command() {
                    let mut next = state.entries.clone();
                    model::claim(&mut next[index])?;
                    let entry = next[index].clone();
                    state.commit(next)?;
                    return Ok(Some((
                        ActiveJob {
                            queue: self,
                            entry,
                            transient: std::cell::Cell::new(false),
                        },
                        command,
                    )));
                }
                Some(2_000)
            } else {
                state
                    .entries
                    .iter()
                    .filter(|e| e.status == QueueStatus::Waiting)
                    .map(|e| e.due_ms.saturating_sub(now).min(60_000))
                    .min()
            };
            state = match delay {
                Some(ms) => {
                    self.changed
                        .wait_timeout(state, Duration::from_millis(ms))
                        .unwrap()
                        .0
                }
                None => self.changed.wait(state).unwrap(),
            };
        }
    }
}
