//! Transfer integrity is decided before any destination is moved. An interrupted
//! stream can be resumed. A completed stream with invalid content cannot be reused.

use std::io;

use crate::fs::vfs::{VMeta, VfsEntryKind, WriteStaged};
use crate::model::plan::Op;
use crate::obs::progress::PhaseProgress;

use super::super::super::checkpoint::Transfer;
use super::super::super::file_transaction::evidence_hash;
use super::{check_source, destination, Shared};

pub(super) struct Verified {
    pub writer: Box<dyn WriteStaged>,
    pub copied: u64,
    pub copied_hash: Option<String>,
    pub savings: Option<(u64, u64)>,
}

impl Verified {
    pub(super) fn revalidate(
        &mut self,
        sh: &Shared<'_>,
        op: &Op,
        source: Option<&VMeta>,
        pp: &PhaseProgress<'_>,
        mut recheck_prior: impl FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        self.writer.revalidate_publish_session(&mut |stage| {
            sh.checkpoint(pp)?;
            let expected = stream_hash(self.copied_hash.as_deref())?;
            check_length(stage, self.copied)?;
            let mut buf = vec![0; stage.block_size().clamp(64 * 1024, 8 * 1024 * 1024)];
            readback(stage, self.copied, expected, &mut buf, &mut || {
                sh.checkpoint(pp)
            })?;
            recheck_source(sh, op, source, expected, true, pp)?;
            recheck_prior()?;
            sh.check_before_mutation()
        })
    }
}

fn stream_hash(hash: Option<&str>) -> io::Result<&str> {
    hash.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "missing copy stream hash for verification",
        )
    })
}

fn check_length(w: &dyn WriteStaged, copied: u64) -> io::Result<()> {
    let staged_len = w.staged_len()?;
    if staged_len != copied {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("staged file holds {staged_len} bytes but the copy stream carried {copied}"),
        ));
    }
    Ok(())
}

fn readback(
    w: &dyn WriteStaged,
    copied: u64,
    expected: &str,
    buf: &mut [u8],
    checkpoint: &mut dyn FnMut() -> io::Result<()>,
) -> io::Result<bool> {
    let mut resumed = false;
    let got = if let Some(hash) = w.staged_digest(copied, checkpoint)? {
        hash.into_string()
    } else {
        let mut rs = w.open_staged_read()?;
        let mut hh = blake3::Hasher::new();
        loop {
            checkpoint()?;
            let n = std::io::Read::read(&mut rs, buf)?;
            if n == 0 {
                break;
            }
            hh.update(&buf[..n]);
        }
        resumed = rs.resumed();
        hh.finalize().to_hex().to_string()
    };
    if got != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("write verify failed: staged readback {got} != copy stream {expected}"),
        ));
    }
    // A first reconnect may have occurred while opening or reading the stage.
    Ok(resumed || w.resumed())
}

pub(super) struct Plan<'a> {
    pub source: Option<&'a VMeta>,
    pub planned_size: u64,
    pub resumable: bool,
    pub delta: Option<super::ssh_delta::Delta>,
}

fn recheck_source(
    sh: &Shared<'_>,
    op: &Op,
    before: Option<&VMeta>,
    stream_hash: &str,
    block_evidence: bool,
    pp: &PhaseProgress<'_>,
) -> io::Result<()> {
    let (_, source) = sh.exec_other(&op.side);
    let origin = op.other_path();
    let changed = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("copy source changed during transfer, run Compare again: {origin}"),
        )
    };
    let before = before.ok_or_else(changed)?;
    let stable = || -> io::Result<bool> {
        Ok(source
            .stat(origin)?
            .is_some_and(|now| destination::same_entry(before, &now)))
    };
    if before.kind != VfsEntryKind::File
        || op.size.is_some_and(|size| size != before.size)
        || !destination::planned_source_mtime_matches(sh, op, before.mtime_ms)
        || !stable()?
    {
        return Err(changed());
    }
    // Compare authenticates the assembled stream. An edit to an already-sent
    // or reused block can leave that stream, size and mtime unchanged. Hash
    // the current source on its own host before preserving the old file.
    let need_digest = block_evidence
        || op
            .hash
            .as_deref()
            .and_then(crate::model::digest::verifiable_digest)
            .is_none();
    if need_digest
        && (evidence_hash(sh, source.as_ref(), origin, before.size, false, pp)? != stream_hash
            || !stable()?)
    {
        return Err(changed());
    }
    Ok(())
}

pub(super) fn verify(
    transfer: Transfer,
    sh: &Shared<'_>,
    op: &Op,
    pp: &PhaseProgress<'_>,
    progress: &mut super::progress::TransferProgress<'_>,
    plan: Plan<'_>,
) -> io::Result<Verified> {
    let Plan {
        source,
        planned_size,
        resumable,
        mut delta,
    } = plan;
    let mut reused = 0;
    let Transfer {
        writer: mut w,
        reader: mut src_stream,
        mut checkpoint,
        offset,
        mut hasher,
        mut sample,
    } = transfer;
    progress.start(offset);
    let local_stage = sh.local_root_of(&op.side).is_some();
    let result = (|| {
        let block = src_stream
            .block_size()
            .max(w.block_size())
            .clamp(64 * 1024, 8 * 1024 * 1024);
        let mut buf = vec![
            0u8;
            if delta.is_some() {
                crate::model::chunk::SSH_BLOCK_SIZE as usize
            } else {
                sh.budget
                    .block_size(block.min(planned_size.clamp(4096, block as u64) as usize))
            }
        ];
        let mut copied = offset;
        loop {
            sh.checkpoint(pp)?;
            let n = if let Some(blocks) = &mut delta {
                let n = super::ssh_delta::block_len(copied, planned_size);
                if n == 0 {
                    if std::io::Read::read(&mut src_stream, &mut buf[..1])? != 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "SSH source grew during transfer",
                        ));
                    }
                    break;
                }
                let saved = blocks.step(
                    copied,
                    &mut buf[..n],
                    src_stream.as_mut(),
                    w.as_mut(),
                    sh.budget.block_size(n),
                    |bytes| sh.budget.charge(bytes, || sh.checkpoint(pp)),
                )?;
                reused += saved;
                n
            } else {
                let n = std::io::Read::read(&mut src_stream, &mut buf)?;
                if n == 0 {
                    break;
                }
                sh.budget.charge(n as u64, || sh.checkpoint(pp))?;
                w.write(&buf[..n])?;
                n
            };
            if let Some(h) = hasher.as_mut() {
                h.update(&buf[..n]);
            }
            if let Some(sample) = sample.as_mut() {
                sample.update(copied, &buf[..n]);
            }
            copied += n as u64;
            if local_stage {
                if let Some(hash) = &hasher {
                    checkpoint = checkpoint
                        .take()
                        .map(|receipt| receipt.progress(copied, hash))
                        .transpose()?;
                }
            }
            progress.advance(
                copied,
                reused,
                w.resume_offset().or_else(|| src_stream.resume_offset()),
            );
            pp.add_bytes(n as u64, &op.path);
        }
        if (resumable || op.size.is_some()) && copied != planned_size {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("copy source changed size after compare: expected {planned_size}, read {copied}"),
            ));
        }
        pp.revise_total_bytes(planned_size, copied);
        let copied_hash = hasher.map(|hasher| hasher.finalize().to_hex().to_string());
        let (destination, origin) = sh.exec_other(&op.side);
        check_source(origin.as_ref(), op, sample, copied_hash.as_deref())?;
        sh.checkpoint(pp)?;
        w.seal(sh.opt.fsync)?;
        progress.advance(
            copied,
            reused,
            w.resume_offset().or_else(|| src_stream.resume_offset()),
        );

        check_length(w.as_ref(), copied)?;

        // Verification runs on the staged file: readback vs the copy stream — a failure never becomes the final file
        let mut resumed = offset > 0 || src_stream.resumed() || w.resumed();
        drop(src_stream);
        let block_evidence = delta.is_some()
            || (resumable
                && copied >= crate::model::chunk::DELTA_MIN_SIZE
                && crate::pipeline::scan::ssh_blocks::uses_full_evidence(
                    sh.opt.delta,
                    origin.as_ref(),
                    destination.as_ref(),
                ));
        if sh.opt.verify || resumed || block_evidence {
            progress.set_state(crate::model::event::TransferState::Verifying);
            let expect = stream_hash(copied_hash.as_deref())?;
            resumed |= readback(w.as_ref(), copied, expect, &mut buf, &mut || {
                sh.checkpoint(pp)
            })?;
            if resumed || block_evidence {
                recheck_source(sh, op, source, expect, block_evidence, pp)?;
            }
        }

        Ok((copied, copied_hash))
    })();
    let (copied, copied_hash) = match result {
        Ok(values) => values,
        Err(error) => {
            // A same-size, same-time edit can invalidate the already confirmed
            // prefix without changing the next Compare's sampled identity. If
            // revalidation rejects it, keeping the receipt would loop forever.
            if error.kind() == io::ErrorKind::InvalidData {
                if let Some(receipt) = checkpoint {
                    receipt.reject()?;
                    return Err(io::Error::new(error.kind(), format!(
                        "{error}. Rejected partial left untouched. Run Compare again before a fresh transfer"
                    )));
                }
            }
            return Err(error);
        }
    };
    // No checkpoint may outlive the first namespace mutation. A published SFTP
    // hard link can still share its inode with the private name after a crash.
    if let Some(receipt) = checkpoint {
        sh.checkpoint(pp)?;
        receipt.retire()?;
        w.retain_partial(false);
    }
    Ok(Verified {
        writer: w,
        copied,
        copied_hash,
        savings: delta.map(|_| (offset, reused)),
    })
}
