//! A subscription belongs to one root. Backpressure collapses a burst into
//! one rescan marker. It must never turn a lost path into a clean snapshot.

use super::RootCursor;
use crate::foundation::{names, path::RootRelativePath};
use crossbeam_channel::{bounded, Receiver, Sender};
use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

pub const MAX_PATHS: usize = 512;
pub const MAX_BYTES: usize = 256 * 1024;
pub(crate) const HEARTBEAT: Duration = Duration::from_secs(5);

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Frame {
    pub sequence: u64,
    pub cursor: RootCursor,
    pub reset: bool,
    pub paths: Vec<String>,
}

pub struct Changes {
    pub cursor: RootCursor,
    pub reset: bool,
    pub paths: Vec<String>,
}

#[derive(Default)]
struct Pending {
    cursor: Option<RootCursor>,
    paths: BTreeSet<String>,
    bytes: usize,
    reset: bool,
    failure: Option<String>,
}

struct State {
    pending: Mutex<Pending>,
    stop: AtomicBool,
}

pub(crate) struct Publisher {
    state: Arc<State>,
    notify: Sender<()>,
    ready: Option<Sender<io::Result<RootCursor>>>,
}

impl Publisher {
    pub(crate) fn stopped(&self) -> bool {
        self.state.stop.load(Ordering::Acquire)
    }

    pub(crate) fn arm(&mut self, cursor: RootCursor) -> io::Result<()> {
        let tx = self
            .ready
            .take()
            .ok_or_else(|| io::Error::other("Journal already armed"))?;
        self.state.pending.lock().unwrap().cursor = Some(cursor.clone());
        tx.send(Ok(cursor))
            .map_err(|_| io::Error::other("Journal receiver closed"))
    }

    pub(crate) fn publish(
        &self,
        cursor: RootCursor,
        reset: bool,
        paths: impl IntoIterator<Item = String>,
    ) {
        let mut state = self.state.pending.lock().unwrap();
        state.reset |= reset
            || state.cursor.as_ref().is_none_or(|prior| {
                cursor.epoch != prior.epoch
                    || cursor.journal_uuid != prior.journal_uuid
                    || cursor.event_id < prior.event_id
            });
        state.cursor = Some(cursor);
        if !state.reset {
            for path in paths {
                let Ok(path) = RootRelativePath::new(path) else {
                    state.reset = true;
                    break;
                };
                if names::is_internal_artifact_path(&path) && path.as_str() != names::MARKER_NAME {
                    continue;
                }
                if state.paths.insert(path.as_str().to_owned()) {
                    state.bytes += path.as_str().len();
                }
                if state.paths.len() > MAX_PATHS || state.bytes > MAX_BYTES {
                    state.reset = true;
                    break;
                }
            }
        }
        if state.reset {
            state.paths.clear();
            state.bytes = 0;
        }
        if state.reset || !state.paths.is_empty() {
            let _ = self.notify.try_send(());
        }
    }
}

pub struct Subscription {
    pub initial: RootCursor,
    pub signal: Receiver<()>,
    state: Arc<State>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Subscription {
    pub(crate) fn start(
        task: impl FnOnce(&mut Publisher) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let (notify, signal) = bounded(1);
        let (ready, armed) = bounded(1);
        let state = Arc::new(State {
            pending: Mutex::default(),
            stop: AtomicBool::new(false),
        });
        let mut output = Publisher {
            state: state.clone(),
            notify,
            ready: Some(ready),
        };
        let worker = std::thread::Builder::new()
            .name("syncdash-journal".into())
            .spawn(move || {
                let error = task(&mut output)
                    .err()
                    .unwrap_or_else(|| io::Error::other("Change journal stopped"));
                if let Some(ready) = output.ready.take() {
                    let _ = ready.send(Err(error));
                } else if !output.stopped() {
                    output.state.pending.lock().unwrap().failure = Some(error.to_string());
                    let _ = output.notify.try_send(());
                }
            })?;
        let initial = armed
            .recv()
            .map_err(|_| io::Error::other("Journal failed to start"))??;
        Ok(Self {
            initial,
            signal,
            state,
            worker: Some(worker),
        })
    }

    pub fn local(root: PathBuf, resume: Option<RootCursor>) -> io::Result<Self> {
        Self::start(move |output| super::platform::monitor(root, resume, output))
    }

    pub fn take(&self) -> io::Result<Changes> {
        let mut p = self.state.pending.lock().unwrap();
        if let Some(message) = &p.failure {
            return Err(io::Error::other(message.clone()));
        }
        let _ = self.signal.try_recv();
        p.bytes = 0;
        Ok(Changes {
            cursor: p
                .cursor
                .clone()
                .ok_or_else(|| io::Error::other("Missing journal cursor"))?,
            reset: std::mem::take(&mut p.reset),
            paths: std::mem::take(&mut p.paths).into_iter().collect(),
        })
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Stop when the SSH pipe closes, even when the monitored directory is idle.
pub(crate) fn serve(root: PathBuf, mut out: impl io::Write) -> io::Result<()> {
    let stream = Subscription::local(root, None)?;
    let mut sequence = 0u64;
    loop {
        let mut frame = if sequence == 0 {
            Frame {
                sequence,
                cursor: stream.initial.clone(),
                reset: false,
                paths: Vec::new(),
            }
        } else {
            if let Err(crossbeam_channel::RecvTimeoutError::Disconnected) =
                stream.signal.recv_timeout(HEARTBEAT)
            {
                return Err(io::Error::other("Native change journal stopped"));
            }
            let batch = stream.take()?;
            Frame {
                sequence,
                cursor: batch.cursor,
                paths: batch.paths,
                reset: batch.reset,
            }
        };
        let mut bytes = serde_json::to_vec(&frame)?;
        if bytes.len() > MAX_BYTES {
            frame.paths.clear();
            frame.reset = true;
            bytes = serde_json::to_vec(&frame)?;
        }
        out.write_all(&(bytes.len() as u32).to_be_bytes())?;
        out.write_all(&bytes)?;
        out.flush()?;
        sequence = sequence
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Journal sequence exhausted"))?;
    }
}
