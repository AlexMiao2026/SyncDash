//! Rewriting the archive after a successful apply.
//!
//! A conflicting observation never becomes the baseline. When one file was deleted and
//! the other edited, only their previous common version can establish the conflict again.

use super::agreement::reconcile;
use super::binding::{check, job_binding};
use super::publish::*;
use super::target::ArchiveTarget;
use crate::job::Job;
use crate::model::event::{LogLevel, Phase};
use crate::model::plan::Plan;
use crate::model::table::TableArtifact;
use crate::pipeline::scan;

/// Scan both roots only when there is an archive to publish. The caller owns the target
/// transport, including the live session when the far end runs SyncDash itself.
///
/// Use the effective comparison options because archive digests are only comparable within
/// the same evidence tier.
pub(crate) fn refresh_archive_with(
    job: &Job,
    plan: &Plan,
    sv: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    opt: &scan::ScanOptions,
    ctx: &crate::obs::progress::RunCtx,
    published: &crate::pipeline::apply::PublishedCopies,
    scan_target: impl FnOnce(&scan::ScanOptions) -> std::io::Result<TableArtifact>,
) -> bool {
    let Some(arch_path) = &job.archive else {
        ctx.log(
            crate::model::event::LogLevel::Warn,
            "run",
            "hint: sync job without `archive` — add one so deletions/moves can be attributed next time",
        );
        return true;
    };
    let scans = scan::scan_root(
        sv,
        opt,
        ctx,
        scan::ScanStage::Refresh(crate::model::plan::Side::Source),
    )
    .map_err(|e| ("source", e))
    .and_then(|source| {
        scan_target(opt)
            .map(|target| (source, target))
            .map_err(|e| ("target", e))
    });
    let (mut snap, target) = match scans {
        Ok(pair) => pair,
        Err((side, e)) => {
            if crate::obs::progress::is_cancelled(&e) && ctx.ctl.cancelled() {
                return false;
            }
            ctx.sink.emit(crate::model::event::ProgressEvent::Error {
                phase: Phase::Refresh,
                ts_ms: crate::foundation::time::now_ms(),
                path: arch_path.display().to_string(),
                action: "archive-scan".into(),
                side: side.into(),
                message: e.to_string(),
            });
            return false;
        }
    };
    let saved = (|| -> std::io::Result<()> {
        let pp = crate::obs::progress::PhaseProgress::begin(
            ctx,
            crate::model::event::Phase::Archive,
            Some(arch_path.display().to_string()),
            1,
            0,
        );
        pp.checkpoint()?;
        check_observations(plan, &snap, &target)?;
        let binding = job_binding(job, &snap.header, &target.header)?;
        let archive = ArchiveTarget::open_for_write(arch_path)?;
        let lock = archive.acquire_lock()?;
        let previous = archive.load_or_migrate(&lock)?;
        let usable = match previous.as_ref() {
            Some(old)
                if !check(&old.header, &binding)?
                    || old.header.evidence != snap.header.evidence =>
            {
                let reason = if old.header.root != binding {
                    "unbound"
                } else {
                    "previous-tier"
                };
                let digest = hash_file(&archive.parent, &archive.relative)?;
                let backup = archive.migration_path(&format!("{digest}.{reason}.backup"))?;
                publish_immutable_copy(&archive.parent, &archive.relative, &backup, &digest)?;
                ctx.log(
                    LogLevel::Warn,
                    "run",
                    format!(
                        "{reason} archive retained beside the new archive at {}",
                        backup.as_str()
                    ),
                );
                None
            }
            other => other,
        };
        reconcile(job, plan, &mut snap, &target, usable, published);
        snap.header.root = binding;
        pp.checkpoint()?;
        write_archive_to(
            &archive,
            &lock,
            |writer| snap.write_to(writer),
            || pp.checkpoint(),
        )?;
        ctx.log(
            crate::model::event::LogLevel::Info,
            "run",
            format!("archive refreshed: {}", arch_path.display()),
        );
        pp.item_done(&arch_path.display().to_string());
        pp.finish()?;
        Ok(())
    })();
    if let Err(e) = saved {
        if crate::obs::progress::is_cancelled(&e) && ctx.ctl.cancelled() {
            return false;
        }
        ctx.sink.emit(crate::model::event::ProgressEvent::Error {
            phase: crate::model::event::Phase::Archive,
            ts_ms: crate::foundation::time::now_ms(),
            path: arch_path.display().to_string(),
            action: "archive".into(),
            side: "source".into(),
            message: e.to_string(),
        });
        return false;
    }
    !ctx.ctl.cancelled()
}

pub(super) fn check_observations(
    plan: &Plan,
    snap: &TableArtifact,
    target: &TableArtifact,
) -> std::io::Result<()> {
    if snap.header.root != plan.header.source_root
        || target.header.root != plan.header.target_root
        || snap.header.host != plan.header.source_host
        || target.header.host != plan.header.target_host
        || snap.header.evidence != target.header.evidence
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "archive refresh did not observe the compared roots at the same evidence tier",
        ));
    }
    Ok(())
}
