use crate::job::{Job, SingleTargetJob};
use crate::model::event::Phase;
use crate::model::table::{TableArtifact, TableHeader};
use crate::obs::progress::{PhaseProgress, RunCtx};
use crate::pipeline::{compare, scan};
use crate::run::{scan_opts, CompareOutcome};

use super::configuration::build_peer_scan_arguments;
use super::link::PeerLink;
use super::probe::probe_peer;

fn validate_scan(
    header: &TableHeader,
    root: &str,
    host: &str,
    options: &scan::ScanOptions,
) -> std::io::Result<()> {
    if header.root != root
        || header.host != host
        || header.evidence != scan::evidence_tier(options.hash, options.sampled)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the peer snapshot does not match the requested root, probed host or evidence tier",
        ));
    }
    Ok(())
}

pub(super) fn scan_target(
    link: &PeerLink,
    job: &Job,
    ctx: &RunCtx,
    phase: Phase,
) -> std::io::Result<TableArtifact> {
    let arguments = build_peer_scan_arguments(job, &link.peer_root);
    ctx.checkpoint()?;
    // The peer scans on its own disk, so this process has no totals until the table returns.
    let progress = PhaseProgress::begin(
        ctx,
        phase,
        Some(format!("ssh:{} {}", link.host, link.peer_root)),
        0,
        0,
    );
    let bytes = link.session.capture(&link.command(&arguments), ctx)?;
    let snapshot = TableArtifact::read_snapshot(std::io::BufReader::new(&bytes[..]))?;
    validate_scan(
        &snapshot.header,
        &link.peer_root,
        &link.peer_host,
        &scan_opts(job),
    )?;
    progress.finish()?;
    Ok(snapshot)
}

/// Compare a local source snapshot with the complete snapshot returned by the peer.
pub fn compare_peer_job_detailed(
    name: &str,
    job: &SingleTargetJob,
    ctx: &crate::obs::progress::RunCtx,
) -> std::io::Result<CompareOutcome> {
    let configuration = job.configuration();
    let link = probe_peer(name, job, ctx)?;

    let t = scan_target(&link, configuration, ctx, Phase::ScanTarget)?;

    let mut v = crate::pipeline::guard::Verdict::default();
    crate::pipeline::guard::roots::check_root(
        "source",
        configuration.source_path(),
        configuration.require_marker,
        &mut v,
    );
    crate::run::fail_on_root_blockers(&v, ctx, Some(name))?;
    let options = scan_opts(configuration);
    let s = scan::scan_ctx(
        configuration.source_path(),
        &options,
        ctx,
        scan::ScanStage::Source,
    )?;
    let archive =
        crate::run::load_comparison_archive(configuration, &options, &s.header, &t.header, ctx)?;
    let pp_cmp = PhaseProgress::begin(
        ctx,
        Phase::Compare,
        Some(format!(
            "{} × {} entries",
            s.header.entry_count, t.header.entry_count
        )),
        0,
        0,
    );
    let copts = configuration.compare_opts();
    let plan = compare::compare(&s, &t, &configuration.mode, archive.as_ref(), false, &copts);
    pp_cmp.finish()?;
    Ok(CompareOutcome {
        plan,
        source: s,
        target: t,
        compare_options: copts,
    })
}

#[test]
fn reject_peer_snapshots_from_another_host_root_or_evidence_tier() {
    use crate::fs::vfs::{memory::MemVfs, Vfs};
    use std::sync::Arc;

    let root = Arc::new(MemVfs::new("peer-scan")) as Arc<dyn Vfs>;
    let opt = scan_opts(&Job::default());
    let mut header = scan::scan_root(&root, &opt, &RunCtx::null(), scan::ScanStage::Target)
        .unwrap()
        .header;
    let (path, host) = (header.root.clone(), header.host.clone());
    validate_scan(&header, &path, &host, &opt).unwrap();
    assert!(validate_scan(&header, "different-root", &host, &opt).is_err());
    assert!(validate_scan(&header, &path, "different-host", &opt).is_err());
    header.evidence = crate::model::table::TableEvidence::None;
    assert!(validate_scan(&header, &path, &host, &opt).is_err());
}
