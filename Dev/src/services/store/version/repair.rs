//! Rebuild individual index rows from receipt-bound originals. Unknown rows
//! and directories are never adopted or removed. Preserve the old index.
use super::{
    content::{invalid_data, read_version_metadata, relative_path, validate_version_metadata_size},
    index_digest, owned,
    retention::list_from_local_root,
    VersionIndexEntry,
};
use crate::foundation::{
    names::VERSION_STORE_DIR, path::RootRelativePath, token::random_token_128,
};
use crate::fs::local_root::LocalRoot;
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

pub(crate) type Evidence = BTreeMap<String, BTreeMap<String, (u64, String)>>;

#[derive(serde::Serialize)]
pub(crate) struct Plan {
    before: Option<String>,
    pub changes: BTreeMap<String, VersionIndexEntry>,
    pub protected: usize,
    proofs: Vec<String>,
}

fn index() -> io::Result<RootRelativePath> {
    relative_path(format!("{VERSION_STORE_DIR}/index.jsonl"))
}

fn read(root: &LocalRoot) -> io::Result<Option<Vec<u8>>> {
    match read_version_metadata(root, &index()?, "version index") {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn digest(bytes: &Option<Vec<u8>>) -> Option<String> {
    bytes.as_ref().map(|b| blake3::hash(b).to_hex().to_string())
}

pub(crate) fn inspect(root: &LocalRoot, expected: &Evidence) -> io::Result<Plan> {
    let before = digest(&read(root)?);
    let current = list_from_local_root(root)?
        .into_iter()
        .map(|row| (row.id.as_str().to_owned(), row))
        .collect::<BTreeMap<_, _>>();
    let mut plan = Plan {
        before,
        changes: BTreeMap::new(),
        protected: 0,
        proofs: Vec::new(),
    };
    for (id, files) in expected {
        match owned::reconstruct(root, id, files, true) {
            Ok((entry, proof)) => {
                if current.get(id).map(index_digest).transpose()? != Some(index_digest(&entry)?) {
                    plan.proofs.push(
                        blake3::hash(&serde_json::to_vec(&proof)?)
                            .to_hex()
                            .to_string(),
                    );
                    plan.changes.insert(id.clone(), entry);
                }
            }
            Err(error) => {
                crate::log_warn!("repair", "Protected version {id}: {error}");
                plan.protected += 1;
            }
        }
    }
    Ok(plan)
}

pub(crate) fn publish(
    root: &LocalRoot,
    plan: &Plan,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    if plan.changes.is_empty() {
        return Ok(());
    }
    let stale = || invalid_data("Version index changed. Inspect recovery storage again.");
    let original = read(root)?;
    if digest(&original) != plan.before {
        return Err(stale());
    }
    let path = index()?;
    let mut body = Vec::new();
    let mut changes = plan.changes.clone();
    if let Some(bytes) = &original {
        for line in bytes.split_inclusive(|&byte| byte == b'\n') {
            if !line.iter().all(u8::is_ascii_whitespace) {
                let old: VersionIndexEntry = serde_json::from_slice(line)?;
                if let Some(repaired) = changes.remove(old.id.as_str()) {
                    writeln!(body, "{}", serde_json::to_string(&repaired)?)?;
                    continue;
                }
            }
            body.extend_from_slice(line);
        }
    }
    if !body.is_empty() && !body.ends_with(b"\n") {
        body.push(b'\n');
    }
    for entry in changes.values() {
        writeln!(body, "{}", serde_json::to_string(entry)?)?;
    }
    validate_version_metadata_size(&body, "version index")?;
    check()?;
    if let Some(bytes) = &original {
        let token = random_token_128().map_err(|e| io::Error::other(e.to_string()))?;
        let backup = relative_path(format!("{VERSION_STORE_DIR}/index-before-{token}.jsonl"))?;
        let mut old = root.create_staged(&backup)?;
        old.write_all(bytes)?;
        old.seal(true)?;
        check()?;
        old.commit_noreplace()?;
        root.sync_parent(&backup)?;
    }
    let mut staged = root.create_staged(&path)?;
    staged.write_all(&body)?;
    staged.seal(true)?;
    if read(root)? != original {
        return Err(stale());
    }
    check()?;
    if original.is_some() {
        staged.commit()?;
    } else {
        staged.commit_noreplace()?;
    }
    root.sync_parent(&path)
}
