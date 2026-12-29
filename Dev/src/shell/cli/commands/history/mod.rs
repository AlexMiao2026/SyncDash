//! Run-history delivery: the recorded runs and the artifacts each run left behind.
//!
//! Both listings speak of a run's age and of an empty history in the same words, so that wording
//! lives here rather than in whichever command happens to print it first.

mod conflicts;
mod logs;
mod maintenance;
mod runs;

use super::super::args::Cmd;

pub(super) fn execute(command: Cmd) -> std::io::Result<i32> {
    match command {
        command @ (Cmd::PairExport { .. }
        | Cmd::PairImport { .. }
        | Cmd::Baseline { .. }
        | Cmd::Undo { .. }) => maintenance::execute(command),
        Cmd::Conflicts {
            job,
            target_index,
            apply,
        } => conflicts::execute(&job, target_index, apply.as_deref()),
        Cmd::RepairStorage {
            job,
            target_index,
            apply,
        } => {
            use syncdash::run::undo::retention::repair;
            let selected = syncdash::job::load(&job)?
                .1
                .select_target(target_index)
                .map_err(std::io::Error::other)?;
            let report = match apply {
                Some(token) => repair::apply(&selected, &token)?,
                None => repair::preview(&selected)?,
            };
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(0)
        }
        Cmd::Cleanup {
            job,
            target_index,
            days,
            max_mib,
            keep_latest,
            automatic,
            status,
            apply,
        } => {
            use syncdash::run::undo::retention;
            let job = syncdash::job::load(&job)?
                .1
                .select_target(target_index)
                .map_err(std::io::Error::other)?;
            if status {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&retention::current(&job)?)?
                );
            } else if apply.as_deref() == Some("disable") {
                retention::disable(&job)?;
                println!("Automatic recovery cleanup disabled.");
            } else {
                let policy = retention::CleanupPolicy {
                    days,
                    max_mib,
                    keep_latest,
                    automatic,
                };
                let report = match apply {
                    Some(id) => retention::apply(&job, policy, &id)?,
                    None => retention::preview(&job, policy)?,
                };
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
            Ok(0)
        }
        Cmd::Storage {
            job,
            target_index,
            keep,
            apply,
        } => {
            let selected = syncdash::job::load(&job)?
                .1
                .select_target(target_index)
                .map_err(std::io::Error::other)?;
            if let Some(approval) = apply {
                syncdash::run::storage::apply(&selected, keep, &approval)?;
                println!(
                    "History maintenance complete. Compare again before applying file changes."
                );
            } else {
                let report = syncdash::run::storage::inspect(&selected, keep)?;
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
            Ok(0)
        }
        Cmd::SharedHistory { job, offset, head } => {
            let selected = syncdash::job::load(&job)?
                .1
                .select_target(0)
                .map_err(std::io::Error::other)?;
            let page = syncdash::run::archive::shared_history(&selected, offset, head.as_deref())?;
            println!("{}", serde_json::to_string_pretty(&page)?);
            Ok(0)
        }
        Cmd::Diagnose { job, target_index } => {
            let job = syncdash::job::load(&job)?
                .1
                .select_target(target_index)
                .map_err(std::io::Error::other)?;
            let checks = syncdash::run::diagnostics::check(&job).map_err(std::io::Error::other)?;
            println!("{}", serde_json::to_string_pretty(&checks)?);
            Ok(i32::from(checks.iter().any(|check| check.issue.is_some())))
        }
        Cmd::Recovery {
            check,
            target_index,
            offset,
        } => {
            let job = check
                .map(|name| {
                    syncdash::job::load(&name)?
                        .1
                        .select_target(target_index)
                        .map_err(std::io::Error::other)
                })
                .transpose()?;
            let page = syncdash::run::recovery::transfers(offset, job.as_ref())?;
            println!("{}", serde_json::to_string_pretty(&page)?);
            Ok(0)
        }
        Cmd::Logs { cmd } => logs::run_logs(cmd),
        command @ Cmd::History { .. } => runs::execute(command),
        _ => unreachable!("history dispatcher received a non-history command"),
    }
}

pub(super) const NO_RUNS_RECORDED: &str =
    "no runs recorded yet (runs are logged when a job actually applies)";

/// A run's age in the coarsest unit that still reads as recent: minutes for the first hour, hours
/// up to two days, days beyond that. A clock that moved backwards reads as `0m ago` rather than
/// as a negative age.
pub(super) fn relative_age(now_ms: i64, ts_ms: i64) -> String {
    let age_min = (now_ms - ts_ms).max(0) / 60_000;
    if age_min < 60 {
        format!("{age_min}m ago")
    } else if age_min < 48 * 60 {
        format!("{}h ago", age_min / 60)
    } else {
        format!("{}d ago", age_min / 60 / 24)
    }
}
