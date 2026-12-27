//! Each approval identifies a single alternative on a freshly compared file.
//! No serialized plan, arbitrary operation or client-provided path is accepted.

use std::io;
use syncdash::job;
use syncdash::model::plan::{Action, ConflictChoice};
use syncdash::obs::progress::RunCtx;
use syncdash::run::{self, history};

pub(super) fn execute(
    job_name: &str,
    target_index: usize,
    approval: Option<&str>,
) -> io::Result<i32> {
    let (name, configuration) = job::load(job_name)?;
    configuration.validate().map_err(io::Error::other)?;
    let revision = job::config_revision(&configuration).map_err(io::Error::other)?;
    let job = configuration
        .select_target(target_index)
        .map_err(io::Error::other)?;
    let ctx = RunCtx::null();
    let plan = run::compare(&name, &job, &ctx)?.plan;
    let mut rows = Vec::new();
    let mut selected = None;
    let mut offers = plan.header.conflict_choices.iter().flatten().peekable();
    for (index, op) in plan
        .ops
        .iter()
        .enumerate()
        .filter(|(_, op)| op.action == Action::Conflict)
    {
        let mut choices = Vec::new();
        if let Some(offer) = offers.next_if(|offer| offer.index == index) {
            for choice in [
                ConflictChoice::KeepSource,
                ConflictChoice::KeepTarget,
                ConflictChoice::KeepBoth,
            ] {
                let Ok(steps) = offer.selected(choice) else {
                    continue;
                };
                let token = blake3::hash(&serde_json::to_vec(&(
                    "review-conflict-v1",
                    &job.configuration().job_id,
                    &revision,
                    target_index,
                    &plan.header.source_root,
                    &plan.header.target_root,
                    &plan.header.shared_history,
                    op,
                    offer,
                    choice,
                ))?)
                .to_hex()
                .to_string();
                if approval == Some(token.as_str()) && selected.replace(steps).is_some() {
                    return Err(io::Error::other("Ambiguous approval. Compare again."));
                }
                if approval.is_none() {
                    choices.push(
                        serde_json::json!({"choice":choice, "steps":steps, "approval":token}),
                    );
                }
            }
        }
        if approval.is_none() {
            rows.push(serde_json::json!({"path":op.path, "reason":op.reason, "choices":choices}));
        }
    }
    if approval.is_none() {
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(0);
    }
    let steps = selected.ok_or_else(|| {
        io::Error::other("Unknown or changed conflict choice. Preview the conflicts again.")
    })?;
    let start = std::time::Instant::now();
    let recorder = history::Recorder::start(
        history::RunSubject::for_job(&name, &job),
        run::apply_run_kind(&job),
        &ctx,
        steps,
    );
    let result = run::apply_classified(&name, &job, &plan, steps, None, false, &recorder.ctx)
        .into_result()?;
    let _ = recorder.finish(&result, start.elapsed().as_millis() as u64);
    println!(
        "{} operations completed, {} skipped, {} errors",
        result.done, result.skipped, result.errors
    );
    Ok(i32::from(
        result.cancelled || result.errors != 0 || result.done != steps.len() as u64,
    ))
}
