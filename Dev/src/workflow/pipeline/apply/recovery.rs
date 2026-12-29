//! Read-only recovery inventory. Receipt labels are for display only. A
//! live size probe must match the current pair and both ledger IDs. Only
//! checkpoint adoption during Apply may validate or reuse staged bytes.

use crate::foundation::path::{RootRelativeDir, RootRelativePath};
use crate::fs::local_root::LocalRoot;
use crate::fs::vfs::{PartialStage, Vfs, VfsEntryKind};
use crate::model::plan::Side;
use std::io::{self, Read};

mod abandoned;
pub(crate) use abandoned::rejected_stages;

pub(super) const MAX_RECEIPT: u64 = 64 * 1024;
const PAGE: usize = 40;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Description {
    pub job: Option<String>,
    pub job_id: Option<String>,
    pub target_index: Option<usize>,
    pub destination: String,
    pub path: RootRelativePath,
    pub side: Side,
    pub local: bool,
    pub size: u64,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub version: u8,
    pub binding: [u8; 32],
    pub stage: PartialStage,
    pub confirmed: u64,
    pub digest: [u8; 32],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Description>,
}

pub(super) fn slot_key(
    source: &dyn Vfs,
    left: &str,
    target: &dyn Vfs,
    right: &str,
    side: &Side,
    path: &str,
) -> io::Result<blake3::Hash> {
    let bytes = serde_json::to_vec(&(
        "ssh-transfer-v1",
        source.identity(),
        left,
        target.identity(),
        right,
        side,
        path,
    ))?;
    Ok(blake3::hash(&bytes))
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid SSH checkpoint or private staging path",
    )
}

impl Record {
    pub(super) fn decode(key: &[u8; 32], bytes: &[u8]) -> io::Result<Record> {
        if bytes.len() < 32 || bytes.len() as u64 > MAX_RECEIPT {
            return Err(invalid());
        }
        let (checksum, body) = bytes.split_at(32);
        if blake3::keyed_hash(key, body).as_bytes() != checksum {
            return Err(invalid());
        }
        let record: Record = serde_json::from_slice(body).map_err(|_| invalid())?;
        if !matches!(record.version, 1 | 2)
            || (record.version == 1 && (record.description.is_some() || bytes.len() > 2048))
        {
            return Err(invalid());
        }
        Ok(record)
    }
}

pub(super) fn inspect(exec: &dyn Vfs, path: &str) -> io::Result<Option<u64>> {
    for (end, _) in path.match_indices('/') {
        match exec.stat(&path[..end])?.map(|entry| entry.kind) {
            Some(VfsEntryKind::Directory) => {}
            None => return Ok(None),
            _ => return Err(invalid()),
        }
    }
    match exec.stat(path)? {
        None => Ok(None),
        Some(meta) if meta.kind == VfsEntryKind::File => Ok(Some(meta.size)),
        _ => Err(invalid()),
    }
}

#[derive(Debug, Default, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
#[serde(rename_all = "snake_case")]
pub enum RecoveryStatus {
    Checkpoint,
    Rejected,
    Legacy,
    #[default]
    Unreadable,
}

#[derive(Debug, Default, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct RecoveryItem {
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) stage_missing: bool,
    pub receipt: String,
    pub status: RecoveryStatus,
    #[ts(type = "number")]
    pub updated_ms: u64,
    pub job: Option<String>,
    pub job_id: Option<String>,
    #[ts(type = "number | null")]
    pub target_index: Option<usize>,
    pub side: Option<Side>,
    pub destination: Option<String>,
    pub path: Option<String>,
    pub stage: Option<String>,
    #[ts(type = "number | null")]
    pub size: Option<u64>,
    #[ts(type = "number | null")]
    pub confirmed: Option<u64>,
    #[ts(type = "number | null")]
    pub staged_bytes: Option<u64>,
    pub note: Option<String>,
}

#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct RecoveryPage {
    #[ts(type = "number")]
    pub total: usize,
    pub items: Vec<RecoveryItem>,
}

pub(crate) struct Probe<'a> {
    pub source: &'a dyn Vfs,
    pub target: &'a dyn Vfs,
    pub left: String,
    pub right: String,
}

impl RecoveryItem {
    fn read(&mut self, root: &LocalRoot, probe: Option<&Probe<'_>>) -> io::Result<()> {
        let path = RootRelativePath::try_from(self.receipt.as_str()).map_err(|_| invalid())?;
        let key = self
            .receipt
            .strip_prefix("transfer-")
            .or_else(|| {
                self.receipt
                    .strip_prefix("rejected-")
                    .and_then(|s| s.split_once('-').map(|(key, _)| key))
            })
            .ok_or_else(invalid)?;
        let key = blake3::Hash::from_hex(key).map_err(|_| invalid())?;
        let file = root.open_read(&path)?;
        self.updated_ms = file
            .metadata()?
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let mut bytes = Vec::new();
        file.take(MAX_RECEIPT + 1).read_to_end(&mut bytes)?;
        let record = Record::decode(key.as_bytes(), &bytes)?;
        let rejected = self.receipt.starts_with("rejected-");
        let Some(label) = record.description else {
            self.status = if rejected {
                RecoveryStatus::Rejected
            } else {
                RecoveryStatus::Legacy
            };
            self.confirmed = Some(record.confirmed);
            return Ok(());
        };
        if record.confirmed > label.size
            || crate::foundation::names::is_internal_artifact_path(&label.path)
        {
            return Err(invalid());
        }
        let stage = record
            .stage
            .relative(label.path.as_str(), label.local)
            .map_err(|_| invalid())?;
        self.status = if rejected {
            RecoveryStatus::Rejected
        } else {
            RecoveryStatus::Checkpoint
        };
        self.size = Some(label.size);
        self.confirmed = Some(record.confirmed);
        self.job = label.job;
        self.job_id = label.job_id;
        self.target_index = label.target_index;
        self.destination = Some(label.destination);
        self.path = Some(label.path.as_str().to_owned());
        self.stage = Some(stage.as_str().to_owned());
        self.side = Some(label.side.clone());
        if let Some(probe) = probe {
            let root = match label.side {
                Side::Source => probe.source,
                Side::Target => probe.target,
            };
            let bound = slot_key(
                probe.source,
                &probe.left,
                probe.target,
                &probe.right,
                &label.side,
                label.path.as_str(),
            )?;
            if key != bound || label.local != root.local_root().is_some() {
                self.note = Some("Different folder pair. Size not checked.".into());
            } else {
                match inspect(root, stage.as_str()) {
                    Ok(Some(n)) => {
                        self.staged_bytes = Some(n);
                        if n > label.size || n < record.confirmed {
                            self.note = Some("Stage length disagrees with the checkpoint.".into());
                        }
                    }
                    Ok(None) => {
                        self.stage_missing = true;
                        self.note = Some("Stage missing. A new transfer starts from zero.".into())
                    }
                    Err(_) => self.note = Some("Unable to verify the staging path.".into()),
                }
            }
        }
        Ok(())
    }
}

fn open_store() -> io::Result<Option<LocalRoot>> {
    let folder = crate::foundation::dirs::data_dir().join("sftp-recovery");
    match LocalRoot::open(folder) {
        Ok(root) => Ok(Some(root)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn inventory(offset: usize, probe: Option<&Probe<'_>>) -> io::Result<RecoveryPage> {
    match open_store()? {
        Some(root) => page(&root, offset, probe),
        None => Ok(RecoveryPage {
            total: 0,
            items: vec![],
        }),
    }
}

/// Storage needs every receipt. Inspect one list once so changing page boundaries
/// cannot hide a live checkpoint or count the same one twice.
pub(crate) fn visit(probe: &Probe<'_>, inspect: impl FnMut(RecoveryItem)) -> io::Result<()> {
    if let Some(root) = open_store()? {
        visit_range(&root, 0, usize::MAX, Some(probe), inspect)?;
    }
    Ok(())
}

fn page(root: &LocalRoot, offset: usize, probe: Option<&Probe<'_>>) -> io::Result<RecoveryPage> {
    let mut items = Vec::new();
    let total = visit_range(root, offset, PAGE, probe, |row| items.push(row))?;
    Ok(RecoveryPage { total, items })
}

fn visit_range(
    root: &LocalRoot,
    offset: usize,
    limit: usize,
    probe: Option<&Probe<'_>>,
    mut inspect: impl FnMut(RecoveryItem),
) -> io::Result<usize> {
    let mut names = root.read_directory_names(&RootRelativeDir::try_from("").expect("root"))?;
    names.retain(|n| n.as_str().starts_with("transfer-") || n.as_str().starts_with("rejected-"));
    names.sort_unstable_by(|a, b| b.as_str().cmp(a.as_str()));
    let total = names.len();
    for name in names.into_iter().skip(offset).take(limit) {
        let mut row = RecoveryItem {
            receipt: name.as_str().to_owned(),
            ..Default::default()
        };
        if row.read(root, probe).is_err() {
            row.status = RecoveryStatus::Unreadable;
            row.note = Some(
                "The receipt is unreadable or changed during inspection. Refresh before taking action.".into()
            );
        }
        inspect(row);
    }
    Ok(total)
}

#[cfg(test)]
mod tests;
