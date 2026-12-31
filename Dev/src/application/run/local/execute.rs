//! CLI-facing iteration over targets and one complete local Compare/Apply run.

use crate::job::{Job, SingleTargetJob};

use super::{apply_job_guarded_with, compare_job_detailed};

/// End-to-end run for local or mounted-disk jobs. Returns `(done, skipped, errors, conflicts)`.
pub fn run_local_job(
    name: &str,
    job: &Job,
    do_apply: bool,
    verbose: bool,
) -> std::io::Result<(u64, u64, u64, u64)> {
    // Each target gets an independent plan and run log. Source hashes can be reused.
    job.validate()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let multi = job.targets.len() > 1;
    let mut tot = (0u64, 0u64, 0u64, 0u64);
    for (target_index, target_root) in job.targets.iter().enumerate() {
        let selected = job
            .select_target(target_index)
            .map_err(|reason| std::io::Error::new(std::io::ErrorKind::InvalidInput, reason))?;
        let label = if multi {
            format!(
                "{name}[{}/{} → {target_root}]",
                target_index + 1,
                job.targets.len()
            )
        } else {
            name.to_string()
        };
        let r = run_local_single(&label, &selected, do_apply, verbose)?;
        tot.0 += r.0;
        tot.1 += r.1;
        tot.2 += r.2;
        tot.3 += r.3;
    }
    Ok(tot)
}

pub fn run_local_single(
    name: &str,
    job: &SingleTargetJob,
    do_apply: bool,
    verbose: bool,
) -> std::io::Result<(u64, u64, u64, u64)> {
    let plan = compare_job_detailed(job, &crate::obs::progress::RunCtx::null())?.plan;
    crate::log_info!(
        "run",
        "[{name}] {} op(s), {} conflict(s)",
        plan.header.op_count,
        plan.header.conflict_count
    );
    // The CLI records here; the desktop records at its command boundary to retain its authorization identity.
    super::super::execute_planned_run(
        name,
        job,
        &plan,
        do_apply,
        &crate::obs::progress::RunCtx::null(),
        |ops, ctx| Ok(apply_job_guarded_with(job, &plan, ops, None, verbose, ctx)),
    )
}
