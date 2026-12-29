//! Read-only Compare orchestration for roots opened by this process.
//!
//! "Local" is about the transport, not the roots: an `sftp://` target still runs here, because
//! this process does the reading and writing. What makes a job *not* local is a peer that runs
//! syncdash itself — see `peer`.

use crate::job::{Job, SingleTargetJob};
use crate::model::plan::{Action, Op, Plan};
use crate::model::table::TableArtifact;
use crate::pipeline::{compare, scan};

use super::super::roots::resolve_root;
use super::super::CompareOutcome;

pub(super) fn schedule_scans<S, T, FS, FT>(
    same_local_volume: bool,
    scan_source: FS,
    scan_target: FT,
) -> std::io::Result<(S, T)>
where
    S: Send,
    T: Send,
    FS: FnOnce() -> std::io::Result<S> + Send,
    FT: FnOnce() -> std::io::Result<T> + Send,
{
    if same_local_volume {
        let source = scan_source()?;
        let target = scan_target()?;
        Ok((source, target))
    } else {
        std::thread::scope(|scope| {
            let source = scope.spawn(scan_source);
            let target = scope.spawn(scan_target);
            Ok((source.join().unwrap()?, target.join().unwrap()?))
        })
    }
}

/// The same pipeline, but it also hands back both snapshots (throwing them away would force the UI
/// to scan all over again).
pub fn compare_job_detailed(
    job: &SingleTargetJob,
    ctx: &crate::obs::progress::RunCtx,
) -> std::io::Result<CompareOutcome> {
    let configuration = job.configuration();
    // Resolve both roots to live backends before anything else: local stays local, a
    // translating backend mounts, and a network/VFS endpoint connects — Auth/unreachable
    // errors surface here, never mid-scan.
    let sv = resolve_root(&configuration.source)?;
    let tv = resolve_root(job.target())?;
    compare_resolved(configuration, &sv, &tv, ctx)
}

pub fn compare_capabilities(
    job: &SingleTargetJob,
) -> std::io::Result<crate::pipeline::guard::caps::CapReport> {
    let configuration = job.configuration();
    let source = resolve_root(&configuration.source)?;
    let target = resolve_root(job.target())?;
    let window_ms = configuration
        .compare_opts()
        .mtime_window_ms
        .max(source.caps().mtime_precision_ms as i64)
        .max(target.caps().mtime_precision_ms as i64);
    Ok(read_capabilities_resolved(
        configuration,
        &source,
        &target,
        window_ms,
    ))
}

fn read_capabilities_resolved(
    job: &Job,
    source: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    target: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    window_ms: i64,
) -> crate::pipeline::guard::caps::CapReport {
    let mut query = job.read_caps_query(
        window_ms,
        source.local_root().is_some(),
        target.local_root().is_some(),
    );
    use crate::pipeline::guard::caps::{cap_report_read, CapItem, CapSeverity};
    let blocks = scan::ssh_blocks::uses_full_evidence(job.delta, source.as_ref(), target.as_ref());
    if blocks || job.shared_history {
        query.hash = true;
        query.sampled = false;
    }
    let mut report = cap_report_read(&query, &source.caps(), &target.caps());
    if job.shared_history {
        report.items.push(CapItem {
            feature: "Shared history".into(),
            side: "both".into(),
            severity: CapSeverity::Info,
            requested: "switch initiating devices".into(),
            actual: "verified agreement on both roots".into(),
            effect: "Compare uses full file hashes. Watched changes recheck affected files on both roots. Apply stores a private file list on both roots".into(),
        });
    }
    if blocks {
        report.items.push(CapItem {
            feature: "SSH delta".into(),
            side: "both".into(),
            severity: CapSeverity::Info,
            requested: "changed blocks".into(),
            actual: "remote block proofs enabled".into(),
            effect: "Compare and refresh verify every file. The server checks small files in directory groups and hashes large files locally".into(),
        });
    }
    report
}

/// Compare two roots that are already open. Split out from `compare_job_detailed` so the phrase
/// layer and the comparison are separable: everything below here works on backends, not spellings,
/// which is what lets the VFS lane be exercised against an in-memory root.
pub fn compare_resolved(
    job: &Job,
    sv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    tv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    ctx: &crate::obs::progress::RunCtx,
) -> std::io::Result<CompareOutcome> {
    super::super::roots::check_resolved_pair(sv.as_ref(), tv.as_ref())?;
    let mut opt = super::super::effective_scan_opts(job, sv, tv);
    loop {
        if let Some(outcome) = compare_once(job, sv, tv, ctx, &opt, None)? {
            return Ok(outcome);
        }
        opt.use_cache = false;
    }
}

pub(in crate::run) fn compare_watched(
    job: &Job,
    sv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    tv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    ctx: &crate::obs::progress::RunCtx,
    update: Option<crate::run::watch::snapshots::Update>,
) -> std::io::Result<CompareOutcome> {
    super::super::roots::check_resolved_pair(sv.as_ref(), tv.as_ref())?;
    let mut opt = super::super::effective_scan_opts(job, sv, tv);
    if let Some(update) = update {
        if let Some(result) = compare_once(job, sv, tv, ctx, &opt, Some(update))? {
            return Ok(result);
        }
    }
    opt.use_cache = false;
    compare_once(job, sv, tv, ctx, &opt, None)?
        .ok_or_else(|| std::io::Error::other("Fresh AutoScan verification failed"))
}

/// A contradicted cached digest or an incomplete change set can request a second scan. Drop both
/// snapshots first so the retry never retains two trees' worth of stale rows.
fn compare_once(
    job: &Job,
    sv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    tv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    ctx: &crate::obs::progress::RunCtx,
    opt: &scan::ScanOptions,
    update: Option<crate::run::watch::snapshots::Update>,
) -> std::io::Result<Option<CompareOutcome>> {
    use crate::model::event::Phase;
    // When a share is not mounted, its path often looks like an empty directory,
    // and comparing as usual yields a plan that either "wipes the other side" or "re-sends everything".
    let mut v = crate::pipeline::guard::Verdict::default();
    crate::pipeline::guard::roots::check_root_vfs("source", sv, job.require_marker, &mut v);
    crate::pipeline::guard::roots::check_root_vfs("target", tv, job.require_marker, &mut v);
    super::super::fail_on_root_blockers(&v, ctx, None)?;
    // The no-hash equality window widens to the coarser of the two backends' declared
    // mtime precision (an FTP LIST root thinks in minutes). Hash evidence is unaffected.
    // This widened value is the window: it is what `compare` judges on, what escalation and the
    // capability list read, and — through the returned `compare_options` — the number the desktop
    // publishes as `PlanDto.mtime_window_ms`. Nothing downstream may re-derive it from the policy
    // default.
    let mut copts = job.compare_opts();
    copts.mtime_window_ms = copts
        .mtime_window_ms
        .max(sv.caps().mtime_precision_ms as i64)
        .max(tv.caps().mtime_precision_ms as i64);
    // The capability report: every gap between what the job asks and what the backends can give
    // is listed BEFORE any scanning, so nothing degrades silently. It is a list, not a gate —
    // the comparison is read-only and proceeds on its own.
    let caps_report = read_capabilities_resolved(job, sv, tv, copts.mtime_window_ms);
    super::log_capability_list(ctx, "compare", &caps_report);
    // Different volumes/links scan in parallel, so wall clock is approximately the slower side.
    // Two roots on the same mounted volume scan sequentially to avoid competing metadata walks;
    // this is a filesystem identity (`st_dev`/volume root), not a claim about the physical disk.
    let same_local_volume = match (sv.local_root(), tv.local_root()) {
        (Some(source), Some(target)) => {
            crate::foundation::volume::same_device(source.display_path(), target.display_path())
        }
        _ => false,
    };
    let pair = super::super::archive::shared::Pair {
        job,
        source: sv,
        target: tv,
    };
    let shared = job.shared_history.then(|| pair.observe()).transpose()?;
    if shared.as_ref().is_some_and(|v| v.revision.repair.is_some()) {
        ctx.log(crate::model::event::LogLevel::Warn, "archive",
            "Interrupted history publication verified. Apply will restore its missing metadata before any file changes. Use Storage to repair only the history.");
    }
    let (mut s, mut t, scoped) = if let Some(update) = update {
        use scan::vfs::incremental::refresh;
        // A different initiator may have advanced the head while our watcher was idle.
        if !update.matches(shared.as_ref().map(|view| &view.revision)) {
            return Ok(None);
        }
        let (left, right) = schedule_scans(
            same_local_volume,
            || {
                refresh(
                    sv,
                    opt,
                    ctx,
                    scan::ScanStage::Source,
                    update.source,
                    &update.paths,
                    shared.is_some(),
                )
            },
            || {
                refresh(
                    tv,
                    opt,
                    ctx,
                    scan::ScanStage::Target,
                    update.target,
                    &update.paths,
                    shared.is_some(),
                )
            },
        )?;
        let (Some(left), Some(right)) = (left, right) else {
            return Ok(None);
        };
        (left, right, Some(update.paths))
    } else {
        let (s, t) = schedule_scans(
            same_local_volume,
            || scan::scan_root(sv, opt, ctx, scan::ScanStage::Source),
            || scan::scan_root(tv, opt, ctx, scan::ScanStage::Target),
        )?;
        (s, t, None)
    };
    // The consented degradations ride on the snapshot itself — a table must say how its
    // evidence was gathered
    {
        use crate::pipeline::guard::caps::CapSeverity;
        let lines_for = |side: &str| {
            caps_report
                .items
                .iter()
                .filter(|i| i.severity != CapSeverity::Info && (i.side == side || i.side == "both"))
                .map(|i| i.render())
                .collect::<Vec<_>>()
        };
        if let Some(n) = s.header.vfs.as_mut() {
            n.degraded = lines_for("source");
        }
        if let Some(n) = t.header.vfs.as_mut() {
            n.degraded = lines_for("target");
        }
    }
    let (archive, revision) = match shared {
        Some(view) => {
            if view.table.is_none() {
                ctx.log(crate::model::event::LogLevel::Warn, "archive", "First shared Compare. Review missing files before Apply establishes the baseline");
            }
            (view.table, Some(view.revision))
        }
        None => (
            super::super::load_comparison_archive(job, opt, &s.header, &t.header, ctx)?,
            None,
        ),
    };
    // Escalation and full-file checks extend the totals as work is discovered.
    let pp = crate::obs::progress::PhaseProgress::begin(
        ctx,
        Phase::Compare,
        Some(format!(
            "{} × {} entries",
            s.header.entry_count, t.header.entry_count
        )),
        0,
        0,
    );
    let plan = compare::compare(&s, &t, &job.mode, archive.as_ref(), false, &copts);
    // Disagreement escalation: in the sampled evidence tier, a file whose digests match but whose
    // mtimes fall outside the effective window above may not simply be ruled identical (the knob
    // can turn this off)
    let rr = job.rigor_resolved();
    let mut plan = if opt.sampled && rr.escalate {
        escalate_sampled_disagreements(
            job,
            plan,
            EscalationSide {
                table: &mut s,
                vfs: sv,
            },
            EscalationSide {
                table: &mut t,
                vfs: tv,
            },
            ctx,
            &pp,
        )?
    } else {
        plan
    };
    let mut stale = super::protection::strengthen(
        &mut plan,
        archive.as_ref(),
        &copts,
        sv.as_ref(),
        tv.as_ref(),
        opt.use_cache,
        &pp,
    )?;
    if stale.is_none() {
        stale = compare::offer_resolutions(
            &mut plan,
            &s,
            &t,
            &copts,
            &opt.filter,
            |side, file| {
                let root = match side {
                    crate::model::plan::Side::Source => sv,
                    crate::model::plan::Side::Target => tv,
                };
                let mut hash = file.identity.plan_hash();
                let matches = super::protection::strengthen_hash(
                    root.as_ref(),
                    side.as_str(),
                    file.path.as_str(),
                    file.size,
                    &mut hash,
                    opt.use_cache,
                    &pp,
                )?;
                Ok(hash.filter(|_| matches))
            },
            |op| super::protection::validate_absences(op, sv.as_ref(), tv.as_ref()).is_ok(),
        )?;
    }
    if let Some(path) = stale {
        if !opt.use_cache {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("content changed during Compare, run Compare again: {path}"),
            ));
        }
        pp.finish()?;
        ctx.log(
            crate::model::event::LogLevel::Warn,
            "compare",
            format!("content disagrees with cached evidence for {path}. Repeating Compare without cached hashes."),
        );
        return Ok(None);
    }
    if let Some(expected) = &revision {
        pair.unchanged(expected)?;
    }
    // A rename, a directory removal or an action beyond the freshly observed
    // paths requires a complete membership check before it can be reviewed.
    if let Some(paths) = scoped {
        if plan.ops.iter().any(|op| {
            !paths.contains(&op.path)
                || op.from.as_ref().is_some_and(|path| !paths.contains(path))
                || matches!(
                    op.action,
                    Action::Move | Action::DeleteDir | Action::Delete | Action::Conflict
                )
                || (job.autoscan_auto_apply && op.action.is_executable())
        }) {
            pp.finish()?;
            return Ok(None);
        }
    }
    plan.header.shared_history = revision;
    pp.finish()?;
    Ok(Some(CompareOutcome {
        plan,
        source: s,
        target: t,
        compare_options: copts,
    }))
}

/// One side of an escalation: the snapshot whose evidence is corrected, together with the backend
/// the file is re-read through.
///
/// They travel as one value because they must describe the same root. As two independent
/// parameters, handing the source table with the target backend type-checks, and the resulting
/// plan would be built from a full hash of the wrong file.
pub(super) struct EscalationSide<'a> {
    pub(super) table: &'a mut TableArtifact,
    pub(super) vfs: &'a std::sync::Arc<dyn crate::fs::vfs::Vfs>,
}

/// The escalation rule: when the two signals fight (the sampled digest says "identical", mtime says "touched"), believe neither silently —
/// **escalate that file to a full hash on both sides** and rule again. This shrinks the blind spot of fast/balanced/standard from
/// "any change outside the sampling window" to "outside the sampling window *and* timestamp-preserving" (≈ the timestomp case).
/// The escalation set is naturally tiny (near zero on a normal tree), so reading each one in full
/// costs next to nothing. Reads stay on the VFS surface so local and protocol roots get the same
/// safety rule and the same classified failures.
pub(super) fn escalate_sampled_disagreements(
    job: &Job,
    mut plan: Plan,
    source: EscalationSide<'_>,
    target: EscalationSide<'_>,
    ctx: &crate::obs::progress::RunCtx,
    pp: &crate::obs::progress::PhaseProgress<'_>,
) -> std::io::Result<Plan> {
    use crate::model::digest::Blake3Digest;
    use crate::model::event::LogLevel;
    use crate::model::plan::Side;
    use crate::model::table::{FileIdentityObservation, ObservedFile};

    let EscalationSide {
        table: s,
        vfs: source,
    } = source;
    let EscalationSide {
        table: t,
        vfs: target,
    } = target;
    // The same equality window used by the comparison above. Protocol roots such as FTP can be
    // coarser than the job default, and that precision must not manufacture escalation work.
    let options = job.compare_opts();
    let slack_ms = options
        .mtime_window_ms
        .max(source.caps().mtime_precision_ms as i64)
        .max(target.caps().mtime_precision_ms as i64);

    // Escalation reads the raw snapshots. A matching spelling inside a conflicting
    // or unread folder cannot reintroduce an Update excluded by the planner.
    let excluded = compare::PathScope::from_paths(
        plan.ops
            .iter()
            .filter(|op| op.action == Action::Conflict)
            .map(|op| op.path.as_str())
            .chain(
                plan.header
                    .source_unread_paths
                    .iter()
                    .chain(&plan.header.target_unread_paths)
                    .map(String::as_str),
            ),
        options.case_insensitive,
    );
    let sampled_key = |file: &ObservedFile| {
        matches!(file.identity, FileIdentityObservation::SampledBlake3 { .. }).then(|| {
            crate::foundation::text::norm_key(file.path.as_str(), options.case_insensitive)
        })
    };
    let target_by_path: std::collections::HashMap<_, _> = t
        .entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let file = entry.as_file()?;
            Some((sampled_key(file)?, (index, file)))
        })
        .collect();
    let suspects: Vec<(usize, usize, &ObservedFile, &ObservedFile)> = s
        .entries
        .iter()
        .enumerate()
        .filter_map(|(source_index, entry)| {
            let source_entry = entry.as_file()?;
            let &(target_index, target_entry) = target_by_path.get(&sampled_key(source_entry)?)?;
            Some((source_index, target_index, source_entry, target_entry))
        })
        .filter(|(_, _, source_entry, target_entry)| {
            matches!(
                (&source_entry.identity, &target_entry.identity),
                (
                    FileIdentityObservation::SampledBlake3 { digest: left },
                    FileIdentityObservation::SampledBlake3 { digest: right }
                ) if left == right
                    && compare::mtime_outside_window(source_entry.mtime_ms, target_entry.mtime_ms, slack_ms)
                    && !excluded.covers(source_entry.path.as_str())
            )
        })
        .collect();
    drop(target_by_path);
    if suspects.is_empty() {
        return Ok(plan);
    }
    let bytes_total = suspects.iter().fold(0u64, |total, (_, _, source, target)| {
        total
            .saturating_add(source.size)
            .saturating_add(target.size)
    });
    pp.set_totals(suspects.len() as u64, bytes_total);
    ctx.log(
        LogLevel::Info,
        "compare",
        format!(
            "escalation: {} file(s) with equal sampled digests but mtimes outside the comparison window — re-verifying both sides in full",
            suspects.len()
        ),
    );
    // One VFS object can represent a single protocol session (FTP is the canonical case), so
    // escalation must not open multiple suspects concurrently behind that backend's back. The
    // set is normally empty or one item; sequential reads are the safe and realistic schedule.
    let escalated: Vec<(usize, usize, Blake3Digest, Blake3Digest, Option<Op>)> = suspects
        .iter()
        .map(
            |(source_index, target_index, se, te)| -> std::io::Result<(
                usize,
                usize,
                Blake3Digest,
                Blake3Digest,
                Option<Op>,
            )> {
                let hs = super::protection::full_hash(source.as_ref(), Side::Source.as_str(), se.path.as_str(), se.size, false, pp)?.0;
                let ht = super::protection::full_hash(target.as_ref(), Side::Target.as_str(), te.path.as_str(), te.size, false, pp)?.0;
                let op = if hs == ht {
                    None
                } else {
                    let reason =
                        "escalated: sampled digests equal, mtime differs, full hashes differ";
                    match job.mode.as_str() {
                        // mirror: source wins unconditionally
                        "mirror" => Some(Op {
                            prior: None,
                            side: Side::Target,
                            action: Action::Update,
                            path: se.path.as_str().to_owned(),
                            from: None,
                            size: Some(se.size),
                            mtime_ms: Some(se.mtime_ms),
                            hash: Some(hs.as_str().to_owned()),
                            link: None,
                            mode: None,
                            reason: reason.into(),
                        }),
                        // sync: both sides differ in content with no attribution → report the conflict honestly, a human rules
                        "sync" => Some(Op {
                            prior: None,
                            side: Side::Target,
                            action: Action::Conflict,
                            path: se.path.as_str().to_owned(),
                            from: None,
                            size: Some(se.size),
                            mtime_ms: Some(se.mtime_ms),
                            hash: None,
                            link: None,
                            mode: None,
                            reason: reason.into(),
                        }),
                        // enrich: update only when source is strictly newer
                        _ => {
                            if se.mtime_ms > te.mtime_ms.saturating_add(slack_ms) {
                                Some(Op {
                                    prior: None,
                                    side: Side::Target,
                                    action: Action::Update,
                                    path: se.path.as_str().to_owned(),
                                    from: None,
                                    size: Some(se.size),
                                    mtime_ms: Some(se.mtime_ms),
                                    hash: Some(hs.as_str().to_owned()),
                                    link: None,
                                    mode: None,
                                    reason: reason.into(),
                                })
                            } else {
                                None
                            }
                        }
                    }
                };
                pp.item_done(se.path.as_str());
                Ok((*source_index, *target_index, hs, ht, op))
            },
        )
        .collect::<std::io::Result<Vec<_>>>()?;

    // The returned snapshots are the retained comparison evidence. Once escalation has measured a
    // stronger full hash, keep it there so every later evidence view reaches the same verdict as
    // the plan instead of re-reading the obsolete sampled digest.
    let mut extra = Vec::new();
    for (source_index, target_index, source_hash, target_hash, mut operation) in escalated {
        s.entries[source_index].as_file_mut().unwrap().identity =
            FileIdentityObservation::FullBlake3 {
                digest: source_hash,
            };
        t.entries[target_index].as_file_mut().unwrap().identity =
            FileIdentityObservation::FullBlake3 {
                digest: target_hash,
            };
        if let Some(op) = operation.as_mut().filter(|op| op.action == Action::Update) {
            let old = t.entries[target_index].as_file().unwrap();
            op.bind_update_paths(old.path.as_str(), s.entries[source_index].path().as_str());
            op.prior = Some(Box::new(crate::model::plan::PriorEntry::file(old)));
        }
        if let Some(operation) = operation {
            extra.push(operation);
        }
    }
    if !extra.is_empty() {
        ctx.log(LogLevel::Warn, "compare", format!("escalation confirmed {} file(s) really do differ in content (changes outside the sampling window); added to the plan", extra.len()));
        let new_conflicts = extra
            .iter()
            .filter(|o| o.action == Action::Conflict)
            .count() as u64;
        plan.header.op_count += extra.len() as u64;
        plan.header.conflict_count += new_conflicts;
        plan.ops.extend(extra);
    }
    Ok(plan)
}
