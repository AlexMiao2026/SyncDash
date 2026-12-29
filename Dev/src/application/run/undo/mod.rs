//! Undo is a fresh, separate review of one run. It only changes the sides
//! that run actually wrote. Agreement snapshots remain immutable and a
//! subsequent sync must compare again, including possible restored versions.

mod catalog;
mod content;
mod execute;
pub mod retention;
mod review;
#[cfg(test)]
mod tests;

use super::archive::shared::{fingerprint, Pair};
use crate::job::SingleTargetJob;
use crate::model::plan::Side;
use crate::pipeline::apply;
use std::io;

pub(super) use catalog::Recorder;
const PAGE: usize = 100;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[derive(serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct UndoRun {
    pub id: String,
    #[ts(type = "number")]
    pub recorded_ms: u64,
    #[ts(type = "number")]
    pub changes: usize,
    pub complete: bool,
    pub interrupted: bool,
}

#[derive(serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct UndoRow {
    pub side: Side,
    pub path: String,
    pub action: String,
    pub protected: Option<String>,
    pub unchanged: bool,
}

#[derive(serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct UndoPreview {
    pub run: String,
    pub path: Option<String>,
    pub approval: Option<String>,
    #[ts(type = "number")]
    pub ready: usize,
    #[ts(type = "number")]
    pub unchanged: usize,
    #[ts(type = "number")]
    pub protected: usize,
    #[ts(type = "number")]
    pub bytes: u64,
    pub warnings: Vec<String>,
    pub rows: Vec<UndoRow>,
}

pub fn list(job: &SingleTargetJob, offset: usize) -> io::Result<Vec<UndoRun>> {
    super::roots::with_pair(job, |pair| catalog::list(pair, offset))
}

pub fn preview(
    job: &SingleTargetJob,
    run: &str,
    path: Option<&str>,
    offset: usize,
) -> io::Result<UndoPreview> {
    super::roots::with_pair(job, |pair| {
        Ok(review::prepare(pair, run, path, offset)?.preview)
    })
}

pub fn apply(
    job: &SingleTargetJob,
    run: &str,
    path: Option<&str>,
    approval: &str,
) -> io::Result<usize> {
    super::roots::with_pair(job, |pair| {
        review::authenticate(pair, run, path, approval)?;
        apply::with_history_leases(pair.source, pair.target, |_, check| {
            let plan = review::prepare(pair, run, path, 0)?;
            if plan.preview.approval.as_deref() != Some(approval) {
                return Err(invalid(
                    "Undo preview changed or contains protected paths. Review again",
                ));
            }
            execute::restore(pair, &plan.changes, check)?;
            Ok(plan.changes.len())
        })
    })
}
