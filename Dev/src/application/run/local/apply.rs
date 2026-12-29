//! Apply authorization, preflight, and the write-start classification boundary.

use crate::job::{Job, SingleTargetJob};
use crate::model::plan::{Op, Plan};
use crate::pipeline::apply;

use super::super::archive::refresh_archive_with;
use super::super::roots::resolve_root;

pub fn apply_requirements(
    job: &SingleTargetJob,
    plan: &Plan,
    ops: &[Op],
) -> std::io::Result<super::super::ApplyRequirements> {
    let configuration = job.configuration();
    let source = resolve_root(&configuration.source)?;
    let target = resolve_root(job.target())?;
    Ok(apply_requirements_resolved(
        configuration,
        plan,
        ops,
        &source,
        &target,
    ))
}

pub fn apply_requirements_resolved(
    job: &Job,
    plan: &Plan,
    ops: &[Op],
    source: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    target: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
) -> super::super::ApplyRequirements {
    let verdict = preflight_resolved(job, plan, ops, source, target);
    let query = job.write_caps_query(source.local_root().is_some(), target.local_root().is_some());
    let capabilities =
        crate::pipeline::guard::caps::cap_report_write(&query, ops, &source.caps(), &target.caps());
    super::super::ApplyRequirements {
        verdict,
        capabilities,
    }
}

pub fn preflight_resolved(
    job: &Job,
    plan: &Plan,
    ops: &[Op],
    source: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    target: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
) -> crate::pipeline::guard::Verdict {
    let mut verdict = crate::pipeline::guard::Verdict::default();
    if let Err(error) = super::super::roots::check_resolved_pair(source.as_ref(), target.as_ref()) {
        verdict.blockers.push(error.to_string());
        return verdict;
    }
    if job.shared_history != plan.header.shared_history.is_some() {
        verdict
            .blockers
            .push("Shared history settings changed. Run Compare again".into());
        return verdict;
    }
    // Compare records the translated local path or the VFS display phrase.
    let source_label = root_label(source);
    let target_label = root_label(target);
    if source_label != plan.header.source_root || target_label != plan.header.target_root {
        verdict.blockers.push(format!(
            "this plan was made for '{}' → '{}' but the job resolves to '{}' → '{}' — run Compare again",
            plan.header.source_root,
            plan.header.target_root,
            source_label,
            target_label,
        ));
        return verdict;
    }
    let mut verdict =
        crate::pipeline::guard::run_all_vfs(ops, source, target, &plan.header, &job.guards());
    if plan
        .header
        .shared_history
        .as_ref()
        .is_some_and(|history| history.head.is_none())
    {
        verdict.warnings.push("This is the first shared sync. Verify both folders and missing files before establishing the baseline.".into());
    }
    if plan
        .header
        .shared_history
        .as_ref()
        .is_some_and(|h| h.repair.is_some())
    {
        verdict.warnings.push("Apply will finish the verified history publication before any file changes. To repair history alone, open Storage.".into());
    }
    if let Some(op) = ops.iter().find(|op| !super::protection::guarded(op)) {
        verdict.blockers.push(format!(
            "missing or incomplete replacement evidence for '{}'. Run Compare again",
            op.path
        ));
    }
    verdict
}

fn root_label(vfs: &std::sync::Arc<dyn crate::fs::vfs::Vfs>) -> String {
    vfs.local_root()
        .map(|root| root.display_path().to_string_lossy().into_owned())
        .unwrap_or_else(|| vfs.display())
}

/// The refusal shape both halves of the apply gate share: one `Error` event, and an outcome that did
/// nothing. A module-level fn rather than a closure because the phrase half (a root that will not
/// open) and the backend half (a capability report that blocks) both have to raise it.
fn refuse_apply(
    ctx: &crate::obs::progress::RunCtx,
    ops_len: usize,
    action: &str,
    message: String,
) -> crate::obs::progress::ApplyOutcome {
    use crate::model::event::{Phase, ProgressEvent};
    ctx.sink.emit(ProgressEvent::Error {
        phase: Phase::Apply,
        ts_ms: crate::foundation::time::now_ms(),
        path: String::new(),
        action: action.into(),
        side: "target".into(),
        message,
    });
    crate::obs::progress::ApplyOutcome {
        done: 0,
        skipped: ops_len as u64,
        errors: 1,
        bytes_copied: 0,
        cancelled: false,
    }
}

pub fn apply_job_guarded_with(
    job: &SingleTargetJob,
    plan: &Plan,
    ops: &[Op],
    trash: Option<std::path::PathBuf>,
    verbose: bool,
    ctx: &crate::obs::progress::RunCtx,
) -> crate::obs::progress::ApplyOutcome {
    apply_job_guarded_with_classified(job, plan, ops, trash, verbose, ctx)
        .into_result()
        .expect("the local apply lane represents every refusal as an ApplyOutcome")
}

pub fn apply_job_guarded_with_classified(
    job: &SingleTargetJob,
    plan: &Plan,
    ops: &[Op],
    trash: Option<std::path::PathBuf>,
    verbose: bool,
    ctx: &crate::obs::progress::RunCtx,
) -> super::super::ApplyExecution {
    let t0 = std::time::Instant::now();
    let configuration = job.configuration();
    let sv = match resolve_root(&configuration.source) {
        Ok(v) => v,
        Err(e) => {
            return super::super::ApplyExecution::rejected(
                refuse_apply(ctx, ops.len(), "resolve-roots", e.to_string()).finish(ctx, t0),
            )
        }
    };
    let tv = match resolve_root(job.target()) {
        Ok(v) => v,
        Err(e) => {
            return super::super::ApplyExecution::rejected(
                refuse_apply(ctx, ops.len(), "resolve-roots", e.to_string()).finish(ctx, t0),
            )
        }
    };
    apply_resolved_classified(configuration, plan, ops, &sv, &tv, trash, verbose, t0, ctx)
}

/// Apply a plan to two roots that are already open. Split out from `apply_job_guarded_with` the same
/// way, and for the same reason, `compare_resolved` was split from `compare_job_detailed`:
/// everything below here works on backends, not spellings — which is what lets the write lane be
/// exercised against an in-memory root instead of only against a phrase naming a real disk.
///
/// `t0` belongs to the caller, so the Summary still measures from before the roots were opened.
#[allow(clippy::too_many_arguments)] // every one is a distinct decision the caller has already made
pub fn apply_resolved(
    job: &Job,
    plan: &Plan,
    ops: &[Op],
    sv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    tv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    trash: Option<std::path::PathBuf>,
    verbose: bool,
    t0: std::time::Instant,
    ctx: &crate::obs::progress::RunCtx,
) -> crate::obs::progress::ApplyOutcome {
    apply_resolved_classified(job, plan, ops, sv, tv, trash, verbose, t0, ctx)
        .into_result()
        .expect("the local apply lane represents every refusal as an ApplyOutcome")
}

#[allow(clippy::too_many_arguments)] // resolved roots and apply decisions remain explicit at this boundary
pub fn apply_resolved_classified(
    job: &Job,
    plan: &Plan,
    ops: &[Op],
    sv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    tv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    trash: Option<std::path::PathBuf>,
    verbose: bool,
    t0: std::time::Instant,
    ctx: &crate::obs::progress::RunCtx,
) -> super::super::ApplyExecution {
    use crate::obs::progress::ApplyOutcome;
    // The capability report explains gaps. The same preflight used in review decides
    // whether these connected roots can execute the selected operations.
    {
        let q = job.write_caps_query(sv.local_root().is_some(), tv.local_root().is_some());
        let wr = crate::pipeline::guard::caps::cap_report_write(&q, ops, &sv.caps(), &tv.caps());
        super::log_capability_list(ctx, "caps", &wr);
    }
    let verdict = preflight_resolved(job, plan, ops, sv, tv);
    // Every warning reaches the run's own event stream, not only the process log. A deletion share
    // or an incomplete scan is now the whole signal rather than the preamble to a refusal, so a
    // reader of this run's transcript has to see it without going looking somewhere else.
    for warning in &verdict.warnings {
        ctx.log(
            crate::model::event::LogLevel::Warn,
            "preflight",
            warning.clone(),
        );
    }
    if !verdict.report("preflight") {
        let out = super::super::refused_by_preflight(ctx, &verdict.blockers, ops.len());
        return super::super::ApplyExecution::rejected(out.finish(ctx, t0));
    }
    let opts = job.apply_opts(trash, verbose);
    use super::super::archive::shared::{Pair, Transaction};
    let pair = Pair {
        job,
        source: sv,
        target: tv,
    };
    let mut transaction = Transaction::new(pair, plan, ctx);
    let undo = match super::super::undo::Recorder::for_job(pair, plan, &opts) {
        Ok(writer) => writer,
        Err(reason) => {
            let message = format!("Cannot prepare undo storage. {reason}");
            let out = super::super::refused_by_preflight(ctx, &[message], ops.len());
            return super::super::ApplyExecution::rejected(out.finish(ctx, t0));
        }
    };
    let (ap, published) = apply::apply_for_job(
        ops,
        sv,
        tv,
        &opts,
        ctx,
        job.shared_history.then_some(&mut transaction),
        undo.as_ref().map(|writer| writer as &dyn apply::UndoWriter),
    );
    let mut out = ApplyOutcome {
        cancelled: ctx.ctl.cancelled(),
        ..ap
    };
    // A cancelled run does not refresh the archive: the user asked to "stop now", and re-reporting conflicts next round is safe anyway
    if out.errors == 0 && !out.cancelled && job.mode == "sync" && !job.shared_history {
        let refreshed = refresh_archive_with(
            job,
            plan,
            sv,
            &super::super::effective_scan_opts(job, sv, tv),
            ctx,
            &published,
            |options| {
                crate::pipeline::scan::scan_root(
                    tv,
                    options,
                    ctx,
                    crate::pipeline::scan::ScanStage::Refresh(crate::model::plan::Side::Target),
                )
            },
        );
        out.cancelled = ctx.ctl.cancelled();
        if !refreshed && !out.cancelled {
            out.errors += 1;
        }
    }
    if out.done > 0 && out.errors == 0 && !out.cancelled && out.skipped == 0 && undo.is_some() {
        if let Err(error) = super::super::undo::retention::after_apply(pair, ctx) {
            ctx.log(
                crate::model::event::LogLevel::Warn,
                "retention",
                format!("Sync completed. Recovery cleanup stopped. {error}"),
            );
        }
        out.cancelled = ctx.ctl.cancelled();
    }
    super::super::ApplyExecution::started(out.finish(ctx, t0))
}
