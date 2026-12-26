//! Resume only under a new Compare, explicit Apply, and both current leases.
//! The stage length is the restart offset. Rebuild the full and sampled hashes
//! in order so final verification covers the saved prefix and every new byte.

mod record;

use std::io;

use crate::fs::vfs::{ReadStream, VMeta, Vfs, VfsEntryKind, WriteHint, WriteStaged, OVERLAP};
use crate::model::digest::Blake3Digest;
use crate::model::plan::Op;
use crate::obs::progress::PhaseProgress;
use crate::pipeline::scan::digest::SampledDigestBuilder;

use super::schedule::Shared;
use record::{Checkpoint, Record, Slot};

pub(super) struct Transfer {
    pub writer: Box<dyn WriteStaged>,
    pub reader: Box<dyn ReadStream>,
    pub checkpoint: Option<Checkpoint>,
    pub offset: u64,
    pub hasher: Option<blake3::Hasher>,
    pub sample: Option<SampledDigestBuilder>,
}

enum Prefix {
    Read(Box<dyn ReadStream>),
    Proof(Blake3Digest),
}

pub(super) struct Inputs<'a> {
    pub hint: &'a WriteHint,
    pub source: Option<&'a VMeta>,
    pub before: Option<&'a VMeta>,
    pub prior_digest: Option<&'a str>,
    pub hasher: Option<blake3::Hasher>,
    pub sample: Option<SampledDigestBuilder>,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "interrupted SSH transfer no longer matches its private staging file",
    )
}

fn inspect(exec: &dyn Vfs, path: &str) -> io::Result<Option<u64>> {
    for (end, _) in path.match_indices('/') {
        match exec.stat(&path[..end])?.map(|entry| entry.kind) {
            Some(VfsEntryKind::Directory) => {}
            None => return Ok(None),
            _ => return Err(invalid()),
        }
    }
    match exec.stat(path)? {
        None => Ok(None),
        Some(meta) if meta.kind == VfsEntryKind::File => Ok(Some(meta.size)),
        _ => Err(invalid()),
    }
}

impl Inputs<'_> {
    pub fn open(
        mut self,
        sh: &Shared<'_>,
        op: &Op,
        pp: &PhaseProgress<'_>,
    ) -> io::Result<Transfer> {
        let (exec, other) = sh.exec_other(&op.side);
        let verify_full = self.hasher.is_some()
            && op
                .hash
                .as_deref()
                .is_some_and(crate::model::digest::is_blake3_hex);
        let mut reader = other.open_transfer_read(op.other_path(), verify_full)?;
        let mut slot = None;
        if let Some(meta) = self.source {
            slot = Slot::for_copy(sh, op, meta, self.before, self.prior_digest)?;
        }
        if let Some(store) = &slot {
            if let Some((record, handle)) = store.load()? {
                let local = exec.local_root().is_some();
                let restart = self.restart(sh, op, &record, reader.as_mut(), pp);
                let restarted = match restart {
                    Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                        // A mismatched partial must neither be modified nor block
                        // every later attempt. Retire only the validated receipt.
                        store.clear(&handle)?;
                        return Err(io::Error::new(error.kind(), format!(
                            "{error}. Partial file left untouched. Review a fresh Compare before applying again"
                        )));
                    }
                    other => other?,
                };
                if let Some((writer, offset)) = restarted {
                    let direction = if local { "download" } else { "upload" };
                    let message = format!(
                        "Resumed SSH {direction} from checkpoint at byte {offset}: {}",
                        op.path
                    );
                    sh.ctx
                        .log(crate::model::event::LogLevel::Info, "apply", message);
                    pp.add_bytes(offset, &op.path);
                    return Ok(Transfer {
                        reader,
                        writer,
                        offset,
                        hasher: self.hasher,
                        sample: self.sample,
                        checkpoint: Some(Checkpoint::adopt(
                            slot.expect("loaded slot"),
                            record,
                            handle,
                        )),
                    });
                }
                store.clear(&handle)?;
                crate::log_warn!(
                    "apply",
                    "SSH partial file is missing. Restarting {}",
                    op.path
                );
            }
        }
        sh.check_before_mutation()?;
        let mut writer = exec.open_write(&op.path, self.hint)?;
        writer.enable_resume();
        let checkpoint = if let Some(store) = slot {
            let receipt = Checkpoint::create(store, writer.partial_stage()?)?;
            writer.retain_partial(true);
            Some(receipt)
        } else {
            None
        };
        Ok(Transfer {
            reader,
            writer,
            offset: 0,
            hasher: self.hasher,
            sample: self.sample,
            checkpoint,
        })
    }

    fn restart(
        &mut self,
        sh: &Shared<'_>,
        op: &Op,
        record: &Record,
        reader: &mut dyn ReadStream,
        pp: &PhaseProgress<'_>,
    ) -> io::Result<Option<(Box<dyn WriteStaged>, u64)>> {
        let (exec, source) = sh.exec_other(&op.side);
        let local = exec.local_root().is_some();
        let path = record
            .stage
            .relative(&op.path, local)
            .map_err(|_| invalid())?;
        let Some(offset) = inspect(exec.as_ref(), path.as_str())? else {
            return Ok(None);
        };
        if offset > self.source.ok_or_else(invalid)?.size || record.confirmed > offset {
            return Err(invalid());
        }
        // Authenticate a large upload partial on the server. Rebuild the
        // streaming hash from local bytes and retain the normal handle check
        // on reopen, without downloading the entire checkpoint first.
        let proof =
            if record.confirmed == 0 && source.local_root().is_some() && exec.caps().block_proofs {
                exec.file_proof(path.as_str(), offset, false, &mut |_| sh.checkpoint(pp))?
            } else {
                None
            };
        let saved = match proof {
            Some(proof) => Prefix::Proof(proof.full),
            None => Prefix::Read(exec.open_read(path.as_str())?),
        };
        let overlap = self.verify_prefix(record, offset, saved, reader, || sh.checkpoint(pp))?;
        sh.check_before_mutation()?;
        let writer = exec
            .reopen_write(&op.path, self.hint, &record.stage, offset, &overlap)
            .map_err(|e| {
                if e.kind == crate::fs::vfs::error::VfsErrorKind::Protocol {
                    invalid()
                } else {
                    io::Error::from(e)
                }
            })?;
        Ok(Some((writer, offset)))
    }

    fn verify_prefix(
        &mut self,
        record: &Record,
        offset: u64,
        mut saved: Prefix,
        reader: &mut dyn ReadStream,
        check: impl Fn() -> io::Result<()>,
    ) -> io::Result<Vec<u8>> {
        let hash = self.hasher.as_mut().ok_or_else(invalid)?;
        let mut buf = vec![0; 1024 * 1024];
        let mut compared = vec![0; buf.len()];
        let mut overlap = Vec::with_capacity(OVERLAP);
        let mut pos = 0;
        // For downloads a durable prefix hash lets the remote reader skip the
        // confirmed bytes. Uploads are pipelined, so compare the server's actual
        // bytes with the local source even if the final packet was never acknowledged.
        for (verify_saved_hash, end) in [(true, record.confirmed), (false, offset)] {
            while pos < end {
                check()?;
                let n = (end - pos).min(buf.len() as u64) as usize;
                let chunk = &mut buf[..n];
                match &mut saved {
                    Prefix::Proof(_) => reader.read_exact(chunk)?,
                    Prefix::Read(stage) => {
                        stage.read_exact(chunk)?;
                        if !verify_saved_hash {
                            reader.read_exact(&mut compared[..n])?;
                            if chunk != &compared[..n] {
                                return Err(invalid());
                            }
                        }
                    }
                }
                hash.update(chunk);
                if let Some(sample) = &mut self.sample {
                    sample.update(pos, chunk);
                }
                let skip = offset.saturating_sub(OVERLAP as u64).saturating_sub(pos);
                if skip < n as u64 {
                    overlap.extend_from_slice(&chunk[skip as usize..]);
                }
                pos += n as u64;
            }
            if verify_saved_hash {
                if hash.finalize().as_bytes() != &record.digest {
                    return Err(invalid());
                }
                if end != 0 {
                    reader.resume_at(end)?;
                }
            }
        }
        let matches = match saved {
            Prefix::Read(mut stage) => stage.read(&mut buf[..1])? == 0,
            Prefix::Proof(full) => Blake3Digest::from_hash(hash.finalize()) == full,
        };
        if !matches {
            return Err(invalid());
        }
        Ok(overlap)
    }
}
