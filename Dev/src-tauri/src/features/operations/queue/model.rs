//! Pure scheduling decisions. Persist transitions before performing work.
//! One missed interval produces one fresh Compare, never a backlog of writes.

use crate::contracts::queue::{QueueControl, QueueEntry, QueueRequest, QueueStatus};
use std::cmp::Reverse;
use std::collections::HashSet;
use syncdash::foundation::token::{is_lower_hex, random_token_128, TOKEN_HEX_LEN};

const MAX_MINUTES: u32 = 525_600;
const MAX_TIME: u64 = 9_007_199_254_740_991;
const MAX_JOBS: usize = 512;

pub(super) enum Outcome {
    Completed(String),
    Review(String),
    Retry(String),
}

fn after(now: u64, minutes: u32) -> Result<u64, String> {
    if minutes > MAX_MINUTES {
        return Err(format!(
            "Enter a schedule between 0 and {MAX_MINUTES} minutes."
        ));
    }
    now.checked_add(u64::from(minutes) * 60_000)
        .filter(|v| *v <= MAX_TIME)
        .ok_or_else(|| "Invalid schedule time.".to_string())
}

pub(super) fn validate(entries: &[QueueEntry]) -> Result<(), String> {
    let mut ids = HashSet::new();
    let mut owners = HashSet::new();
    let mut running = 0;
    if entries.len() > MAX_JOBS {
        return Err("Queue is full. Remove completed jobs first.".into());
    }
    for entry in entries {
        if !is_lower_hex(&entry.id, TOKEN_HEX_LEN)
            || !is_lower_hex(&entry.target.job_id, TOKEN_HEX_LEN)
            || !is_lower_hex(&entry.target.config_revision, 64)
            || !ids.insert(&entry.id)
            || entry.version == 0
            || entry.target.target_index as u64 > MAX_TIME
            || entry.job_name.is_empty()
            || entry.job_name.len() > 1024
            || entry.detail.len() > 4096
            || entry.due_ms > MAX_TIME
            || entry.repeat_minutes > MAX_MINUTES
        {
            return Err("The saved queue contains an invalid job. Scheduling is disabled.".into());
        }
        if entry.status == QueueStatus::Running {
            running += 1;
        }
        if entry.status != QueueStatus::Completed
            && !owners.insert((&entry.target.job_id, entry.target.target_index))
        {
            return Err(
                "This target already has a schedule. Remove it before adding another.".into(),
            );
        }
    }
    if running > 1 {
        return Err("The saved queue has multiple running jobs.".into());
    }
    Ok(())
}

pub(super) fn next(entries: &[QueueEntry], now: u64) -> Option<usize> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.status == QueueStatus::Waiting && e.due_ms <= now)
        .min_by_key(|(_, e)| (Reverse(e.priority), e.due_ms))
        .map(|(i, _)| i)
}

pub(super) fn schedule(
    request: QueueRequest,
    job_name: String,
    now: u64,
) -> Result<QueueEntry, String> {
    Ok(QueueEntry {
        id: random_token_128().map_err(|e| e.to_string())?,
        version: 1,
        target: request.target,
        job_name,
        action: request.action,
        status: QueueStatus::Waiting,
        due_ms: after(now, request.delay_minutes)?,
        priority: request.priority,
        repeat_minutes: request.repeat_minutes,
        detail: "Waiting for a fresh Compare.".into(),
    })
}

fn advance(entry: &mut QueueEntry) -> Result<(), String> {
    entry.version = entry
        .version
        .checked_add(1)
        .ok_or("Queue version exhausted.")?;
    Ok(())
}

pub(super) fn control(
    entries: &mut Vec<QueueEntry>,
    id: &str,
    version: u32,
    action: QueueControl,
    now: u64,
) -> Result<(), String> {
    use QueueStatus::*;
    let index = entries
        .iter()
        .position(|e| e.id == id && e.version == version)
        .ok_or("This queue entry changed. Refresh the queue and try again.")?;
    let entry = &mut entries[index];
    advance(entry)?;
    match action {
        QueueControl::Pause if matches!(entry.status, Waiting | Running) => {
            entry.status = Paused;
            entry.detail = "Paused. Resume starts a fresh Compare.".into();
        }
        QueueControl::Resume if entry.status == Paused => {
            entry.status = Waiting;
            entry.detail = "Waiting to resume with a fresh Compare.".into();
        }
        QueueControl::RunNow if entry.status != Running => {
            entry.due_ms = now;
            entry.status = Waiting;
            entry.detail = "Ready for a fresh Compare.".into();
        }
        QueueControl::Priority { priority } if entry.status != Running => entry.priority = priority,
        QueueControl::Remove if entry.status != Running => {
            entries.remove(index);
        }
        _ => {
            return Err(
                "This action is unavailable. Pause a running job before removing it.".into(),
            )
        }
    }
    Ok(())
}

pub(super) fn claim(entry: &mut QueueEntry) -> Result<(), String> {
    advance(entry)?;
    entry.status = QueueStatus::Running;
    entry.detail = "Comparing both folders.".into();
    Ok(())
}

pub(super) fn complete(entry: &mut QueueEntry, outcome: Outcome, now: u64) -> Result<(), String> {
    advance(entry)?;
    let (status, message) = match outcome {
        Outcome::Review(message) => (QueueStatus::Review, message),
        Outcome::Retry(message) => {
            entry.due_ms = after(now, 1)?;
            (QueueStatus::Waiting, message)
        }
        Outcome::Completed(message) if entry.repeat_minutes > 0 => {
            entry.due_ms = after(now, entry.repeat_minutes)?;
            (QueueStatus::Waiting, message)
        }
        Outcome::Completed(message) => (QueueStatus::Completed, message),
    };
    entry.status = status;
    entry.detail = message.chars().take(768).collect();
    Ok(())
}

pub(super) fn recover(entries: &mut [QueueEntry], now: u64) -> Result<bool, String> {
    validate(entries)?;
    let Some(interrupted) = entries
        .iter_mut()
        .find(|e| e.status == QueueStatus::Running)
    else {
        return Ok(false);
    };
    advance(interrupted)?;
    interrupted.status = QueueStatus::Waiting;
    interrupted.due_ms = now;
    interrupted.detail = "Interrupted. Rechecking both folders before resuming.".into();
    Ok(true)
}
