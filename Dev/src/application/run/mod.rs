//! Only `run` dispatches transport through `is_peer_target` and `is_peer_job`. Validation also
//! reads `spec::is_peer` to check stored configuration. Mounted and VFS roots (including
//! `sftp://`) execute here. A `peer://` target applies the reviewed package on its own disk.

pub mod archive;
pub use archive::shared::pairing;
pub mod diagnostics;
/// Focused pipeline smoke and safety checks; test fixtures do not ship in the binary.
#[cfg(test)]
pub mod e2e;
pub mod history;
pub mod local;
pub mod peer;
pub mod recovery;
pub mod roots;
pub mod storage;
pub mod undo;
pub mod watch;

use crate::job::{Job, SingleTargetJob};

use crate::model::plan::{Op, Plan};
use crate::model::table::TableArtifact;

use crate::pipeline::{compare::CompareOptions, scan};
use local::{compare_job_detailed, run_local_job};
use peer::{compare_peer_job_detailed, preflight_peer_job, run_peer_job};
pub use roots::resolve_root;

#[derive(Clone, Debug)]
pub struct ApplyRequirements {
    pub verdict: crate::pipeline::guard::Verdict,
    pub capabilities: crate::pipeline::guard::caps::CapReport,
}

/// Only `BeforeWrite` allows the desktop to reuse reviewed authorization after refusal. Zero
/// completions can hide a failed first write, and peer errors can occur after `apply-pack` starts.
#[derive(Debug)]
pub enum ApplyExecution {
    BeforeWrite(ApplyCompletion),
    WriteStarted(ApplyCompletion),
}

#[derive(Debug)]
pub enum ApplyCompletion {
    Outcome(crate::obs::progress::ApplyOutcome),
    Error(std::io::Error),
}

impl ApplyExecution {
    pub(crate) fn rejected(outcome: crate::obs::progress::ApplyOutcome) -> Self {
        Self::BeforeWrite(ApplyCompletion::Outcome(outcome))
    }

    pub(crate) fn started(outcome: crate::obs::progress::ApplyOutcome) -> Self {
        Self::WriteStarted(ApplyCompletion::Outcome(outcome))
    }

    pub(crate) fn failed_before_write(error: std::io::Error) -> Self {
        Self::BeforeWrite(ApplyCompletion::Error(error))
    }

    pub(crate) fn failed_after_write(error: std::io::Error) -> Self {
        Self::WriteStarted(ApplyCompletion::Error(error))
    }

    pub fn writes_started(&self) -> bool {
        matches!(self, Self::WriteStarted(_))
    }

    pub fn into_result(self) -> std::io::Result<crate::obs::progress::ApplyOutcome> {
        match self {
            Self::BeforeWrite(ApplyCompletion::Outcome(outcome))
            | Self::WriteStarted(ApplyCompletion::Outcome(outcome)) => Ok(outcome),
            Self::BeforeWrite(ApplyCompletion::Error(error))
            | Self::WriteStarted(ApplyCompletion::Error(error)) => Err(error),
        }
    }
}

/// Resolve presets and overrides. Quick uses metadata, fast and balanced reuse cached samples,
/// standard samples afresh and paranoid reads every byte.
pub fn scan_opts(job: &Job) -> scan::ScanOptions {
    let filter =
        crate::pipeline::filter::PathFilter::build_full(&job.include, &job.exclude, &job.deletable);
    let r = job.rigor_resolved();
    scan::ScanOptions {
        hash: r.hash,
        sampled: r.sampled,
        use_cache: r.use_cache,
        symlinks_direct: job.symlinks == "direct",
        filter,
    }
}

/// Resolve a single evidence tier for Compare and archive refresh. If either backend cannot serve
/// ranges, read both roots in full. Mixing sampled and full hashes can turn a deletion into a
/// persistent edit-versus-delete conflict.
pub fn effective_scan_opts(
    job: &Job,
    sv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    tv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
) -> scan::ScanOptions {
    let mut opt = scan_opts(job);
    // Three sampled windows cannot attribute a mid-file edit. Block-enabled
    // pairs measure both sides in full, including on archive refresh. Never
    // promote a historic sample or a cached transfer receipt into authority.
    if job.shared_history
        || scan::ssh_blocks::uses_full_evidence(job.delta, sv.as_ref(), tv.as_ref())
    {
        opt.hash = true;
        opt.sampled = false;
        opt.use_cache = false;
    } else if opt.sampled && !(sv.caps().ranged_read.yes() && tv.caps().ranged_read.yes()) {
        opt.sampled = false;
    }
    opt
}

/// Use the snapshot's `none`, `sampled` or `full` label for archive checks and peer `--evidence`.
pub fn evidence_label(opt: &scan::ScanOptions) -> &'static str {
    scan::evidence_tier(opt.hash, opt.sampled).as_str()
}

fn load_comparison_archive(
    job: &Job,
    options: &scan::ScanOptions,
    source: &crate::model::table::TableHeader,
    target: &crate::model::table::TableHeader,
    ctx: &crate::obs::progress::RunCtx,
) -> std::io::Result<Option<TableArtifact>> {
    if job.mode != "sync" {
        return Ok(None);
    }
    let Some(path) = &job.archive else {
        return Ok(None);
    };
    let Some(archive) = archive::load_archive(path)? else {
        return Ok(None);
    };
    if !archive::check_binding(&archive.header, &archive::job_binding(job, source, target)?)? {
        ctx.log(
            crate::model::event::LogLevel::Warn,
            "compare",
            "archive has no root-pair identity. Using safe mode without deletion attribution. A successful Apply will back up the old archive and record this pair.",
        );
        return Ok(None);
    }

    let expected = evidence_label(options);
    let actual = archive.header.evidence.as_str();
    if actual != expected {
        ctx.log(
            crate::model::event::LogLevel::Warn,
            "compare",
            format!(
                "archive was written with {actual} evidence but this run compares at {expected} — \
                 the two cannot be matched, so it is being ignored for this run. Sync falls back \
                 to safe mode (fills both ways, reports differences, deletes nothing). The next \
                 successful run rewrites it at {expected}."
            ),
        );
        return Ok(None);
    }
    Ok(Some(archive))
}

/// Each lane checks the roots it owns. Both return all blockers joined by `"; "` in one `NotFound`
/// error for desktop callers. The peer log prefix identifies the job.
pub(crate) fn fail_on_root_blockers(
    verdict: &crate::pipeline::guard::Verdict,
    ctx: &crate::obs::progress::RunCtx,
    prefix: Option<&str>,
) -> std::io::Result<()> {
    for warning in &verdict.warnings {
        let line = match prefix {
            Some(name) => format!("[{name}] warning: {warning}"),
            None => format!("warning: {warning}"),
        };
        ctx.log(crate::model::event::LogLevel::Warn, "compare", line);
    }
    if !verdict.ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            verdict.blockers.join("; "),
        ));
    }
    Ok(())
}

/// Recognize `peer://` execution even before validation rejects multiple targets. `sftp://` still
/// runs in this process.
pub fn is_peer_job(job: &Job) -> bool {
    job.targets
        .iter()
        .any(|target| crate::fs::vfs::spec::is_peer(target))
}

fn is_peer_target(job: &SingleTargetJob) -> bool {
    crate::fs::vfs::spec::is_peer(job.target())
}

/// Resolve `|mount=` from the first parsed peer target for the peer link, Apply and desktop.
/// Missing or empty mounts permit pushes only. A valid peer job has exactly one target.
pub fn peer_pull_mount(job: &Job) -> Option<std::path::PathBuf> {
    let peer_target = job
        .targets
        .iter()
        .find(|target| crate::fs::vfs::spec::is_peer(target))?;
    let crate::fs::vfs::spec::RootSpec::Endpoint(peer_spec) =
        crate::fs::vfs::spec::parse(peer_target)
    else {
        return None;
    };
    peer_spec
        .opt("mount")
        .filter(|mount| !mount.is_empty())
        .map(std::path::PathBuf::from)
}

pub fn compare_run_kind(job: &SingleTargetJob) -> crate::run::history::RunKind {
    if is_peer_target(job) {
        crate::run::history::RunKind::PeerCompare
    } else {
        crate::run::history::RunKind::Compare
    }
}

pub fn apply_run_kind(job: &SingleTargetJob) -> crate::run::history::RunKind {
    if is_peer_target(job) {
        crate::run::history::RunKind::PeerApply
    } else {
        crate::run::history::RunKind::Apply
    }
}

pub fn compare(
    name: &str,
    job: &SingleTargetJob,
    ctx: &crate::obs::progress::RunCtx,
) -> std::io::Result<CompareOutcome> {
    if is_peer_target(job) {
        compare_peer_job_detailed(name, job, ctx)
    } else {
        compare_job_detailed(job, ctx)
    }
}

pub fn compare_capabilities(
    job: &SingleTargetJob,
) -> std::io::Result<crate::pipeline::guard::caps::CapReport> {
    if is_peer_target(job) {
        Ok(crate::pipeline::guard::caps::CapReport::default())
    } else {
        local::compare_capabilities(job)
    }
}

pub fn apply_requirements(
    job: &SingleTargetJob,
    plan: &Plan,
    ops: &[Op],
) -> std::io::Result<ApplyRequirements> {
    if is_peer_target(job) {
        Ok(ApplyRequirements {
            verdict: preflight_peer_job(job, plan, ops),
            capabilities: peer::apply_capabilities(job, ops),
        })
    } else {
        local::apply_requirements(job, plan, ops)
    }
}

/// Apply with an explicit mutation boundary. New interactive callers should use this form so a
/// refused run can preserve its reviewed Compare result without guessing from text or counters.
pub fn apply_classified(
    name: &str,
    job: &SingleTargetJob,
    plan: &Plan,
    ops: &[Op],
    trash: Option<std::path::PathBuf>,
    verbose: bool,
    ctx: &crate::obs::progress::RunCtx,
) -> ApplyExecution {
    if is_peer_target(job) {
        peer::apply_peer_job_with_classified(name, job, plan, ops, verbose, ctx)
    } else {
        local::apply_job_guarded_with_classified(job, plan, ops, trash, verbose, ctx)
    }
}

/// Both Apply lanes report one error per blocker and zero changes.
pub(crate) fn refused_by_preflight(
    ctx: &crate::obs::progress::RunCtx,
    blockers: &[String],
    skipped: usize,
) -> crate::obs::progress::ApplyOutcome {
    use crate::model::event::{Phase, ProgressEvent};
    for blocker in blockers {
        ctx.sink.emit(ProgressEvent::Error {
            phase: Phase::Apply,
            ts_ms: crate::foundation::time::now_ms(),
            path: String::new(),
            action: "preflight".into(),
            side: "target".into(),
            message: blocker.clone(),
        });
    }
    crate::obs::progress::ApplyOutcome {
        done: 0,
        skipped: skipped as u64,
        errors: 1,
        bytes_copied: 0,
        cancelled: false,
    }
}

/// Dry runs count every planned operation as skipped before filtering. Authorized Apply receives
/// only executable rows and the recorder's context.
pub(crate) fn execute_planned_run(
    name: &str,
    job: &SingleTargetJob,
    plan: &Plan,
    do_apply: bool,
    ctx: &crate::obs::progress::RunCtx,
    apply: impl FnOnce(
        &[Op],
        &crate::obs::progress::RunCtx,
    ) -> std::io::Result<crate::obs::progress::ApplyOutcome>,
) -> std::io::Result<(u64, u64, u64, u64)> {
    for op in &plan.ops {
        println!("{}", serde_json::to_string(op)?);
    }
    if !do_apply {
        println!("{}", crate::foundation::fmt::DRY_RUN_HINT);
        return Ok((0, plan.ops.len() as u64, 0, plan.header.conflict_count));
    }
    let ops: Vec<Op> = plan
        .ops
        .iter()
        .filter(|o| o.action.is_executable())
        .cloned()
        .collect();
    let t0 = std::time::Instant::now();
    let rec = history::Recorder::start(
        history::RunSubject::for_job(name, job),
        apply_run_kind(job),
        ctx,
        &ops,
    );
    let out = apply(&ops, &rec.ctx)?;
    let _ = rec.finish(&out, t0.elapsed().as_millis() as u64);
    Ok((
        out.done,
        out.skipped,
        out.errors,
        plan.header.conflict_count,
    ))
}

/// One job end to end: compare, then apply if asked. Returns (done, skipped, errors, conflicts).
pub fn run_job(
    name: &str,
    job: &Job,
    do_apply: bool,
    verbose: bool,
) -> std::io::Result<(u64, u64, u64, u64)> {
    validate_job(job)?;
    if is_peer_job(job) {
        let target = job
            .select_target(0)
            .map_err(|reason| std::io::Error::new(std::io::ErrorKind::InvalidInput, reason))?;
        run_peer_job(name, &target, do_apply, verbose)
    } else {
        run_local_job(name, job, do_apply, verbose)
    }
}

fn validate_job(job: &Job) -> std::io::Result<()> {
    job.validate()
        .map_err(|reason| std::io::Error::new(std::io::ErrorKind::InvalidInput, reason))
}

/// One connected backend's capability sheet, rendered for `syncdash caps`.
pub fn describe_root(phrase: &str) -> std::io::Result<String> {
    use std::fmt::Write as _;
    let v = resolve_root(phrase)?;
    let c = v.caps();
    let mut out = String::new();
    let _ = writeln!(out, "root:      {}", v.display());
    let _ = writeln!(out, "identity:  {}", v.identity());
    if let Some(info) = v.server_info() {
        let _ = writeln!(out, "server:    {info}");
    }
    let _ = writeln!(out, "protocol:  {}", c.protocol);
    let _ = writeln!(
        out,
        "local lane: {}",
        if v.local_root().is_some() {
            "yes (retained root descriptor)"
        } else {
            "no (generic VFS lane)"
        }
    );
    let _ = writeln!(
        out,
        "medium:    {}  (preserved originals → {})",
        c.medium.as_str(),
        if c.local_trash {
            "this machine's trash store, or in-root trash for shared jobs"
        } else {
            "<root>/.syncdash/trash/<run>/, by rename"
        }
    );
    let _ = writeln!(out, "mtime precision: {} ms", c.mtime_precision_ms);
    let _ = writeln!(out, "name rules: {}{}", c.name_rules.as_str(), match c.name_rules {
        crate::fs::vfs::NameRules::Windows =>
            "  (no <>:\"|?*, no trailing dot or space, no reserved device names — such paths are refused at plan time)",
        crate::fs::vfs::NameRules::Posix => "",
        crate::fs::vfs::NameRules::Unknown =>
            "  (this protocol does not reveal the server's OS — risky names are warned about, not refused)",
    });
    let cap = |s: crate::fs::vfs::Support| match s {
        crate::fs::vfs::Support::Yes => "yes",
        crate::fs::vfs::Support::No => "NO",
        crate::fs::vfs::Support::Unknown => "unknown",
    };
    let _ = writeln!(
        out,
        "set_mtime {}  fsync {}  rename_overwrite {}  ranged_read {}  write_at {}",
        cap(c.set_mtime),
        cap(c.fsync),
        cap(c.rename_overwrite),
        cap(c.ranged_read),
        cap(c.write_at)
    );
    let _ = writeln!(
        out,
        "exclusive_staged_file_publish {}  exclusive_entry_rename {}  exclusive_symlink_publish {}  durable_namespace {}",
        cap(c.exclusive_staged_file_publish),
        cap(c.exclusive_entry_rename),
        cap(c.exclusive_symlink_publish),
        cap(c.durable_namespace)
    );
    let _ = writeln!(
        out,
        "unix_mode {}  symlink {}  file_id {}  free_space {}  read_back {}",
        cap(c.unix_mode),
        cap(c.symlink),
        cap(c.file_id),
        cap(c.free_space),
        cap(c.read_back)
    );
    let _ = write!(out, "parallel streams: up to {}", c.max_parallel_streams);
    Ok(out)
}

/// Reuse the returned options when paging evidence so backend adjustments such as mtime precision
/// survive.
pub struct CompareOutcome {
    pub plan: Plan,
    pub source: TableArtifact,
    pub target: TableArtifact,
    pub compare_options: CompareOptions,
}

/// Scan the target on its peer instead of treating the phrase as a locally mounted root.
pub fn compare_peer_job_with(
    name: &str,
    job: &SingleTargetJob,
    ctx: &crate::obs::progress::RunCtx,
) -> std::io::Result<Plan> {
    compare_peer_job_detailed(name, job, ctx).map(|o| o.plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job_with_target(target: &str) -> Job {
        Job {
            targets: vec![target.to_string()],
            ..Default::default()
        }
    }

    /// Use parsed options to preserve scheme folding and whitespace handling.
    #[test]
    fn the_pull_mount_follows_the_parsed_phrase_rather_than_its_spelling() {
        assert!(is_peer_job(&job_with_target("PEER://mac/Users/ben/Code")));
        assert_eq!(
            peer_pull_mount(&job_with_target(
                "PEER://mac/Users/ben/Code|mount=/Volumes/peer"
            )),
            Some(std::path::PathBuf::from("/Volumes/peer"))
        );
        assert_eq!(
            peer_pull_mount(&job_with_target(
                "peer://mac/Users/ben/Code|exe=~/bin/syncdash| mount = /Volumes/peer"
            )),
            Some(std::path::PathBuf::from("/Volumes/peer"))
        );
        assert_eq!(
            peer_pull_mount(&job_with_target("peer://mac/Users/ben/Code|mount=")),
            None,
            "an empty value declares no mount, and Apply refuses source-side ops without one"
        );
        assert_eq!(
            peer_pull_mount(&job_with_target("peer://mac/Users/ben/Code")),
            None
        );
    }

    #[test]
    fn a_non_peer_target_has_no_pull_mount() {
        assert_eq!(
            peer_pull_mount(&job_with_target("sftp://host/srv|mount=/Volumes/peer")),
            None
        );
        assert_eq!(peer_pull_mount(&job_with_target("/Volumes/peer")), None);
    }
}
