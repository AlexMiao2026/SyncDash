//! Bound outstanding reads to one caller-owned buffer on the primary SSH session.
//! russh-sftp serializes reads on each handle. The copy lane can combine handles
//! only when a complete Compare hash authenticates the resulting stream.

use std::io::SeekFrom;

use russh_sftp::client::{fs::File, SftpSession};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt, AsyncWriteExt};

use super::{check_parents, fingerprint, map_sftp_err, refused, stream_error, VfsResult};

const CHUNK: usize = 128 * 1024;
const WIDTH: usize = 8;
const BATCH: usize = WIDTH * CHUNK;

pub(super) fn eligible(size: u64, offset: u64, len: usize) -> bool {
    size >= crate::model::chunk::DELTA_MIN_SIZE
        && size.saturating_sub(offset) >= BATCH as u64
        && len >= BATCH
}

pub(super) struct Window([File; WIDTH - 1]);

impl Window {
    pub(super) async fn open(
        session: &SftpSession,
        root: &str,
        path: &str,
        original: (u64, i64),
    ) -> VfsResult<Option<Box<Self>>> {
        check_parents(session, root, path).await?;
        let meta = session
            .symlink_metadata(path)
            .await
            .map_err(|e| map_sftp_err("range stat", e))?;
        if fingerprint(&meta)? != original {
            return Err(refused("source changed before parallel reads"));
        }
        let open = || async {
            let mut file = match session.open(path).await {
                Ok(file) => file,
                Err(russh_sftp::client::error::Error::Limited(_)) => return Ok(None),
                Err(error) => return Err(map_sftp_err("range open", error)),
            };
            let observed = file
                .metadata()
                .await
                .map_err(|e| map_sftp_err("range fstat", e))
                .and_then(|meta| fingerprint(&meta));
            let error = match observed {
                Ok(current) if current == original => return Ok(Some(file)),
                Ok(_) => refused("source changed while opening parallel reads"),
                Err(error) => error,
            };
            let _ = file.shutdown().await;
            Err(error)
        };
        // Drain every open even when one fails. The remaining handles still
        // belong to the primary session if this reader falls back to one file.
        let (a, b, c, d, e, f, g) =
            tokio::join!(open(), open(), open(), open(), open(), open(), open());
        let mut opened = [a, b, c, d, e, f, g];
        let [Ok(Some(a)), Ok(Some(b)), Ok(Some(c)), Ok(Some(d)), Ok(Some(e)), Ok(Some(f)), Ok(Some(g))] =
            opened
        else {
            for file in opened
                .iter_mut()
                .filter_map(|result| result.as_mut().ok())
                .flatten()
            {
                let _ = file.shutdown().await;
            }
            for result in opened {
                result?;
            }
            crate::log_info!(
                "sftp",
                "Server handle limit reached. Continuing on the original reader"
            );
            return Ok(None);
        };
        Ok(Some(Box::new(Self([a, b, c, d, e, f, g]))))
    }

    pub(super) async fn close(&mut self) {
        let [a, b, c, d, e, f, g] = &mut self.0;
        let _ = tokio::join!(
            a.shutdown(),
            b.shutdown(),
            c.shutdown(),
            d.shutdown(),
            e.shutdown(),
            f.shutdown(),
            g.shutdown()
        );
    }

    pub(super) async fn read(
        &mut self,
        primary: &mut File,
        offset: u64,
        buf: &mut [u8],
    ) -> VfsResult<usize> {
        batch(&mut self.0, primary, offset, buf).await
    }
}

async fn batch<R: AsyncRead + AsyncSeek + Unpin>(
    others: &mut [R; WIDTH - 1],
    primary: &mut R,
    offset: u64,
    buf: &mut [u8],
) -> VfsResult<usize> {
    // Leave the primary positioned for an ordinary tail read or the EOF probe.
    // A failed batch advances no logical bytes. Reopen drops all old handles.
    let mut ranges = others
        .iter_mut()
        .chain(std::iter::once(primary))
        .zip(buf[..BATCH].as_chunks_mut::<CHUNK>().0)
        .enumerate();
    let mut read = || {
        let (i, (file, part)) = ranges.next().expect("one read per window slot");
        async move {
            file.seek(SeekFrom::Start(offset + (i * CHUNK) as u64))
                .await
                .map_err(stream_error)?;
            file.read_exact(part).await.map_err(stream_error)
        }
    };
    tokio::try_join!(
        read(),
        read(),
        read(),
        read(),
        read(),
        read(),
        read(),
        read()
    )?;
    Ok(BATCH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn short_and_out_of_bounds_windows_use_the_single_reader() {
        let size = 8 * BATCH as u64;
        assert!(!eligible(BATCH as u64, 0, BATCH));
        assert!(!eligible(size, 0, BATCH - 1));
        assert!(!eligible(size, size + 1, BATCH));
        assert!(!eligible(size, size - BATCH as u64 + 1, BATCH));
        assert!(eligible(size, size - BATCH as u64, BATCH));
    }

    #[test]
    fn offset_order_tail_and_short_range_are_checked() {
        let payload: Vec<u8> = (0..BATCH + 20).map(|i| (i % 251) as u8).collect();
        let mut readers = std::array::from_fn(|_| Cursor::new(&payload[..]));
        let mut primary = Cursor::new(&payload[..]);
        let mut buf = vec![0; BATCH + 1];
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            assert_eq!(
                batch(&mut readers, &mut primary, 19, &mut buf)
                    .await
                    .unwrap(),
                BATCH
            );
            assert_eq!(&buf[..BATCH], &payload[19..19 + BATCH]);
            assert_eq!(buf[BATCH], 0);
            assert_eq!(primary.read_u8().await.unwrap(), payload[19 + BATCH]);
            readers[3] = Cursor::new(&payload[..3 * CHUNK + 2]);
            assert!(batch(&mut readers, &mut primary, 0, &mut buf)
                .await
                .is_err());
        });
    }
}
