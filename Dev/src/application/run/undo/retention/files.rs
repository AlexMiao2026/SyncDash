//! Every deletion names a single authenticated file. Never traverse a
//! user-provided path or recursively remove a batch directory.

use super::{catalog, content, invalid, Pair, Scope, Side};
use crate::foundation::{
    dirs,
    names::TEMP_PREFIX,
    path::{split_parent, RootRelativePath},
    token::random_token_128,
};
use crate::fs::{
    local_root::LocalRoot,
    vfs::{Vfs, VfsEntryKind},
};
use crate::model::digest::is_blake3_hex;
use std::io::{self, Read};

#[derive(Clone, Copy, Debug, Ord, PartialOrd, Eq, PartialEq, serde::Serialize)]
pub(super) enum Location {
    Source,
    Target,
    Private,
    Trash,
    Checkpoints,
}

impl Location {
    pub(super) fn side(side: &Side) -> Self {
        match side {
            Side::Source => Self::Source,
            Side::Target => Self::Target,
        }
    }

    pub(super) fn root<'a>(&self, pair: Pair<'a>) -> Option<&'a dyn Vfs> {
        match self {
            Self::Source => Some(pair.source.as_ref()),
            Self::Target => Some(pair.target.as_ref()),
            _ => None,
        }
    }

    fn local(&self, pair: Pair<'_>, scope: &Scope) -> io::Result<Option<LocalRoot>> {
        let path = match self {
            Self::Private => scope.local(pair)?,
            Self::Trash => crate::store::trash::trash_root(),
            Self::Checkpoints => dirs::data_dir().join("sftp-recovery"),
            _ => return Ok(self.root(pair).and_then(Vfs::local_root).cloned()),
        };
        catalog::validate_location(pair, &path)?;
        LocalRoot::open(path).map(Some)
    }
}

#[derive(serde::Serialize)]
pub(super) struct File {
    pub location: Location,
    pub path: RootRelativePath,
    pub size: u64,
    digest: String,
}

fn changed() -> io::Error {
    invalid("A recovery file has changed. Preview cleanup again.")
}

fn verify(input: impl Read, size: u64, digest: &str) -> io::Result<()> {
    let mut hash = blake3::Hasher::new();
    let n = io::copy(&mut input.take(size.saturating_add(1)), &mut hash)?;
    if n != size || hash.finalize().to_hex().as_str() != digest {
        return Err(changed());
    }
    Ok(())
}

impl File {
    pub(super) fn new(
        location: Location,
        path: String,
        size: u64,
        digest: String,
    ) -> io::Result<Self> {
        if !is_blake3_hex(&digest) {
            return Err(changed());
        }
        Ok(Self {
            location,
            path: RootRelativePath::new(path).map_err(io::Error::other)?,
            size,
            digest,
        })
    }

    pub(super) fn key(&self) -> (Location, String) {
        (self.location, self.path.as_str().to_owned())
    }

    fn verify_remote(&self, root: &dyn Vfs, path: &str) -> io::Result<()> {
        let meta = content::inspect(root, path)?.ok_or_else(changed)?;
        if meta.kind != VfsEntryKind::File || meta.size != self.size {
            return Err(changed());
        }
        if let Some(proof) = root.file_proof(path, self.size, false, &mut |_| Ok(()))? {
            if proof.full.as_str() != self.digest {
                return Err(changed());
            }
        } else {
            verify(root.open_read(path)?, self.size, &self.digest)?;
        }
        Ok(())
    }

    pub(super) fn check(&self, pair: Pair<'_>, scope: &Scope) -> io::Result<()> {
        if let Some(root) = self.location.local(pair, scope)? {
            return verify(root.open_read(&self.path)?, self.size, &self.digest);
        }
        let remote = self.location.root(pair).ok_or_else(changed)?;
        if !remote.caps().exclusive_entry_rename.yes() {
            return Err(invalid(
                "Cleanup requires an exclusive claim on the remote file.",
            ));
        }
        self.verify_remote(remote, self.path.as_str())
    }

    pub(super) fn remove(
        &self,
        pair: Pair<'_>,
        scope: &Scope,
        check: &dyn Fn() -> io::Result<()>,
    ) -> io::Result<()> {
        check()?;
        if let Some(root) = self.location.local(pair, scope)? {
            let file = root.open_read(&self.path)?;
            verify(&file, self.size, &self.digest)?;
            check()?;
            root.remove_open_file(&self.path, &file)?;
            return root.sync_parent(&self.path);
        }
        let remote = self.location.root(pair).ok_or_else(changed)?;
        let path = self.path.as_str();
        let (parent, _) = split_parent(path);
        let token = random_token_128().map_err(|e| io::Error::other(e.to_string()))?;
        let claim = format!("{parent}{TEMP_PREFIX}retire.{token}");
        if !content::inspect(remote, path)?.is_some_and(|m| m.kind == VfsEntryKind::File) {
            return Err(changed());
        }
        check()?;
        remote.rename_noreplace(path, &claim)?;
        // Inspect the occupant we actually claimed. A concurrent replacement at
        // the original name is never a deletion target.
        let result = self
            .verify_remote(remote, &claim)
            .and_then(|_| check())
            .and_then(|_| remote.remove_file(&claim).map_err(io::Error::from));
        if let Err(error) = result {
            if check().is_err() || remote.rename_noreplace(&claim, path).is_err() {
                return Err(io::Error::other(format!(
                    "Cleanup stopped. Inspect the retained file at {claim}. {error}"
                )));
            }
            return Err(error);
        }
        Ok(())
    }
}
