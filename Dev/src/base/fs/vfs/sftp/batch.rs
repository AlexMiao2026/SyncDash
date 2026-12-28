//! Multiplex short, independent SFTP operations on one pinned session. A batch
//! closes before any request is issued. Late arrivals can never reuse the
//! result of an earlier lease check, even while its replies are in flight.

use std::future::{poll_fn, Future};
use std::io::{self, Cursor, Read};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::task::Poll;
use std::time::Duration;

use russh_sftp::client::fs::File;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::super::{ReadStream, ReconnectGuard};
use super::{
    map_sftp_err, meta_of, resume, Connection, Session, VMeta, VfsEntryKind, VfsError,
    VfsErrorKind, VfsResult,
};

const MAX_GROUP: usize = 16;
const GATHER: Duration = Duration::from_micros(300);

type Request<I, O> = (I, mpsc::Sender<VfsResult<O>>);

struct Queue<I, O> {
    pending: Mutex<Vec<Request<I, O>>>,
    ready: Condvar,
}

impl<I, O> Default for Queue<I, O> {
    fn default() -> Self {
        Self {
            pending: Mutex::default(),
            ready: Condvar::new(),
        }
    }
}

fn interrupted() -> VfsError {
    VfsError::new(VfsErrorKind::Transient, "SSH batch interrupted")
}

fn repeat(error: &VfsError) -> VfsError {
    let mut copy = VfsError::new(error.kind, &error.detail);
    copy.ssh_issue = error.ssh_issue;
    copy
}

impl<I, O> Queue<I, O> {
    fn submit(&self, item: I, execute: impl FnOnce(Vec<Request<I, O>>)) -> VfsResult<O> {
        let (tx, rx) = mpsc::channel();
        let mut pending = self.pending.lock().unwrap();
        while pending.len() >= MAX_GROUP {
            pending = self.ready.wait(pending).unwrap();
        }
        pending.push((item, tx));
        if pending.len() == 1 {
            let (mut group, _) = self
                .ready
                .wait_timeout_while(pending, GATHER, |p| p.len() < MAX_GROUP)
                .unwrap();
            let group_items = std::mem::take(&mut *group);
            drop(group);
            self.ready.notify_all();
            execute(group_items);
        } else {
            if pending.len() == MAX_GROUP {
                self.ready.notify_all();
            }
            drop(pending);
        }
        rx.recv().unwrap_or_else(|_| Err(interrupted()))
    }

    fn parallel<F: Future<Output = VfsResult<O>>>(
        &self,
        session: &Session,
        label: &str,
        item: I,
        start: impl Fn(I) -> F,
    ) -> VfsResult<O> {
        self.submit(item, |requests| {
            let mut tasks: Vec<_> = requests
                .into_iter()
                .map(|(req, tx)| (Box::pin(start(req)), tx))
                .collect();
            // Keep per-file acknowledgements independent. A channel failure
            // applies only to requests still waiting at that instant.
            let result = session.block(
                label,
                poll_fn(|cx| {
                    let mut index = 0;
                    while index < tasks.len() {
                        if let Poll::Ready(reply) = tasks[index].0.as_mut().poll(cx) {
                            let (_, tx) = tasks.swap_remove(index);
                            let _ = tx.send(reply);
                        } else {
                            index += 1;
                        }
                    }
                    if tasks.is_empty() {
                        Poll::Ready(Ok(()))
                    } else {
                        Poll::Pending
                    }
                }),
            );
            if let Err(error) = result {
                for (_, tx) in tasks {
                    let _ = tx.send(Err(repeat(&error)));
                }
            }
        })
    }
}

#[derive(Default)]
pub(super) struct Batches {
    metadata: Queue<String, VMeta>,
    reads: Queue<(String, u64), Vec<u8>>,
    writes: Queue<(File, Vec<u8>), File>,
    leases: Queue<ReconnectGuard, ()>,
}

impl Session {
    pub(super) fn batch_stat(&self, path: String) -> VfsResult<VMeta> {
        self.batches
            .metadata
            .parallel(self, "SSH metadata batch", path, |path| async move {
                let attrs = self
                    .api
                    .symlink_metadata(path)
                    .await
                    .map_err(|e| map_sftp_err("stat", e))?;
                meta_of(&attrs)
            })
    }

    pub(super) fn batch_lease(&self, root: &str, guard: &ReconnectGuard) -> VfsResult<()> {
        self.batches.leases.submit(guard.clone(), |requests| {
            let valid = requests.iter().all(|(g, _)| {
                g.records == guard.records
                    && g.release == guard.release
                    && Arc::ptr_eq(&g.stop, &guard.stop)
            });
            let result = if valid {
                self.block(
                    "SSH lease verification",
                    super::connection::verify_lease(&self.api, root, guard),
                )
            } else {
                Err(VfsError::new(
                    VfsErrorKind::Protocol,
                    "Mixed SSH lease identities",
                ))
            };
            for (_, tx) in requests {
                let _ = tx.send(result.as_ref().map(|_| ()).map_err(repeat));
            }
        })
    }

    pub(super) fn batch_write(&self, file: File, bytes: &[u8]) -> VfsResult<File> {
        self.batches.writes.parallel(
            self,
            "SSH payload batch",
            (file, bytes.to_owned()),
            |(mut file, data)| async move {
                file.write_all(&data).await.map_err(resume::stream_error)?;
                Ok(file)
            },
        )
    }

    fn batch_read(&self, root: &str, path: &str, size: u64) -> VfsResult<Vec<u8>> {
        self.batches.reads.parallel(
            self,
            "SSH read batch",
            (path.to_owned(), size),
            |(path, size)| async move {
                resume::check_parents(&self.api, root, &path).await?;
                let changed = || {
                    VfsError::new(
                        VfsErrorKind::Protocol,
                        "SSH small file changed during transfer",
                    )
                };
                let metadata = self
                    .api
                    .symlink_metadata(&path)
                    .await
                    .map_err(|e| map_sftp_err("small file", e))?;
                let before = meta_of(&metadata)?;
                if before.kind != VfsEntryKind::File || before.size != size {
                    return Err(changed());
                }
                let mut file = self
                    .api
                    .open(&path)
                    .await
                    .map_err(|e| map_sftp_err("open small file", e))?;
                let mut bytes = Vec::with_capacity(size as usize + 1);
                let result = async {
                    (&mut file)
                        .take(size + 1)
                        .read_to_end(&mut bytes)
                        .await
                        .map_err(resume::stream_error)?;
                    let after = meta_of(
                        &file
                            .metadata()
                            .await
                            .map_err(|e| map_sftp_err("small file metadata", e))?,
                    )?;
                    if bytes.len() as u64 != size
                        || after.kind != VfsEntryKind::File
                        || after.size != size
                        || before.mtime_ms != after.mtime_ms
                    {
                        return Err(changed());
                    }
                    Ok(bytes)
                }
                .await;
                let closed = file.shutdown().await.map_err(resume::stream_error);
                let bytes = result?;
                closed?;
                Ok(bytes)
            },
        )
    }
}

struct SmallRead {
    bytes: Cursor<Vec<u8>>,
    connection: Arc<Connection>,
    session: Arc<Session>,
}

impl Read for SmallRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Read::read(&mut self.bytes, buf)
    }
}

impl ReadStream for SmallRead {
    fn block_size(&self) -> usize {
        super::super::SMALL_TRANSFER as usize
    }
    fn resumed(&self) -> bool {
        !self
            .connection
            .session()
            .is_ok_and(|current| Arc::ptr_eq(&current, &self.session))
    }
}

pub(super) fn download(
    conn: &Arc<Connection>,
    path: &str,
    size: u64,
) -> VfsResult<Box<dyn ReadStream>> {
    let original = conn.session()?;
    let bytes = conn.read(|s| s.batch_read(&conn.root_abs, path, size))?;
    Ok(Box::new(SmallRead {
        bytes: Cursor::new(bytes),
        connection: conn.clone(),
        session: original,
    }))
}

pub(super) fn digest(
    conn: &Connection,
    path: &str,
    size: u64,
    pin: &resume::SessionPin,
) -> VfsResult<crate::model::digest::Blake3Digest> {
    conn.read(|session| {
        let bytes = session.batch_read(&conn.root_abs, path, size)?;
        if !Arc::ptr_eq(session, &conn.session()?) {
            return Err(interrupted());
        }
        pin.set(session.clone())
            .map_err(|_| VfsError::new(VfsErrorKind::Protocol, "Duplicate SSH verification"))?;
        Ok(crate::model::digest::Blake3Digest::hash_bytes(&bytes))
    })
}
