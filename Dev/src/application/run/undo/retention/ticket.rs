//! A cleanup can lose its last receipt before all payloads are removed.
//! Keep a local audit copy until completion. Its paths are never replayed.
use super::{grant, invalid, Batch, Pair, Scope};
use crate::foundation::path::RootRelativePath;
use crate::fs::local_root::LocalRoot;
use std::{
    fs::File,
    io::{self, Write},
};

pub(super) struct Ticket {
    root: LocalRoot,
    path: RootRelativePath,
    file: File,
}

fn name(scope: &Scope) -> io::Result<RootRelativePath> {
    RootRelativePath::new(format!("{}.cleanup", scope.id)).map_err(io::Error::other)
}

pub(super) fn start(
    pair: Pair<'_>,
    scope: &Scope,
    batches: &[Batch],
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<Ticket> {
    check()?;
    let root = LocalRoot::create(grant::directory())?;
    let path = name(scope)?;
    let mut stage = root.create_staged(&path)?;
    stage.write_all(&serde_json::to_vec(&(
        grant::binding(pair, scope)?,
        batches,
    ))?)?;
    stage.seal(true)?;
    check()?;
    stage.commit_noreplace().map_err(|e| {
        io::Error::other(format!(
            "Cannot start cleanup. Inspect recovery storage first. {e}"
        ))
    })?;
    root.sync_parent(&path)?;
    let file = root.open_read(&path)?;
    Ok(Ticket { root, path, file })
}

impl Ticket {
    pub(super) fn finish(self) -> io::Result<()> {
        self.root.remove_open_file(&self.path, &self.file)?;
        self.root.sync_parent(&self.path)
    }
}

fn open(scope: &Scope) -> io::Result<Option<Ticket>> {
    let path = name(scope)?;
    let result = LocalRoot::open(grant::directory()).and_then(|root| {
        let file = root.open_read(&path)?;
        Ok(Ticket { root, path, file })
    });
    match result {
        Ok(ticket) => Ok(Some(ticket)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn hash(mut file: &File) -> io::Result<String> {
    let mut h = blake3::Hasher::new();
    io::copy(&mut file, &mut h)?;
    Ok(h.finalize().to_hex().to_string())
}

pub(super) fn pending(scope: &Scope) -> io::Result<Option<String>> {
    open(scope)?.map(|t| hash(&t.file)).transpose()
}

pub(super) fn archive(
    scope: &Scope,
    digest: &str,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let stale = || invalid("Cleanup record changed. Inspect recovery storage again.");
    let ticket = open(scope)?.ok_or_else(stale)?;
    let name = RootRelativePath::new(format!("{digest}.interrupted")).map_err(io::Error::other)?;
    check()?;
    let mut stage = ticket.root.create_staged(&name)?;
    io::copy(&mut &ticket.file, &mut stage)?;
    stage.seal(true)?;
    check()?;
    match stage.commit_noreplace() {
        Ok(()) => ticket.root.sync_parent(&name)?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    if hash(&ticket.root.open_read(&name)?)? != digest || pending(scope)?.as_deref() != Some(digest)
    {
        return Err(stale());
    }
    check()?;
    ticket.finish()
}
