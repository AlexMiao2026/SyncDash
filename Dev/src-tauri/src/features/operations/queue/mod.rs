//! The main window owns schedules. A single worker drives the same desktop
//! Compare and Apply owners as foreground work, with no persisted run permit.

pub(crate) mod background;
mod dispatch;
mod model;
mod store;
#[cfg(test)]
mod tests;
mod worker;

use super::lifecycle::RunLifecycle;
use crate::contracts::queue::{QueueControl, QueueEntry, QueueRequest, QueueStatus};
use crate::window::MAIN_WINDOW_LABEL;
use std::sync::{Arc, Condvar, Mutex};
use syncdash::foundation::{dirs, time::now_ms};
use syncdash::obs::progress::RunCtl;
use tauri::Emitter;

pub(crate) struct Queue {
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    store: Result<store::Store, String>,
    entries: Vec<QueueEntry>,
    control: Option<Arc<RunCtl>>,
    closing: bool,
    tray: bool,
    options: store::Options,
}

impl State {
    fn commit(&mut self, entries: Vec<QueueEntry>) -> Result<(), String> {
        model::validate(&entries)?;
        let store = self.store.as_ref().map_err(Clone::clone)?;
        if let Err(error) = store.save(&entries) {
            let message = format!("Could not save the queue. Scheduling stopped. {error}");
            self.store = Err(message.clone());
            if let Some(control) = &self.control {
                control.request_cancel();
            }
            return Err(message);
        }
        self.entries = entries;
        Ok(())
    }
}

pub(in crate::features::operations) struct ActiveJob<'a> {
    queue: &'a Queue,
    entry: QueueEntry,
    transient: std::cell::Cell<bool>,
}

impl ActiveJob<'_> {
    pub(in crate::features::operations) fn connection_failure(&self, error: &std::io::Error) {
        use std::io::ErrorKind::*;
        self.transient.set(matches!(
            error.kind(),
            TimedOut
                | ConnectionRefused
                | ConnectionReset
                | HostUnreachable
                | NetworkUnreachable
                | ConnectionAborted
                | NotConnected
                | BrokenPipe
                | NetworkDown
        ));
    }

    /// The pause can arrive before Compare starts or between Compare and
    /// Apply. Never attach the next engine control to a superseded ticket.
    pub(in crate::features::operations) fn attach(
        &self,
        control: Arc<RunCtl>,
    ) -> Result<(), String> {
        let mut state = self.queue.state.lock().unwrap();
        if state.closing || state.store.is_err() || !state.entries.iter().any(|e| self.owns(e)) {
            return Err("The queued job was paused or removed.".into());
        }
        if state.control.is_some() {
            if let Some(entry) = state.entries.iter_mut().find(|e| self.owns(e)) {
                entry.detail = "Applying the verified changes.".into();
            }
        }
        control.schedule_background();
        state.control = Some(control);
        Ok(())
    }

    fn owns(&self, entry: &QueueEntry) -> bool {
        entry.id == self.entry.id
            && entry.version == self.entry.version
            && entry.status == QueueStatus::Running
    }
}

impl Queue {
    pub(crate) fn open() -> Self {
        let (store, entries, options) = match store::Store::open(
            dirs::data_dir().join("background-queue"),
        )
        .and_then(|(store, entries)| {
            let options = store.options()?;
            Ok((store, entries, options))
        }) {
            Ok((store, entries, options)) => (Ok(store), entries, options),
            Err(error) => {
                syncdash::log_error!("queue", "Background queue unavailable: {error}");
                (
                    Err(error.to_string()),
                    Vec::new(),
                    store::Options::default(),
                )
            }
        };
        Self {
            state: Mutex::new(State {
                store,
                entries,
                control: None,
                closing: false,
                tray: false,
                options,
            }),
            changed: Condvar::new(),
        }
    }

    pub(crate) fn list(&self) -> Result<Vec<QueueEntry>, String> {
        let state = self.state.lock().unwrap();
        state.store.as_ref().map_err(Clone::clone)?;
        Ok(state.entries.clone())
    }

    pub(crate) async fn schedule(self: Arc<Self>, request: QueueRequest) -> Result<(), String> {
        tauri::async_runtime::spawn_blocking(move || self.add(request))
            .await
            .map_err(|e| e.to_string())?
    }

    pub(crate) async fn control(
        self: Arc<Self>,
        id: String,
        version: u32,
        action: QueueControl,
    ) -> Result<(), String> {
        tauri::async_runtime::spawn_blocking(move || self.change(id, version, action))
            .await
            .map_err(|e| e.to_string())?
    }

    fn add(&self, request: QueueRequest) -> Result<(), String> {
        let target = dispatch::resolve(&request.target, request.action)?;
        let entry = model::schedule(request, target.job_name, now_ms())?;
        let mut state = self.state.lock().unwrap();
        let mut next = state.entries.clone();
        next.push(entry);
        state.commit(next)?;
        self.changed.notify_one();
        Ok(())
    }

    fn change(&self, id: String, version: u32, action: QueueControl) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let pause_active = matches!(action, QueueControl::Pause)
            && state
                .entries
                .iter()
                .any(|e| e.id == id && e.status == QueueStatus::Running);
        let mut next = state.entries.clone();
        model::control(&mut next, &id, version, action, now_ms())?;
        state.commit(next)?;
        if pause_active {
            if let Some(control) = &state.control {
                control.request_cancel();
            }
        }
        self.changed.notify_one();
        Ok(())
    }

    pub(crate) fn close_if_idle(&self, lifecycle: &RunLifecycle) -> bool {
        let mut state = self.state.lock().unwrap();
        if lifecycle.has_activity() {
            return false;
        }
        state.closing = true;
        self.changed.notify_one();
        true
    }

    pub(in crate::features::operations) fn notify(app: &tauri::AppHandle) {
        let _ = app.emit_to(MAIN_WINDOW_LABEL, "queue-changed", ());
    }
}
