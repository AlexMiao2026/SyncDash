//! The private SFTP stage can outlive the channel that first opened it.
//! Publication and preservation are never replayed on an ambiguous reply.

use std::sync::Arc;

use crate::fs::vfs::error::{VfsError, VfsErrorKind, VfsResult};
use crate::fs::vfs::{block_with_timeout, CommitReport, ReadStream, WriteHint, WriteStaged};

use super::Session;
use russh_sftp::protocol::FileAttributes;

use super::connection::Connection;
use super::resume::{stream_error, ReadPurpose, SessionPin, SftpRead, Upload};
use super::{attrs_none, map_sftp_err};

/// The staged write on an sftp root: temp name in the destination's own directory
/// (server-side rename stays same-volume), opened CREATE|EXCL so the server's own
/// O_EXCL refuses collisions. Ordinary commit uses the server’s no-clobber rename.
/// Exclusive publication requires OpenSSH's hard-link extension, whose link creation is the
/// cross-session atomic publish primitive. A server without it is rejected during preflight and
/// fails closed here as a second line of defense. Set requested permissions on the open
/// staging handle before fsync. An mtime correction can still be reported after publication.
pub(super) struct SftpStaged {
    pub(super) connection: Arc<Connection>,
    pub(super) upload: Upload,
    pub(super) copier: Option<super::copy_data::Copier>,
    pub(super) reused: bool,
    pub(super) verified_session: SessionPin,
    pub(super) sftp: Arc<Session>,
    pub(super) tmp_abs: String,
    pub(super) tmp_rel: String,
    pub(super) abandoned: Arc<std::sync::Mutex<Vec<String>>>,
    pub(super) dst_abs: String,
    pub(super) file: Option<russh_sftp::client::fs::File>,
    pub(super) fsync_supported: bool,
    pub(super) hint: WriteHint,
    pub(super) committed: bool,
    pub(super) retain_partial: bool,
}

impl SftpStaged {
    fn remember_abandoned_stage(&self) {
        // A server may allow publication but deny every unlink. Bound cleanup
        // bookkeeping even if the user is transferring millions of files.
        const MAX_STAGES: usize = 128;
        let mut stages = self.abandoned.lock().unwrap();
        if stages.len() < MAX_STAGES {
            stages.push(self.tmp_rel.clone());
        } else {
            crate::log_warn!(
                "sftp",
                "too many abandoned SFTP stages to track for automatic cleanup"
            );
        }
    }

    fn publish_session(&self) -> VfsResult<Arc<Session>> {
        let session = self.connection.session()?;
        let readback = self.verified_session.get();
        if (self.upload.resumed_at.is_some() || self.reused) && readback.is_none() {
            return Err(VfsError::new(
                VfsErrorKind::Protocol,
                "resumed or incremental SSH upload requires complete staged readback",
            ));
        }
        if !Arc::ptr_eq(readback.unwrap_or(&self.sftp), &session) {
            return Err(VfsError::new(
                VfsErrorKind::Protocol,
                "SSH reconnected after the stage was checked. Run Compare again",
            ));
        }
        Ok(session)
    }

    fn commit_inner(&mut self, replace: bool) -> VfsResult<CommitReport> {
        if self.file.is_some() {
            self.seal(false)?;
        }
        // A lost reply to hardlink or rename is ambiguous. Keep this entire
        // publication on the checked session, including best-effort cleanup.
        let session = self.publish_session()?;
        if replace {
            // Preservation belongs to Apply. Never unlink a file that arrived after Compare.
            let (temp, destination) = (self.tmp_abs.clone(), self.dst_abs.clone());
            session.command(
                "rename into place",
                None,
                session.api.rename(temp, destination),
            )?;
            self.committed = true;
        } else {
            let (temp, destination) = (self.tmp_abs.clone(), self.dst_abs.clone());
            let hardlinked = match session.command(
                "publish without replacement",
                None,
                session.api.hardlink(temp, destination),
            ) {
                Ok(linked) => linked,
                Err(e) if e.kind == VfsErrorKind::Protocol => {
                    let dst = self.dst_abs.clone();
                    if session
                        .command(
                            "check occupied name",
                            None,
                            session.api.symlink_metadata(dst),
                        )
                        .is_ok()
                    {
                        return Err(VfsError::new(
                            VfsErrorKind::AlreadyExists,
                            "SFTP publication target already exists",
                        ));
                    }
                    let mut error = e;
                    error.detail.push_str(". Verify that this specific volume supports hard links and allows publication. On Windows use NTFS instead of exFAT.");
                    return Err(error);
                }
                Err(e) => return Err(e),
            };
            if hardlinked {
                // The destination is visible as soon as the link succeeds. Mark the commit before
                // best-effort temp cleanup so a cleanup failure cannot make Drop remove published
                // data or make a lock caller report a successful exclusive acquisition as failed.
                self.committed = true;
                let temp = self.tmp_abs.clone();
                if let Err(error) = session.command(
                    "remove linked staged file",
                    None,
                    session.api.remove_file(temp),
                ) {
                    self.remember_abandoned_stage();
                    crate::log_warn!(
                        "sftp",
                        "sftp no-replace publication left a filtered temp file for later cleanup: {}",
                        error
                    );
                }
            } else {
                return Err(VfsError::unsupported(
                    "atomic no-replace publication requires hardlink@openssh.com",
                ));
            }
        }

        let mut report = CommitReport::default();
        if self.hint.mtime_ms.is_some() {
            let secs = self.hint.mtime_ms.map(super::seconds).transpose()?;
            let attrs = FileAttributes {
                mtime: secs,
                atime: secs,
                ..attrs_none()
            };
            let dst = self.dst_abs.clone();
            if let Err(e) = session.command(
                "setstat after publication",
                None,
                session.api.set_metadata(dst, attrs),
            ) {
                report.mtime_error = Some(e);
            } else {
                let dst = self.dst_abs.clone();
                if let Ok(attributes) =
                    session.command("stat back", None, session.api.symlink_metadata(dst))
                {
                    report.mtime_ondisk_ms = attributes.mtime.map(|seconds| seconds as i64 * 1000);
                }
            }
        }
        Ok(report)
    }

    fn resume(&mut self, error: VfsError, reopens: usize) -> VfsResult<u64> {
        self.copier.take();
        self.file.take();
        let (session, file, offset) =
            self.upload
                .reopen(&self.connection, &self.sftp, &self.tmp_abs, error, reopens)?;
        self.sftp = session;
        self.file = Some(file);
        Ok(offset)
    }
}

impl WriteStaged for SftpStaged {
    fn enable_resume(&mut self) {
        self.upload.enabled = true;
    }

    fn partial_stage(&self) -> VfsResult<super::super::PartialStage> {
        super::super::PartialStage::from_temp(&self.tmp_rel, None)
    }

    fn retain_partial(&mut self, retain: bool) {
        self.retain_partial = retain;
    }

    fn check_publish_session(&self) -> VfsResult<()> {
        self.publish_session().map(drop)
    }

    fn revalidate_publish_session(
        &mut self,
        verify: &mut dyn FnMut(&dyn WriteStaged) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let current = self.connection.session()?;
        let checked = self.verified_session.get().unwrap_or(&self.sftp);
        if !self.upload.enabled || self.file.is_some() || Arc::ptr_eq(checked, &current) {
            return Ok(self.check_publish_session()?);
        }
        // A read to EOF pins the channel before its digest has been compared.
        // Never authorize cleanup of a substituted path on a failed proof.
        let previous = std::mem::take(&mut self.verified_session);
        let result = verify(self).and_then(|()| Ok(self.check_publish_session()?));
        if result.is_err() {
            self.verified_session = previous;
        }
        result
    }

    fn resume_offset(&self) -> Option<u64> {
        self.upload.resumed_at
    }

    fn resumed(&self) -> bool {
        self.upload.resumed_at.is_some()
            || (self.upload.enabled
                && self
                    .connection
                    .session()
                    .is_ok_and(|session| !Arc::ptr_eq(&session, &self.sftp)))
    }

    fn copy_from_prior(&mut self, from: u64, buf: &[u8]) -> VfsResult<u64> {
        use tokio::io::AsyncSeekExt;

        if !self.upload.enabled
            || !self.connection.extensions.copy_data.yes()
            || buf.is_empty()
            || buf.len() as u64 > crate::model::chunk::SSH_BLOCK_SIZE
        {
            return Err(VfsError::unsupported("invalid SSH block copy"));
        }
        let mut reopens = 0;
        let offset = loop {
            let conn = &self.connection;
            let result = (|| {
                if !Arc::ptr_eq(&self.sftp, &conn.session()?) {
                    return Err(VfsError::new(
                        VfsErrorKind::Transient,
                        "SSH upload channel changed",
                    ));
                }
                let offset = self
                    .upload
                    .flush_before_copy(&self.sftp, self.file.as_mut().expect("copy after seal"))?;
                if self.copier.is_none() {
                    self.copier = Some(super::copy_data::Copier::open(
                        conn,
                        &self.dst_abs,
                        &self.tmp_abs,
                        offset,
                    )?);
                }
                Ok(offset)
            })();
            match result {
                Ok(offset) => break offset,
                Err(error) => {
                    self.resume(error, reopens)?;
                    reopens += 1;
                }
            }
        };
        let conn = &self.connection;
        let length = buf.len() as u64;
        let next = offset
            .checked_add(length)
            .ok_or_else(|| VfsError::unsupported("block offset overflow"))?;
        self.reused = true;
        let result = block_with_timeout(
            conn.rt.handle(),
            conn.timeout,
            "SFTP copy-data",
            None,
            async {
                self.copier
                    .as_ref()
                    .expect("copy handle")
                    .append(from, length, offset)
                    .await?;
                self.file
                    .as_mut()
                    .expect("stage handle")
                    .seek(std::io::SeekFrom::Start(next))
                    .await
                    .map_err(stream_error)?;
                Ok(())
            },
        );
        match result {
            Ok(()) => {
                self.upload.copied(buf);
                Ok(length)
            }
            Err(error) => {
                self.upload.interrupted_copy(buf);
                let actual = self.resume(error, reopens)?;
                Ok(actual.saturating_sub(offset).min(length))
            }
        }
    }

    fn write(&mut self, buf: &[u8]) -> VfsResult<()> {
        if self.upload.fresh() && buf.len() as u64 <= super::super::SMALL_TRANSFER {
            let file = self.file.take().expect("write after seal");
            match self.upload.start_batch(&self.sftp, file, buf) {
                Ok(open) => self.file = Some(open),
                Err(error) => {
                    self.resume(error, 0)?;
                }
            }
            return Ok(());
        }
        let file = self.file.as_mut().expect("write after seal");
        match self.upload.write(&self.sftp, file, buf) {
            Ok(()) => Ok(()),
            Err(error) => self.resume(error, 0).map(drop),
        }
    }

    fn block_size(&self) -> usize {
        480 * 1024
    }

    fn seal(&mut self, fsync: bool) -> VfsResult<()> {
        use tokio::io::AsyncWriteExt;
        if fsync && !self.fsync_supported {
            return Err(VfsError::unsupported(
                "fsync requested but the SFTP server did not advertise fsync@openssh.com",
            ));
        }
        let mut retries = 0;
        if let Some(copier) = self.copier.take() {
            let conn = &self.connection;
            if let Err(error) = block_with_timeout(
                conn.rt.handle(),
                conn.timeout,
                "close copy-data",
                None,
                copier.close(),
            ) {
                self.resume(error, retries)?;
                retries += 1;
            }
        }
        while let Some(mut file) = self.file.take() {
            let result = self.sftp.block("seal SFTP stage", async {
                file.flush().await.map_err(stream_error)?;
                if let Some(mode) = self.hint.mode {
                    file.set_metadata(FileAttributes {
                        permissions: Some(mode),
                        ..attrs_none()
                    })
                    .await
                    .map_err(|e| map_sftp_err("set staged mode", e))?;
                }
                if fsync {
                    file.sync_all()
                        .await
                        .map_err(|e| map_sftp_err("fsync stage", e))?;
                }
                file.shutdown().await.map_err(stream_error)
            });
            match result {
                Ok(()) => self.upload.confirm(),
                Err(error) => {
                    drop(file);
                    self.resume(error, retries)?;
                    retries += 1;
                }
            }
        }
        Ok(())
    }

    fn staged_len(&self) -> VfsResult<u64> {
        let attrs = self.connection.read(|session| {
            let conn = &self.connection;
            if !Arc::ptr_eq(&self.sftp, session) {
                session.block(
                    "check stage parents",
                    super::resume::check_parents(&session.api, &conn.root_abs, &self.tmp_abs),
                )?;
            }
            session.command(
                "staged_len",
                None,
                session.api.symlink_metadata(&self.tmp_abs),
            )
        })?;
        let meta = super::meta_of(&attrs)?;
        if meta.kind != super::VfsEntryKind::File {
            return Err(VfsError::new(
                VfsErrorKind::Protocol,
                "stage is no longer a regular file",
            ));
        }
        Ok(meta.size)
    }

    fn staged_digest(
        &self,
        size: u64,
        checkpoint: &mut dyn FnMut() -> std::io::Result<()>,
    ) -> VfsResult<Option<crate::model::digest::Blake3Digest>> {
        if self.upload.enabled && size <= super::super::SMALL_TRANSFER {
            checkpoint()?;
            return super::batch::digest(
                &self.connection,
                &self.tmp_abs,
                size,
                &self.verified_session,
            )
            .map(Some);
        }
        let proof = super::blocks::proof(
            &self.connection,
            &self.tmp_rel,
            size,
            false,
            &mut |_| checkpoint(),
            Some(&self.verified_session),
        )?;
        Ok(proof.map(|proof| proof.full))
    }

    fn open_staged_read(&self) -> VfsResult<Box<dyn ReadStream>> {
        SftpRead::open(
            &self.connection,
            self.tmp_abs.clone(),
            ReadPurpose::Verify(self.verified_session.clone()),
        )
    }

    fn commit(mut self: Box<Self>) -> VfsResult<CommitReport> {
        self.commit_inner(true)
    }

    fn commit_noreplace(mut self: Box<Self>) -> VfsResult<CommitReport> {
        self.commit_inner(false)
    }
}

impl Drop for SftpStaged {
    fn drop(&mut self) {
        if !self.committed {
            use tokio::io::AsyncWriteExt;
            if let Some(mut f) = self.file.take() {
                let _ = self.sftp.block("close staged upload", async {
                    f.shutdown().await.map_err(stream_error)
                });
            }
            if self.retain_partial {
                return;
            }
            let Ok(s) = self.connection.session() else {
                self.remember_abandoned_stage();
                return;
            };
            if !Arc::ptr_eq(&s, self.verified_session.get().unwrap_or(&self.sftp)) {
                // A failed reopen can mean a substituted parent or stage. Its name
                // alone no longer authorizes either unlink or deferred cleanup.
                crate::log_warn!(
                    "sftp",
                    "Unverified staging path left untouched after reconnect"
                );
                return;
            }
            if s.command(
                "remove abandoned stage",
                None,
                s.api.remove_file(&self.tmp_abs),
            )
            .is_err()
            {
                self.remember_abandoned_stage();
            }
        }
    }
}
