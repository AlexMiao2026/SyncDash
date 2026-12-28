//! Incremental updates reconstruct the ordinary private stage in order. The
//! index is a hint, never authority to publish. Authenticate both the logical
//! stream and the actual stage even when optional write verification is off.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};

use super::{relative_path, Action, Op, PhaseProgress, Shared};
use crate::fs::vfs::{ReadStream, VMeta, WriteStaged};
use crate::model::chunk::{DELTA_MIN_SIZE, SSH_BLOCK_SIZE, SSH_INDEX_LIMIT};
use crate::model::digest::{is_blake3_hex, Blake3Digest};
use crate::model::plan::PriorEntry;

pub(super) struct Delta {
    prior: Blake3Digest,
    offsets: HashMap<blake3::Hash, u64>,
    direction: Direction,
}

enum Direction {
    Upload,
    Download {
        basis: std::fs::File,
        blocks: Vec<blake3::Hash>,
    },
}

fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "SSH block evidence changed. Run Compare again",
    )
}

impl Delta {
    pub fn prepare(
        sh: &Shared<'_>,
        op: &Op,
        prior: Option<&VMeta>,
        pp: &PhaseProgress<'_>,
        progress: &mut super::progress::TransferProgress<'_>,
    ) -> io::Result<Option<Self>> {
        if !sh.opt.delta || op.action != Action::Update || op.link.is_some() {
            return Ok(None);
        }
        let (
            Some(before),
            Some(size),
            Some(full),
            Some(PriorEntry::File {
                hash: Some(old), ..
            }),
        ) = (prior, op.size, op.hash.as_deref(), op.prior.as_deref())
        else {
            return Ok(None);
        };
        let eligible = DELTA_MIN_SIZE..=SSH_INDEX_LIMIT;
        if !eligible.contains(&size)
            || !eligible.contains(&before.size)
            || !is_blake3_hex(full)
            || !is_blake3_hex(old)
        {
            return Ok(None);
        }
        let (dest, src) = sh.exec_other(&op.side);
        let upload = src.local_root().is_some() && dest.caps().copy_blocks;
        let (remote, len, digest) = if upload {
            (dest, before.size, old.as_str())
        } else if dest.local_root().is_some() && src.caps().block_proofs {
            (src, size, full)
        } else {
            return Ok(None);
        };
        progress.set_state(crate::model::event::TransferState::Matching);
        let remote_path = if upload { &op.path } else { op.other_path() };
        let proof = remote
            .file_proof(remote_path, len, true, &mut |_| sh.checkpoint(pp))?
            .ok_or_else(changed)?;
        if proof.full.as_str() != digest
            || proof.blocks.len() as u64 != len.div_ceil(SSH_BLOCK_SIZE)
        {
            return Err(changed());
        }
        let delta = if upload {
            Self {
                prior: proof.full,
                offsets: proof
                    .blocks
                    .into_iter()
                    .enumerate()
                    .map(|(i, hash)| (hash, i as u64 * SSH_BLOCK_SIZE))
                    .collect(),
                direction: Direction::Upload,
            }
        } else {
            let basis = dest
                .local_root()
                .ok_or_else(changed)?
                .open_read(&relative_path(&op.path)?)?;
            Self::download(basis, before.size, proof.blocks, || sh.checkpoint(pp))?
        };
        Ok(Some(delta))
    }

    fn download(
        mut basis: std::fs::File,
        size: u64,
        blocks: Vec<blake3::Hash>,
        mut checkpoint: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        // Build the lookup during the mandatory predecessor integrity pass.
        // A whole-block insertion or reordering then costs no extra download.
        let mut offsets = HashMap::with_capacity(size.div_ceil(SSH_BLOCK_SIZE) as usize);
        let (full, _) =
            crate::pipeline::scan::ssh_blocks::hash_blocks(&mut basis, size, |pos, part| {
                checkpoint()?;
                offsets.insert(blake3::hash(part), pos);
                Ok(())
            })?;
        Ok(Self {
            prior: Blake3Digest::from_hash(full),
            offsets,
            direction: Direction::Download { basis, blocks },
        })
    }

    pub fn prior_hash(&self) -> &Blake3Digest {
        &self.prior
    }

    pub fn step(
        &mut self,
        pos: u64,
        buf: &mut [u8],
        reader: &mut dyn ReadStream,
        writer: &mut dyn WriteStaged,
        chunk_size: usize,
        mut charge: impl FnMut(u64) -> io::Result<()>,
    ) -> io::Result<u64> {
        // A restart can land inside a block. Finish only its unconfirmed tail
        // over the link, then return to the common boundaries.
        let aligned = pos.is_multiple_of(SSH_BLOCK_SIZE);
        match &mut self.direction {
            Direction::Upload => {
                reader.read_exact(buf)?;
                if aligned {
                    if let Some(&from) = self.offsets.get(&blake3::hash(buf)) {
                        let saved = writer.copy_from_prior(from, buf)?;
                        // A reconnect can resend an unconfirmed copy-data tail.
                        charge((buf.len() as u64).saturating_sub(saved))?;
                        return Ok(saved);
                    }
                }
                for chunk in buf.chunks(chunk_size) {
                    charge(chunk.len() as u64)?;
                    writer.write(chunk)?;
                }
                Ok(0)
            }
            Direction::Download { basis, blocks } => {
                let expected = blocks
                    .get((pos / SSH_BLOCK_SIZE) as usize)
                    .ok_or_else(changed)?;
                let n = buf.len() as u64;
                let from = self.offsets.get(expected).filter(|_| aligned);
                if let Some(&offset) = from {
                    basis.seek(SeekFrom::Start(offset))?;
                    basis.read_exact(buf)?;
                } else {
                    for chunk in buf.chunks_mut(chunk_size) {
                        charge(chunk.len() as u64)?;
                        reader.read_exact(chunk)?;
                    }
                }
                if aligned && blake3::hash(buf) != *expected {
                    return Err(changed());
                }
                if from.is_some() {
                    reader.skip_verified(pos, n)?;
                }
                writer.write(buf)?;
                Ok(if from.is_some() { n } else { 0 })
            }
        }
    }
}

pub(super) fn block_len(pos: u64, size: u64) -> usize {
    (SSH_BLOCK_SIZE - pos % SSH_BLOCK_SIZE).min(size.saturating_sub(pos)) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::vfs::{error::VfsResult, memory::MemVfs, Vfs, WriteHint};
    use std::io::Cursor;

    struct Remote {
        stream: Cursor<Vec<u8>>,
        payload: usize,
    }

    impl Read for Remote {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.stream.read(buf)?;
            self.payload += n;
            Ok(n)
        }
    }

    impl ReadStream for Remote {
        fn block_size(&self) -> usize {
            256 * 1024
        }

        fn skip_verified(&mut self, from: u64, len: u64) -> VfsResult<()> {
            assert_eq!(self.stream.position(), from);
            self.stream.set_position(from + len);
            Ok(())
        }
    }

    fn download(basis: &[u8], source: &[u8]) -> (Delta, Remote, Box<dyn WriteStaged>) {
        let path = std::env::temp_dir().join(crate::foundation::token::random_token_128().unwrap());
        std::fs::write(&path, basis).unwrap();
        let blocks = source
            .chunks(SSH_BLOCK_SIZE as usize)
            .map(blake3::hash)
            .collect();
        let delta = Delta::download(
            std::fs::File::open(&path).unwrap(),
            basis.len() as u64,
            blocks,
            || Ok(()),
        )
        .unwrap();
        assert_eq!(delta.prior_hash(), &Blake3Digest::hash_bytes(basis));
        std::fs::remove_file(path).unwrap();
        let reader = Remote {
            stream: Cursor::new(source.to_vec()),
            payload: 0,
        };
        let writer = MemVfs::new("receiver")
            .open_write("file", &WriteHint::default())
            .unwrap();
        (delta, reader, writer)
    }

    #[test]
    fn reordered_blocks_and_short_tail_do_not_need_remote_payload() {
        let block = SSH_BLOCK_SIZE as usize;
        let a = vec![3; block];
        let b = vec![4; block];
        let c = vec![5; block];
        let tail = b"tail".to_vec();
        let before = [a.as_slice(), &b, &tail].concat();
        let after = [b.as_slice(), &c, &a, &tail].concat();
        let (mut delta, mut reader, mut writer) = download(&before, &after);
        let mut copied = 0;
        let mut reused = 0;
        let mut buf = vec![0; block];
        while copied < after.len() as u64 {
            let n = block_len(copied, after.len() as u64);
            reused += delta
                .step(
                    copied,
                    &mut buf[..n],
                    &mut reader,
                    writer.as_mut(),
                    block,
                    |_| Ok(()),
                )
                .unwrap();
            copied += n as u64;
        }
        assert_eq!(reader.payload, block);
        assert_eq!(reused, before.len() as u64);
        writer.seal(false).unwrap();
        let mut result = Vec::new();
        writer
            .open_staged_read()
            .unwrap()
            .read_to_end(&mut result)
            .unwrap();
        assert_eq!(blake3::hash(&result), blake3::hash(&after));
    }

    #[test]
    fn partial_start_finishes_only_the_unaligned_tail_and_bad_remote_data_stops_early() {
        let block = SSH_BLOCK_SIZE as usize;
        let data = vec![6; block + 17];
        let (mut delta, mut reader, mut writer) = download(&data, &data);
        let pos = SSH_BLOCK_SIZE - 9;
        reader.stream.set_position(pos);
        let mut tail = [0; 9];
        assert_eq!(block_len(pos, data.len() as u64), tail.len());
        assert_eq!(
            delta
                .step(pos, &mut tail, &mut reader, writer.as_mut(), 4, |_| Ok(()))
                .unwrap(),
            0
        );
        assert_eq!(
            delta
                .step(
                    SSH_BLOCK_SIZE,
                    &mut [0; 17],
                    &mut reader,
                    writer.as_mut(),
                    4,
                    |_| Ok(())
                )
                .unwrap(),
            17
        );
        assert_eq!(reader.payload, tail.len());
        let (mut delta, mut reader, mut writer) = download(b"before", b"after");
        reader.stream.get_mut()[2] ^= 1;
        assert_eq!(
            delta
                .step(0, &mut [0; 5], &mut reader, writer.as_mut(), 4, |_| Ok(()))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(writer.staged_len().unwrap(), 0);
    }
}
