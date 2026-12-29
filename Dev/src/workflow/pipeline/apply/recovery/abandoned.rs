//! Only a rejected slot with a fully confirmed prefix can retire its stage.
//! A broken receipt, an active transfer or an unconfirmed tail protects it.
use super::{inspect, open_store, slot_key, Probe, Record, MAX_RECEIPT};
use crate::foundation::{
    path::{RootRelativeDir, RootRelativePath},
    token::{is_lower_hex, TOKEN_HEX_LEN},
};
use crate::model::plan::Side;
use std::io::{self, Read};

pub(crate) struct RejectedStage {
    pub receipt: RootRelativePath,
    pub receipt_digest: String,
    pub receipt_size: u64,
    pub modified: u64,
    pub side: Side,
    pub path: RootRelativePath,
    pub size: u64,
    pub digest: String,
}

pub(crate) fn rejected_stages(probe: &Probe<'_>, job_id: &str) -> io::Result<Vec<RejectedStage>> {
    let Some(root) = open_store()? else {
        return Ok(Vec::new());
    };
    read(&root, probe, job_id)
}

pub(super) fn read(
    root: &super::LocalRoot,
    probe: &Probe<'_>,
    job_id: &str,
) -> io::Result<Vec<RejectedStage>> {
    let mut found = Vec::new();
    let mut names = root.read_directory_names(&RootRelativeDir::try_from("").expect("root"))?;
    names.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
    for name in &names {
        let Some((hex, nonce)) = name
            .as_str()
            .strip_prefix("rejected-")
            .and_then(|s| s.split_once('-'))
        else {
            continue;
        };
        if !is_lower_hex(hex, 64) || !is_lower_hex(nonce, TOKEN_HEX_LEN) {
            continue;
        }
        let live = format!("transfer-{hex}");
        if names.binary_search_by(|n| n.as_str().cmp(&live)).is_ok() {
            continue;
        }
        let Ok(key) = blake3::Hash::from_hex(hex) else {
            continue;
        };
        let receipt = RootRelativePath::try_from(name.as_str()).map_err(io::Error::other)?;
        let Ok(file) = root.open_read(&receipt) else {
            continue;
        };
        let modified = file
            .metadata()?
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let mut bytes = Vec::new();
        file.take(MAX_RECEIPT + 1).read_to_end(&mut bytes)?;
        let Ok(record) = Record::decode(key.as_bytes(), &bytes) else {
            continue;
        };
        let Some(label) = record.description else {
            continue;
        };
        let destination = match label.side {
            Side::Source => probe.source,
            Side::Target => probe.target,
        };
        if label.job_id.as_deref() != Some(job_id)
            || label.local != destination.local_root().is_some()
            || record.confirmed > label.size
            || crate::foundation::names::is_internal_artifact_path(&label.path)
            || key
                != slot_key(
                    probe.source,
                    &probe.left,
                    probe.target,
                    &probe.right,
                    &label.side,
                    label.path.as_str(),
                )?
        {
            continue;
        }
        let Ok(path) = record.stage.relative(label.path.as_str(), label.local) else {
            continue;
        };
        if inspect(destination, path.as_str())? != Some(record.confirmed) {
            continue;
        }
        if let Some(local) = destination.local_root() {
            if !local.matches_partial(&path, record.stage.local_identity()?)? {
                continue;
            }
        }
        let Some(meta) = destination.stat(path.as_str())? else {
            continue;
        };
        found.push(RejectedStage {
            receipt,
            receipt_digest: blake3::hash(&bytes).to_hex().to_string(),
            receipt_size: bytes.len() as u64,
            modified: modified.max(meta.mtime_ms.max(0) as u64),
            side: label.side,
            path,
            size: record.confirmed,
            digest: blake3::Hash::from(record.digest).to_hex().to_string(),
        });
    }
    Ok(found)
}
