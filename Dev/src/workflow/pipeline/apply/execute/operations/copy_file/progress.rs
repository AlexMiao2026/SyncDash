//! Large SSH files can outlive the UI window. Each snapshot stands alone for
//! replay, with exact phase transitions and bounded intermediate updates.

use std::time::{Duration, Instant};

use super::{Op, Shared};
use crate::model::event::{ProgressEvent, TransferDirection, TransferState};
use crate::obs::progress::RunCtx;

pub(super) struct TransferProgress<'a> {
    ctx: &'a RunCtx,
    op: &'a Op,
    direction: Option<TransferDirection>,
    state: TransferState,
    last: Instant,
    prefix: u64,
    position: u64,
    reused: u64,
    resumed_at: Option<u64>,
}

impl<'a> TransferProgress<'a> {
    pub fn new(sh: &'a Shared<'_>, op: &'a Op, resumable: bool) -> Self {
        let direction =
            if resumable && op.link.is_none() && op.size.is_some_and(|n| n >= 1024 * 1024) {
                let (dest, source) = sh.exec_other(&op.side);
                Some(match (dest.caps().protocol, source.caps().protocol) {
                    ("sftp", "sftp") => TransferDirection::Relay,
                    ("sftp", _) => TransferDirection::Upload,
                    _ => TransferDirection::Download,
                })
            } else {
                None
            };
        let state = TransferState::Preparing;
        let mut progress = Self {
            ctx: sh.ctx,
            op,
            direction,
            state,
            last: Instant::now(),
            prefix: 0,
            position: 0,
            reused: 0,
            resumed_at: None,
        };
        progress.set_state(state);
        progress
    }

    pub fn start(&mut self, offset: u64) {
        self.prefix = offset;
        self.position = offset;
        self.resumed_at = (offset != 0).then_some(offset);
        self.set_state(TransferState::Transferring);
    }

    pub fn advance(&mut self, position: u64, reused: u64, resume: Option<u64>) {
        if self.direction.is_none() {
            return;
        }
        self.position = position;
        self.reused = reused;
        // A download verifies the short tail after its last durable checkpoint.
        // Report the adopted stage length even if the reader first sought earlier.
        let resume = resume.map(|n| n.max(self.prefix));
        let changed = resume.is_some() && resume != self.resumed_at;
        self.resumed_at = resume.or(self.resumed_at);
        if changed || self.last.elapsed() >= Duration::from_millis(250) {
            self.set_state(TransferState::Transferring);
        }
    }

    pub fn set_state(&mut self, state: TransferState) {
        self.state = state;
        let Some(direction) = self.direction else {
            return;
        };
        self.last = Instant::now();
        self.ctx.sink.emit(ProgressEvent::Transfer {
            ts_ms: crate::foundation::time::now_ms(),
            path: self.op.path.clone(),
            side: self.op.side.clone(),
            direction,
            state,
            size: self.op.size.expect("known transfer size"),
            position: self.position,
            reused: self.reused,
            payload: self
                .position
                .saturating_sub(self.prefix)
                .saturating_sub(self.reused),
            resumed_at: self.resumed_at,
        });
    }
}

impl Drop for TransferProgress<'_> {
    fn drop(&mut self) {
        if !self.state.terminal() && self.direction.is_some() {
            self.set_state(if self.ctx.ctl.cancelled() {
                TransferState::Stopped
            } else {
                TransferState::Failed
            });
        }
    }
}
