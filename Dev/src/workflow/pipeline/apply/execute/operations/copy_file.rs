//! Copy and Update through delta-aware or generic staged publication.
//! A resumed stream must agree with the source and the staged bytes before preservation.

mod progress;
mod ssh_delta;
mod stream;

use std::io;
use std::sync::atomic::Ordering;

use crate::fs::vfs::VfsEntryKind;
use crate::model::plan::{Action, Op, Side};
use crate::obs::progress::PhaseProgress;
use crate::pipeline::scan::digest::SampledDigestBuilder;

use super::super::checkpoint::Inputs;
use super::super::delta::stage_delta_update;
use super::super::destination;
use super::super::file_transaction::{apply_commit_report, relative_path, READ_CHUNK};
use super::super::preservation::preserve;
use super::super::schedule::Shared;

/// Never update the cache from an unverified transfer. A conflicting cached
/// row must be forgotten or a fresh Compare can repeat this failure forever.
fn check_source(
    source: &dyn crate::fs::vfs::Vfs,
    op: &Op,
    sample: Option<SampledDigestBuilder>,
    full: Option<&str>,
) -> io::Result<()> {
    let Some(expected) = op.hash.as_deref() else {
        return Ok(());
    };
    let kind = if let Some(digest) = crate::model::digest::verifiable_digest(expected) {
        if full == Some(digest) {
            return Ok(());
        }
        "content"
    } else {
        if sample.is_some_and(|builder| {
            builder.finish().as_str() == crate::model::digest::digest_body(expected)
        }) {
            return Ok(());
        }
        "sample"
    };
    crate::store::hashcache::discard_disproved(source, op.other_path(), expected);
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "copy source {kind} changed after Compare: {}",
            op.other_path()
        ),
    ))
}

pub(in crate::pipeline::apply::execute) fn execute(
    sh: &Shared<'_>,
    op: &Op,
    pp: &PhaseProgress<'_>,
) -> std::io::Result<()> {
    use crate::fs::vfs::WriteHint;

    let (exec, other) = sh.exec_other(&op.side);
    let predecessor = destination::predecessor(sh, exec.as_ref(), op)?;
    let resumable = exec.caps().protocol == "sftp" || other.caps().protocol == "sftp";
    let mut progress = progress::TransferProgress::new(sh, op, resumable);
    let delta = ssh_delta::Delta::prepare(sh, op, predecessor.as_ref(), pp, &mut progress)?;
    let predecessor_digest = predecessor
        .as_ref()
        .map(|before| {
            destination::check_prior(
                sh,
                exec.as_ref(),
                op,
                before,
                resumable,
                delta.as_ref().map(ssh_delta::Delta::prior_hash),
                pp,
            )
        })
        .transpose()?
        .flatten();
    if let Some(parent) = crate::foundation::path::parent(&op.path) {
        sh.ensure_dir(&op.side, exec, parent)?;
    }
    // symlink op: create the link itself, don't copy content (a link is metadata; atomic writes don't apply)
    if let Some(target) = &op.link {
        sh.prepare_publication(op, None, None)?;
        if let Some(before) = &predecessor {
            destination::check_prior(sh, exec.as_ref(), op, before, false, None, pp)?;
            preserve(sh, op, exec, "overwritten", None, None, pp)?;
        }
        sh.check_before_mutation()?;
        exec.make_symlink(&op.path, target)?;
        return sh.record_publication(op, None);
    }

    // Keep the original source observation across any reconnect in either direction.
    let origin = op.other_path();
    let live_meta = if resumable || op.size.is_none() || op.mtime_ms.is_none() {
        other.stat(origin)?
    } else {
        None
    };
    if resumable
        && !live_meta.as_ref().is_some_and(|meta| {
            meta.kind == VfsEntryKind::File
                && op.size.is_none_or(|size| size == meta.size)
                && destination::planned_source_mtime_matches(sh, op, meta.mtime_ms)
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("copy source changed after Compare: {origin}"),
        ));
    }
    let planned_size = match op.size {
        Some(size) => size,
        None => {
            live_meta
                .as_ref()
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        format!("copy source disappeared after compare: {origin}"),
                    )
                })?
                .size
        }
    };
    pp.revise_total_bytes(op.size.unwrap_or(0), planned_size);
    let mut sample = op
        .hash
        .as_deref()
        .filter(|hash| crate::model::digest::is_sampled_digest(hash))
        .map(|_| SampledDigestBuilder::new(planned_size));

    let exec_local = sh.local_root_of(&op.side);
    let other_local = sh.local_root_of(match op.side {
        Side::Target => &Side::Source,
        Side::Source => &Side::Target,
    });
    if sh.opt.delta && op.action == Action::Update {
        if let (Some(eroot), Some(oroot)) = (exec_local, other_local) {
            let relative = relative_path(&op.path)?;
            let source_relative = relative_path(origin)?;
            if let Some(before) = &predecessor {
                sh.check_before_mutation()?;
                let mut staged = eroot.create_staged(&relative)?;
                if let Some(delta) = stage_delta_update(
                    oroot,
                    eroot,
                    &source_relative,
                    &relative,
                    &mut staged,
                    sample.as_mut(),
                    || sh.checkpoint(pp),
                )? {
                    pp.revise_total_bytes(planned_size, delta.output_size);
                    if op.size.is_some() && delta.output_size != planned_size {
                        return Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    format!(
                                        "copy source changed size after compare: expected {planned_size}, read {}",
                                        delta.output_size
                                    ),
                                ));
                    }
                    check_source(other.as_ref(), op, sample, Some(&delta.output_hash))?;
                    sh.delta_saved.fetch_add(
                        delta.output_size.saturating_sub(delta.written_bytes),
                        Ordering::Relaxed,
                    );
                    pp.add_bytes(delta.output_size, &op.path);
                    sh.checkpoint(pp)?;
                    staged.seal(sh.opt.fsync)?;
                    if sh.opt.verify {
                        let mut hasher = blake3::Hasher::new();
                        let mut file = staged.try_clone_file()?;
                        let mut buf = vec![0u8; delta.output_size.clamp(1, READ_CHUNK) as usize];
                        loop {
                            sh.checkpoint(pp)?;
                            let n = std::io::Read::read(&mut file, &mut buf)?;
                            if n == 0 {
                                break;
                            }
                            hasher.update(&buf[..n]);
                        }
                        let got = hasher.finalize().to_hex().to_string();
                        if got != delta.output_hash {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                format!(
                                    "write verify failed: staged readback {got} != copy stream {}",
                                    delta.output_hash
                                ),
                            ));
                        }
                    }
                    sh.checkpoint(pp)?;
                    let intended = op
                        .mtime_ms
                        .or_else(|| live_meta.as_ref().map(|metadata| metadata.mtime_ms));
                    let mtime_error = intended.and_then(|mtime| staged.set_mtime(mtime).err());
                    #[cfg(unix)]
                    if let Some(mode) = op.mode {
                        staged.set_mode(mode)?;
                    }
                    if sh.opt.fsync {
                        staged.sync_file()?;
                    }
                    destination::recheck_update(
                        sh,
                        exec.as_ref(),
                        op,
                        before,
                        predecessor_digest.as_deref(),
                        pp,
                    )?;
                    sh.prepare_publication(
                        op,
                        Some((delta.output_size, &delta.output_hash, intended)),
                        None,
                    )?;
                    preserve(
                        sh,
                        op,
                        exec,
                        "overwritten",
                        Some((oroot, &source_relative)),
                        None,
                        pp,
                    )?;
                    sh.check_before_mutation()?;
                    staged.commit_noreplace()?;
                    sh.record_copy(op, delta.output_size, &delta.output_hash)?;
                    if let Some(want) = intended {
                        let metadata = eroot.metadata_path(&relative)?;
                        let got =
                            crate::foundation::time::systime_ms(metadata.modified()?.into_std());
                        if got != want {
                            sh.mtime_fixes.lock().unwrap().push((
                                op.side == Side::Source,
                                op.path.clone(),
                                got,
                                want,
                            ));
                        }
                        if let Some(error) = mtime_error {
                            pp.error(
                                        &op.path,
                                        "set_mtime",
                                        op.side.as_str(),
                                        &format!(
                                            "mtime could not be set ({error}); comparison will lean on size/content for this file"
                                        ),
                                    );
                        }
                    }
                    return Ok(());
                }
                // Not delta-eligible (size caps): the staged handle drops clean, generic lane below
            }
        }
    }

    // The generic lane: stream from `other`, stage on `exec`, rename into place.
    // The expected value for post-copy verification = **the full blake3 of this
    // copy stream** — not op.hash, which may be only a sampled `~` digest.
    let intended = match op.mtime_ms {
        Some(mt) => Some(mt),
        None => live_meta.as_ref().map(|m| m.mtime_ms),
    };
    let hint = WriteHint {
        mtime_ms: intended,
        mode: op.mode,
    };
    let expected_full_hash = op
        .hash
        .as_deref()
        .and_then(crate::model::digest::verifiable_digest);
    let hasher = if resumable
        || sh.opt.verify
        || sh.undo.is_some()
        || sh.published.is_some()
        || expected_full_hash.is_some()
    {
        Some(blake3::Hasher::new())
    } else {
        None
    };
    let transfer = Inputs {
        hint: &hint,
        source: live_meta.as_ref(),
        before: predecessor.as_ref(),
        prior_digest: predecessor_digest.as_deref(),
        hasher,
        sample,
    }
    .open(sh, op, pp)?;
    let mut verified = stream::verify(
        transfer,
        sh,
        op,
        pp,
        &mut progress,
        stream::Plan {
            source: live_meta.as_ref(),
            planned_size,
            resumable,
            delta,
        },
    )?;
    progress.set_state(crate::model::event::TransferState::Publishing);
    if sh.undo.is_some() {
        let digest = verified
            .copied_hash
            .as_deref()
            .ok_or_else(|| std::io::Error::other("Missing copy proof"))?;
        sh.prepare_publication(op, Some((verified.copied, digest, intended)), None)?;
    }
    // Archive the old file at the last moment before commit, so the window is a single rename
    if let Some(before) = &predecessor {
        let recheck = || {
            destination::recheck_update(
                sh,
                exec.as_ref(),
                op,
                before,
                predecessor_digest.as_deref(),
                pp,
            )
        };
        recheck()?;
        let relative = relative_path(origin)?;
        let newer = other_local.map(|root| (root, &relative));
        preserve(
            sh,
            op,
            exec,
            "overwritten",
            newer,
            Some(&mut || verified.revalidate(sh, op, live_meta.as_ref(), pp, recheck)),
            pp,
        )?;
    }
    sh.check_before_mutation()?;
    verified.revalidate(sh, op, live_meta.as_ref(), pp, || Ok(()))?;
    let stream::Verified {
        writer,
        copied,
        copied_hash,
        savings,
    } = verified;
    let report = writer.commit_noreplace()?;

    apply_commit_report(sh, op, intended, report, pp)?;
    if let Some((offset, reused)) = savings {
        sh.delta_saved.fetch_add(reused, Ordering::Relaxed);
        sh.ctx.log(
            crate::model::event::LogLevel::Info,
            "apply",
            format!(
                "SSH delta: {copied} bytes total, {offset} from checkpoint, {reused} reused, {} payload: {}",
                copied - offset - reused,
                op.path
            ),
        );
    }
    if let Some(hash) = copied_hash {
        sh.record_copy(op, copied, &hash)?;
    }
    progress.set_state(crate::model::event::TransferState::Complete);
    Ok(())
}
