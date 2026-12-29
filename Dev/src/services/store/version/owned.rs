//! Map an undo receipt to exactly one indexed version. The manifest and
//! index must describe the same payloads. Other paths are never candidates.

use super::{
    content::{invalid_data, read_version_metadata, relative_path},
    index_digest, replay_delta,
    retention::list_from_local_root,
    VersionIndexEntry, VersionManifest, VersionPayloadKind,
};
use crate::foundation::{
    names::VERSION_STORE_DIR,
    path::EntryName,
    token::{is_lower_hex, TOKEN_HEX_LEN},
};
use crate::fs::local_root::LocalRoot;
use std::{
    collections::{BTreeMap, HashSet},
    io,
};

pub(crate) struct OwnedVersion {
    pub index_digest: String,
    pub files: Vec<(String, u64, String)>,
}

fn invalid() -> io::Error {
    invalid_data("Version evidence does not match the reviewed originals.")
}

pub(crate) fn review_owned(
    local: &LocalRoot,
    id: &str,
    expected: &BTreeMap<String, (u64, String)>,
) -> io::Result<OwnedVersion> {
    let index = list_from_local_root(local)?
        .into_iter()
        .find(|entry| entry.id.as_str() == id)
        .ok_or_else(invalid)?;
    let (candidate, files) = reconstruct(local, id, expected, false)?;
    let digest = index_digest(&index)?;
    if index_digest(&candidate)? != digest {
        return Err(invalid());
    }
    Ok(OwnedVersion {
        index_digest: digest,
        files,
    })
}

type Payloads = Vec<(String, u64, String)>;

pub(super) fn reconstruct(
    local: &LocalRoot,
    id: &str,
    expected: &BTreeMap<String, (u64, String)>,
    verify_whole: bool,
) -> io::Result<(VersionIndexEntry, Payloads)> {
    let (time, token) = id.split_once('-').ok_or_else(invalid)?;
    if time.parse::<u64>().is_err() || !is_lower_hex(token, TOKEN_HEX_LEN) {
        return Err(invalid());
    }
    let folder = format!("{VERSION_STORE_DIR}/{id}");
    let mut files = Vec::new();
    let mut metadata = |name: &str| -> io::Result<Vec<u8>> {
        let path = format!("{folder}/{name}");
        let bytes = read_version_metadata(local, &relative_path(&path)?, name)?;
        files.push((
            path,
            bytes.len() as u64,
            blake3::hash(&bytes).to_hex().to_string(),
        ));
        Ok(bytes)
    };
    let manifest: VersionManifest = serde_json::from_slice(&metadata("manifest.json")?)?;
    let plan = metadata("plan.jsonl")?;
    let lines = plan
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty());
    let mut ops = 0;
    for line in lines {
        let _: crate::model::plan::Op = serde_json::from_slice(line)?;
        ops += 1;
    }
    if manifest.id.as_str() != id || manifest.entries.len() != expected.len() || expected.is_empty()
    {
        return Err(invalid());
    }
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for entry in manifest.entries {
        let path = entry.relative_path.as_str();
        let (size, digest) = expected.get(path).ok_or_else(invalid)?;
        if !seen.insert(path.to_owned()) || entry.old_size != *size || &entry.old_hash != digest {
            return Err(invalid());
        }
        let file = match entry.payload_kind {
            VersionPayloadKind::Whole if entry.recipe.is_none() && entry.new_hash.is_none() => {
                let blob = format!("{folder}/files/{path}");
                if verify_whole {
                    use std::io::Read;
                    let mut input = local
                        .open_read(&relative_path(&blob)?)?
                        .take(size.saturating_add(1));
                    let mut hash = blake3::Hasher::new();
                    if io::copy(&mut input, &mut hash)? != *size
                        || hash.finalize().to_hex().as_str() != digest
                    {
                        return Err(invalid());
                    }
                }
                (blob, *size, digest.clone())
            }
            VersionPayloadKind::ReverseDelta => {
                // A changed or unavailable base leaves the full version protected.
                let id = EntryName::try_from(id).map_err(io::Error::other)?;
                replay_delta(local, &id, &entry.relative_path, |_| Ok(()))?;
                let blob = format!("{folder}/rdelta/{path}");
                let mut input = local.open_read(&relative_path(&blob)?)?;
                let mut hash = blake3::Hasher::new();
                let bytes = io::copy(&mut input, &mut hash)?;
                (blob, bytes, hash.finalize().to_hex().to_string())
            }
            _ => return Err(invalid()),
        };
        total = total.checked_add(file.1).ok_or_else(invalid)?;
        files.push(file);
    }
    Ok((
        VersionIndexEntry {
            id: manifest.id,
            ts_ms: manifest.ts_ms,
            host: manifest.host,
            ops,
            preserved: expected.len() as u64,
            bytes: total,
        },
        files,
    ))
}
