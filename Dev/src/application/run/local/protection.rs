//! Turn sampled or metadata-only mutation evidence into full-file checks.
//! Only entries a live plan will replace, move, delete or chmod are read here.
//! New copies retain the job's original scan tier and exclusive publication.

use std::collections::HashMap;
use std::io;

use crate::foundation::text::norm_key;
use crate::fs::vfs::Vfs;
use crate::model::digest::{is_blake3_hex, is_sampled_digest, Blake3Digest};
use crate::model::plan::{Action, Op, Plan, PriorEntry, Side};
use crate::model::table::{ObservedFile, TableArtifact};
use crate::obs::progress::PhaseProgress;
use crate::pipeline::compare::{mtime_outside_window, CompareOptions};
use crate::pipeline::scan::digest::SampledDigestBuilder;

pub(super) fn full_hash(
    vfs: &dyn Vfs,
    side: &str,
    rel: &str,
    size: u64,
    sampled: bool,
    pp: &PhaseProgress<'_>,
) -> io::Result<(Blake3Digest, Option<Blake3Digest>)> {
    pp.checkpoint()?;
    if let Some(proof) = vfs.file_proof(rel, size, false, &mut |n| {
        pp.checkpoint()?;
        pp.add_bytes(n, rel);
        Ok(())
    })? {
        return Ok((proof.full, sampled.then_some(proof.sample)));
    }
    let mut sample = sampled.then(|| SampledDigestBuilder::new(size));
    let mut stream = vfs.open_read(rel).map_err(|error| {
        let error: io::Error = error.into();
        io::Error::new(
            error.kind(),
            format!("cannot fully verify {side} '{rel}': open failed: {error}"),
        )
    })?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; stream.block_size().clamp(64 * 1024, 8 * 1024 * 1024)];
    let mut read = 0;
    loop {
        pp.checkpoint()?;
        let n = stream.read(&mut buf).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("cannot fully verify {side} '{rel}': read failed: {error}"),
            )
        })?;
        if n == 0 {
            break;
        }
        if let Some(builder) = &mut sample {
            builder.update(read, &buf[..n]);
        }
        read += n as u64;
        h.update(&buf[..n]);
        pp.add_bytes(n as u64, rel);
        if read > size {
            break;
        }
    }
    if read != size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{side} changed during Compare, run Compare again: {rel}"),
        ));
    }
    Ok((
        Blake3Digest::from_hash(h.finalize()),
        sample.map(SampledDigestBuilder::finish),
    ))
}

/// Cached whole-file hashes can be stale too. Verify the original evidence
/// while collecting the stronger proof, without a second trip for each sample.
pub(super) fn strengthen_hash(
    vfs: &dyn Vfs,
    side: &str,
    path: &str,
    size: u64,
    expected: &mut Option<String>,
    use_cache: bool,
    pp: &PhaseProgress<'_>,
) -> io::Result<bool> {
    let sampled = match expected.as_deref() {
        Some(digest) if is_blake3_hex(digest) && !use_cache => return Ok(true),
        Some(digest) if is_sampled_digest(digest) => true,
        Some(digest) if !is_blake3_hex(digest) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Compare digest",
            ));
        }
        _ => false,
    };
    pp.add_total_bytes(size);
    let (full, sample) = full_hash(vfs, side, path, size, sampled, pp)?;
    let matches = match (expected.as_deref(), sample) {
        (Some(raw), Some(digest)) => raw.strip_prefix('~') == Some(digest.as_str()),
        (Some(raw), None) => raw == full.as_str(),
        (None, _) => true,
    };
    *expected = Some(full.into_string());
    Ok(matches)
}

/// Limit the extra index to paths actually at risk. A full digest retained from
/// publication can disprove "unchanged" even when size, sample and mtime match.
fn baselines<'a>(
    ops: &[Op],
    archive: Option<&'a TableArtifact>,
    ci: bool,
) -> HashMap<String, Option<&'a ObservedFile>> {
    let Some(archive) = archive else {
        return HashMap::new();
    };
    let mut wanted: HashMap<_, _> = ops
        .iter()
        .filter(|op| {
            op.link.is_none()
                && matches!(
                    op.action,
                    Action::Update | Action::Chmod | Action::Delete | Action::Move
                )
        })
        .map(|op| {
            let path = if op.action == Action::Move {
                op.from.as_deref().unwrap_or(&op.path)
            } else {
                &op.path
            };
            (norm_key(path, ci), None)
        })
        .collect();
    if !wanted.is_empty() {
        for file in archive
            .entries
            .iter()
            .filter_map(|entry| entry.as_file())
            .filter(|file| file.transferred_digest.is_some())
        {
            if let Some(slot) = wanted.get_mut(&norm_key(file.path.as_str(), ci)) {
                *slot = Some(file);
            }
        }
    }
    wanted
}

/// Check prospective destinations too. A conflict alias can exceed a
/// server's path limit even when its original name is visible on both hosts.
pub(super) fn validate_absences(op: &Op, source: &dyn Vfs, target: &dyn Vfs) -> io::Result<()> {
    let (exec, other) = match op.side {
        Side::Source => (source, target),
        Side::Target => (target, source),
    };
    match op.action {
        Action::Delete | Action::DeleteDir => other.validate_absent_path(op.other_path())?,
        Action::Copy => exec.validate_absent_path(&op.path)?,
        Action::Move => {
            exec.validate_absent_path(&op.path)?;
            if let Some(PriorEntry::Peer {
                path,
                alternate,
                hash,
                ..
            }) = op.prior.as_deref()
            {
                if hash.is_none() {
                    other.validate_absent_path(path)?;
                }
                if let Some(alias) = alternate {
                    other.validate_absent_path(alias)?;
                }
            } else if let Some(from) = &op.from {
                other.validate_absent_path(from)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Return the first path whose digest contradicted the scan. The caller must
/// discard this entire plan, including any decisions based on a cached digest.
pub(super) fn strengthen(
    plan: &mut Plan,
    archive: Option<&TableArtifact>,
    options: &CompareOptions,
    source: &dyn Vfs,
    target: &dyn Vfs,
    use_cache: bool,
    pp: &PhaseProgress<'_>,
) -> io::Result<Option<String>> {
    let ci = options.case_insensitive;
    let old = baselines(&plan.ops, archive, ci);
    let mut conflicts = 0;
    for op in &mut plan.ops {
        let (exec, other, origin) = match op.side {
            Side::Source => (source, target, Side::Target),
            Side::Target => (target, source, Side::Source),
        };
        validate_absences(op, source, target)?;
        // In a two-way sync, deletion is valid only while the peer remains absent.
        // A file recreated after Compare must be considered on the next pass.
        if op.action == Action::Delete && plan.header.mode == "sync" {
            op.prior = Some(Box::new(PriorEntry::absent_peer(
                op.other_path().to_owned(),
            )));
        }
        let side = op.side.as_str();
        let missing = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("missing Compare evidence for {}", op.path),
            )
        };
        let (path, size, mtime, hash) = match op.action {
            Action::Update | Action::Chmod => match op.prior.as_deref_mut().ok_or_else(missing)? {
                PriorEntry::Symlink { .. } if op.link.is_some() => continue,
                PriorEntry::File {
                    size,
                    mtime_ms,
                    hash,
                    ..
                } if op.link.is_none() => (op.path.as_str(), *size, Some(*mtime_ms), hash),
                _ => return Err(missing()),
            },
            Action::Delete | Action::Move if op.link.is_none() => (
                if op.action == Action::Move {
                    op.from.as_deref().unwrap_or(&op.path)
                } else {
                    &op.path
                },
                op.size.ok_or_else(missing)?,
                op.mtime_ms,
                &mut op.hash,
            ),
            _ => continue,
        };
        let baseline = (!old.is_empty())
            .then(|| old.get(&norm_key(path, ci)))
            .flatten()
            .copied()
            .flatten()
            .filter(|file| {
                file.size == size
                    && file.identity.plan_hash() == *hash
                    && mtime.is_none_or(|t| {
                        !mtime_outside_window(t, file.mtime_ms, options.mtime_window_ms)
                    })
            })
            .and_then(|file| file.transferred_digest.as_ref());
        if !strengthen_hash(exec, side, path, size, hash, use_cache, pp)? {
            return Ok(Some(path.to_owned()));
        }
        if baseline.is_some_and(|proof| hash.as_deref() != Some(proof.as_str())) {
            if let Some(from) = op.from.take() {
                if op.action == Action::Move {
                    op.path = from;
                }
            }
            op.action = Action::Conflict;
            op.reason = "content-changed-outside-sample".into();
            conflicts += 1;
        } else if op.action == Action::Update
            && !strengthen_hash(
                other,
                origin.as_str(),
                op.from.as_deref().unwrap_or(&op.path),
                op.size.ok_or_else(missing)?,
                &mut op.hash,
                use_cache,
                pp,
            )?
        {
            return Ok(Some(op.path.clone()));
        }
    }
    if conflicts != 0 {
        plan.header.conflict_count += conflicts;
        crate::pipeline::compare::order_operations(&mut plan.ops);
    }
    Ok(None)
}

/// Stored results without prior bytes can still be viewed. They cannot authorize
/// a live replacement, even through a subset or a reversed desktop decision.
pub(super) fn guarded(op: &Op) -> bool {
    if !matches!(op.action, Action::Update | Action::Chmod) {
        return true;
    }
    match op.prior.as_deref() {
        Some(PriorEntry::Symlink { .. }) => op.action == Action::Update && op.link.is_some(),
        Some(PriorEntry::File { hash, .. }) => {
            op.link.is_none()
                && hash.as_deref().is_some_and(is_blake3_hex)
                && (op.action == Action::Chmod
                    || (op.size.is_some() && op.hash.as_deref().is_some_and(is_blake3_hex)))
        }
        Some(PriorEntry::Peer { .. }) | None => false,
    }
}
