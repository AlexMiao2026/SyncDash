//! Staged-file lifecycle: write, seal, and one-entry commit.

use std::io::{Read, Seek, Write};

use crate::foundation::names::TEMP_PREFIX;
use crate::foundation::path::EntryName;

use super::identity::{random_token, EntryNameOsStr};
use super::{LocalDirectory, LocalStagedFile};

impl LocalStagedFile {
    pub(super) fn create(
        parent: LocalDirectory,
        destination_name: EntryName,
    ) -> std::io::Result<Self> {
        loop {
            let temporary_name =
                EntryName::try_from(format!("{TEMP_PREFIX}stage.{}", random_token()?))
                    .expect("generated staging names satisfy the entry-name contract");
            match parent.create_file(temporary_name.as_os_str()) {
                Ok(file) => {
                    return Ok(Self {
                        parent,
                        temporary_name,
                        destination_name,
                        file: Some(file),
                        committed: false,
                        retain_partial: false,
                        sync_parent_on_commit: false,
                    })
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    pub(crate) fn retain_partial(&mut self, retain: bool) {
        self.retain_partial = retain;
    }

    pub(crate) fn partial_identity(&self) -> std::io::Result<(&str, (u64, u64))> {
        let file = self
            .file
            .as_ref()
            .ok_or_else(|| std::io::Error::other("stage already sealed"))?;
        let (id, links) = super::identity::file_details(file)?;
        if links != 1 {
            return Err(std::io::Error::other(
                "partial file has additional hard links",
            ));
        }
        Ok((self.temporary_name.as_str(), (id.device, id.file)))
    }

    pub fn staged_len(&self) -> std::io::Result<u64> {
        match &self.file {
            Some(file) => Ok(file.metadata()?.len()),
            None => Ok(self.parent.metadata(self.temporary_name.as_os_str())?.len()),
        }
    }

    pub fn try_clone_file(&self) -> std::io::Result<std::fs::File> {
        match &self.file {
            Some(file) => file.try_clone(),
            None => self.parent.open_read(self.temporary_name.as_os_str()),
        }
    }

    pub fn set_mtime(&self, mtime_ms: i64) -> std::io::Result<()> {
        match &self.file {
            Some(file) => {
                let time = filetime::FileTime::from_unix_time(
                    mtime_ms.div_euclid(1000),
                    (mtime_ms.rem_euclid(1000) * 1_000_000) as u32,
                );
                filetime::set_file_handle_times(file, None, Some(time))
            }
            None => self
                .parent
                .set_mtime(self.temporary_name.as_os_str(), mtime_ms),
        }
    }

    #[cfg(unix)]
    pub fn set_mode(&self, mode: u32) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let file = self.try_clone_file()?;
        file.set_permissions(std::fs::Permissions::from_mode(mode))
    }

    pub fn write_all_from(&mut self, reader: &mut dyn Read) -> std::io::Result<u64> {
        std::io::copy(reader, self.file_mut()?)
    }

    pub fn write_at(&mut self, offset: u64, bytes: &[u8]) -> std::io::Result<()> {
        let file = self.file_mut()?;
        file.seek(std::io::SeekFrom::Start(offset))?;
        file.write_all(bytes)
    }

    pub fn set_len(&mut self, length: u64) -> std::io::Result<()> {
        self.file_mut()?.set_len(length)
    }

    pub fn seal(&mut self, fsync: bool) -> std::io::Result<()> {
        self.sync_parent_on_commit |= fsync;
        if let Some(mut file) = self.file.take() {
            file.flush()?;
            if fsync {
                file.sync_all()?;
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn sync_file(&self) -> std::io::Result<()> {
        self.try_clone_file()?.sync_all()
    }

    /// The sealed reopen cannot share [`Self::try_clone_file`]'s read-only lane here:
    /// `FlushFileBuffers` demands write access (denied through a read handle, measured on Win11
    /// 26200). Unix keeps the read-only reopen because a staged payload may already carry a
    /// read-only mode, and fsync through `O_RDONLY` is valid there; on Windows `set_mode` does
    /// not exist, so the temporary stays writable until commit.
    #[cfg(windows)]
    pub fn sync_file(&self) -> std::io::Result<()> {
        match &self.file {
            Some(file) => file.sync_all(),
            None => self
                .parent
                .open_read_write(self.temporary_name.as_os_str())?
                .sync_all(),
        }
    }

    pub fn commit(mut self) -> std::io::Result<()> {
        if self.file.is_some() {
            self.seal(true)?;
        }
        self.parent.rename(
            self.temporary_name.as_os_str(),
            &self.parent,
            self.destination_name.as_os_str(),
        )?;
        self.committed = true;
        if self.sync_parent_on_commit {
            self.parent.sync_all()?;
        }
        Ok(())
    }

    pub fn commit_noreplace(mut self) -> std::io::Result<()> {
        if self.file.is_some() {
            self.seal(true)?;
        }
        self.parent.rename_noreplace(
            self.temporary_name.as_os_str(),
            &self.parent,
            self.destination_name.as_os_str(),
        )?;
        self.committed = true;
        if self.sync_parent_on_commit {
            self.parent.sync_all()?;
        }
        Ok(())
    }

    fn file_mut(&mut self) -> std::io::Result<&mut std::fs::File> {
        self.file
            .as_mut()
            .ok_or_else(|| std::io::Error::other("staged file is already sealed"))
    }
}

impl Write for LocalStagedFile {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.file
            .as_mut()
            .ok_or_else(|| std::io::Error::other("staged file is already sealed"))?
            .write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file
            .as_mut()
            .ok_or_else(|| std::io::Error::other("staged file is already sealed"))?
            .flush()
    }
}

impl Drop for LocalStagedFile {
    fn drop(&mut self) {
        if !self.committed && !self.retain_partial {
            self.file.take();
            let _ = self.parent.remove_file(self.temporary_name.as_os_str());
        }
    }
}

impl super::LocalRoot {
    pub(crate) fn matches_partial(
        &self,
        temporary: &crate::foundation::path::RootRelativePath,
        expected: (u64, u64),
    ) -> std::io::Result<bool> {
        let file = self.open_read(temporary)?;
        let (id, links) = super::identity::file_details(&file)?;
        Ok((id.device, id.file) == expected && links == 1)
    }

    pub(crate) fn reopen_staged(
        &self,
        destination: &crate::foundation::path::RootRelativePath,
        temporary: &crate::foundation::path::RootRelativePath,
        expected: (u64, u64),
        offset: u64,
    ) -> std::io::Result<LocalStagedFile> {
        let (parent, destination_name) = self.open_parent(destination)?;
        let (directory, temporary_name) = super::split_parent(temporary.as_str());
        if directory != super::split_parent(destination.as_str()).0
            || temporary_name == destination_name
            || !temporary_name
                .as_str()
                .strip_prefix(TEMP_PREFIX)
                .and_then(|name| name.strip_prefix("stage."))
                .is_some_and(|token| {
                    crate::foundation::token::is_lower_hex(
                        token,
                        crate::foundation::token::TOKEN_HEX_LEN,
                    )
                })
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid local staging path",
            ));
        }
        let mut file = parent.open_read_write(temporary_name.as_os_str())?;
        let (id, links) = super::identity::file_details(&file)?;
        if (id.device, id.file) != expected || links != 1 || file.metadata()?.len() != offset {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "partial file changed before reopening",
            ));
        }
        file.seek(std::io::SeekFrom::Start(offset))?;
        Ok(LocalStagedFile {
            parent,
            temporary_name,
            destination_name,
            file: Some(file),
            committed: false,
            retain_partial: true,
            sync_parent_on_commit: false,
        })
    }
}
