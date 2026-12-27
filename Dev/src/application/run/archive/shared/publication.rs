//! Proof of a split publication. An extra generation alone is ambiguous. The
//! two independent intents must predate publication and bind its exact bytes.
use super::{fingerprint, invalid, store, Pair};
use crate::fs::vfs::{Vfs, VfsEntryKind};
use crate::model::plan::Side;
use serde::{Deserialize, Serialize};
use std::io::{self, Read};

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Intent {
    schema: u8,
    transaction: String,
    binding: String,
    length: u64,
}

#[derive(Debug, PartialEq)]
pub(super) struct Pending {
    pub missing: Side,
    pub length: u64,
    pub token: String,
}

fn witness_folder(directory: &store::Directory) -> String {
    directory.path.replacen("shared-v1-", "prepare-v1-", 1)
}

fn binding(
    pair: &Pair<'_>,
    directory: &store::Directory,
    parent: Option<&String>,
    name: &str,
) -> io::Result<String> {
    fingerprint(&(
        "shared-prepare-v1",
        &directory.path,
        pair.policy()?,
        parent,
        name,
    ))
}

fn read(root: &dyn Vfs, folder: &str, name: &str) -> io::Result<Vec<u8>> {
    let path = format!("{folder}/{name}");
    if !store::is_dir(root, folder)?
        || !root.stat(&path)?.is_some_and(|entry| {
            entry.kind == VfsEntryKind::File && entry.size > 0 && entry.size <= 1024
        })
    {
        return Err(invalid("Shared history differs between folders without both preparation records. Protect both copies and restore verified history"));
    }
    let mut bytes = Vec::new();
    root.open_read(&path)?.take(1025).read_to_end(&mut bytes)?;
    if bytes.len() > 1024 {
        return Err(invalid("Oversized shared history preparation record"));
    }
    Ok(bytes)
}

fn read_both(pair: &Pair<'_>, directory: &store::Directory, name: &str) -> io::Result<Vec<u8>> {
    let folder = witness_folder(directory);
    let bytes = read(pair.source.as_ref(), &folder, name)?;
    if bytes != read(pair.target.as_ref(), &folder, name)? {
        return Err(invalid(
            "Shared history preparation records disagree. Preserve both copies",
        ));
    }
    Ok(bytes)
}

pub(super) fn recognize(
    pair: &Pair<'_>,
    directory: &store::Directory,
    missing: Side,
) -> io::Result<Pending> {
    let (name, prefix) = directory
        .names
        .split_last()
        .ok_or_else(|| invalid("Missing shared history tip"))?;
    let bytes = read_both(pair, directory, name)?;
    let intent: Intent = serde_json::from_slice(&bytes)
        .map_err(|_| invalid("Malformed shared history preparation record"))?;
    if intent.schema != 1
        || intent.length == 0
        || intent.length > store::MAX_BYTES
        || intent.transaction.len() != 32
        || !intent.transaction.bytes().all(|b| b.is_ascii_hexdigit())
        || intent.binding != binding(pair, directory, prefix.last(), name)?
    {
        return Err(invalid(
            "The preparation records do not match this pair, policy or version",
        ));
    }
    let token = fingerprint(&(&intent, &missing))?;
    Ok(Pending {
        missing,
        length: intent.length,
        token,
    })
}

pub(super) fn prepare(
    pair: &Pair<'_>,
    directory: &store::Directory,
    name: &str,
    length: u64,
    verify: &dyn Fn() -> io::Result<()>,
) -> io::Result<Vec<u8>> {
    let intent = Intent {
        schema: 1,
        transaction: crate::foundation::token::random_token_128()
            .map_err(|_| invalid("Cannot create history transaction identity"))?,
        binding: binding(pair, directory, directory.head(), name)?,
        length,
    };
    let bytes = serde_json::to_vec(&intent)?;
    let folder = witness_folder(directory);
    for root in [pair.source.as_ref(), pair.target.as_ref()] {
        let stage = store::stage(root, &folder, name, &bytes, verify)?;
        verify()?;
        stage.check_publish_session()?;
        stage.commit_noreplace()?;
    }
    if read_both(pair, directory, name)? != bytes {
        return Err(invalid(
            "Shared history preparation changed before publication",
        ));
    }
    Ok(bytes)
}

pub(super) fn retire(
    pair: &Pair<'_>,
    directory: &store::Directory,
    name: &str,
    expected: &[u8],
    verify: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let folder = witness_folder(directory);
    for root in [pair.source.as_ref(), pair.target.as_ref()] {
        verify()?;
        if read(root, &folder, name)? != expected {
            return Err(invalid(
                "Shared history preparation changed before retirement",
            ));
        }
        root.remove_file(&format!("{folder}/{name}"))?;
    }
    Ok(())
}

impl Pair<'_> {
    /// The original Compare has already read the surviving tip as a complete,
    /// policy-bound agreement. Do not run a single file operation until the
    /// missing metadata has also been verified under the original pair of leases.
    pub(super) fn repair(
        &self,
        view: &super::View,
        verify: &dyn Fn() -> io::Result<()>,
    ) -> io::Result<super::View> {
        let dir = view
            .directory
            .as_ref()
            .ok_or_else(|| invalid("Missing history directory"))?;
        let pending = dir
            .pending
            .as_ref()
            .ok_or_else(|| invalid("No pending history repair"))?;
        let name = dir.head().ok_or_else(|| invalid("Missing history tip"))?;
        let destination = match pending.missing {
            Side::Source => self.source.as_ref(),
            Side::Target => self.target.as_ref(),
        };
        let mut data = Vec::new();
        dir.check_copies(self, dir.names.len() - 1, store::MAX_BYTES, &mut data)?
            .ok_or_else(|| invalid("Missing shared history data"))?;
        let intent = read_both(self, dir, name)?;
        let stage = store::stage(destination, &dir.path, name, &data, verify)?;
        self.unchanged(&view.revision)?;
        dir.recheck_head(self)?;
        verify()?;
        stage.check_publish_session()?;
        stage.commit_noreplace()?;
        let completed = self.observe()?;
        let mut expected = view.revision.clone();
        expected.repair = None;
        if completed.revision != expected {
            return Err(invalid(
                "Shared history changed while completing recovery. Run Compare again",
            ));
        }
        retire(self, dir, name, &intent, verify)?;
        Ok(completed)
    }
}
