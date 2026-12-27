//! Explicit, read-only inventory. An approval can only repair a proven split
//! or compact the exact shared history reviewed for this job. An unrecognized
//! temporary file can belong to a different device and is never a cleanup target.
pub use super::archive::shared::retention::HistoryStorage;
use super::archive::shared::Pair;
use crate::foundation::names::{APP_DIR, TEMP_PREFIX, VERSION_STORE_DIR};
use crate::fs::vfs::{Vfs, VfsEntryKind};
use crate::job::SingleTargetJob;
use crate::model::plan::Side;
use crate::pipeline::{apply::recovery, guard};
use std::collections::BTreeSet;
use std::io;

#[derive(Debug, Default, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct FolderUsage {
    #[ts(type = "number")]
    pub history_bytes: u64,
    #[ts(type = "number")]
    pub trash_bytes: u64,
    #[ts(type = "number")]
    pub version_bytes: u64,
    #[ts(type = "number")]
    pub stage_bytes: u64,
    #[ts(type = "number")]
    pub stage_count: usize,
    #[ts(type = "number")]
    pub unmatched_stages: usize,
    pub unmatched_examples: Vec<String>,
}

#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct StorageReport {
    pub source: FolderUsage,
    pub target: FolderUsage,
    pub history: HistoryStorage,
    #[ts(type = "number")]
    pub local_trash_bytes: u64,
    #[ts(type = "number")]
    pub missing_stages: usize,
    pub missing_examples: Vec<String>,
}

fn add(sum: &mut u64, size: u64) -> io::Result<()> {
    *sum = sum
        .checked_add(size)
        .filter(|v| *v <= 9_007_199_254_740_991)
        .ok_or_else(|| io::Error::other("Storage size exceeds the display limit"))?;
    Ok(())
}

fn usage(root: &dyn Vfs, known: &BTreeSet<String>) -> io::Result<FolderUsage> {
    #[derive(Clone, Copy)]
    enum Category {
        Files,
        History,
        Trash,
        Versions,
    }
    let mut result = FolderUsage::default();
    let mut queue = vec![(String::new(), Category::Files)];
    while let Some((folder, kind)) = queue.pop() {
        for entry in root.read_dir(&folder)? {
            let name = entry.name.as_str();
            let path = if folder.is_empty() {
                name.to_owned()
            } else {
                format!("{folder}/{name}")
            };
            if entry.meta.kind == VfsEntryKind::Directory {
                let child = if folder == APP_DIR && name == "trash" {
                    Category::Trash
                } else if folder == APP_DIR && name == "restore" {
                    Category::Versions
                } else if folder == APP_DIR
                    && (name.starts_with("shared-v1-") || name.starts_with("prepare-v1-"))
                {
                    Category::History
                } else if folder == APP_DIR {
                    continue;
                } else if folder.is_empty() && name == VERSION_STORE_DIR {
                    Category::Versions
                } else {
                    kind
                };
                if queue.len() > 1_000_000 || path.len() > 32768 {
                    return Err(io::Error::other(
                        "Storage inventory exceeds traversal limits",
                    ));
                }
                queue.push((path, child));
            } else if entry.meta.kind == VfsEntryKind::File {
                let size = entry.meta.size;
                if name.starts_with(TEMP_PREFIX)
                    && !matches!(kind, Category::Trash | Category::Versions)
                {
                    result.stage_count += 1;
                    add(&mut result.stage_bytes, size)?;
                    if !known.contains(&path) {
                        result.unmatched_stages += 1;
                        if result.unmatched_examples.len() < 5 {
                            result.unmatched_examples.push(path);
                        }
                    }
                    continue;
                }
                match kind {
                    Category::History => add(&mut result.history_bytes, size)?,
                    Category::Trash => add(&mut result.trash_bytes, size)?,
                    Category::Versions => add(&mut result.version_bytes, size)?,
                    Category::Files => {}
                }
            }
        }
    }
    Ok(result)
}

fn local_trash_bytes() -> io::Result<u64> {
    let dir = crate::store::trash::trash_root();
    if !dir.try_exists()? {
        return Ok(0);
    }
    let mut bytes = 0;
    for item in walkdir::WalkDir::new(dir)
        .follow_root_links(false)
        .follow_links(false)
    {
        let item = item?;
        if item.file_type().is_file() {
            add(&mut bytes, item.metadata()?.len())?;
        }
    }
    Ok(bytes)
}

fn with_pair<T>(
    job: &SingleTargetJob,
    op: impl FnOnce(Pair<'_>) -> io::Result<T>,
) -> io::Result<T> {
    if super::is_peer_target(job) {
        return Err(io::Error::other(
            "Storage inspection requires two directly accessible folders",
        ));
    }
    let config = job.configuration();
    config.validate().map_err(io::Error::other)?;
    let source = super::roots::resolve_root(&config.source)?;
    let target = super::roots::resolve_root(job.target())?;
    super::roots::check_resolved_pair(source.as_ref(), target.as_ref())?;
    let mut verdict = guard::Verdict::default();
    guard::roots::check_root_vfs("source", &source, config.require_marker, &mut verdict);
    guard::roots::check_root_vfs("target", &target, config.require_marker, &mut verdict);
    super::fail_on_root_blockers(&verdict, &crate::obs::progress::RunCtx::null(), None)?;
    op(Pair {
        job: config,
        source: &source,
        target: &target,
    })
}

pub fn inspect(job: &SingleTargetJob, keep: usize) -> io::Result<StorageReport> {
    with_pair(job, |pair| report(pair, keep))
}

fn report(pair: Pair<'_>, keep: usize) -> io::Result<StorageReport> {
    let mut known = [BTreeSet::new(), BTreeSet::new()];
    let mut missing_stages = 0;
    let mut missing_examples = Vec::new();
    if let (Some(left), Some(right)) = (
        crate::fs::lock::ledger_id(pair.source)?,
        crate::fs::lock::ledger_id(pair.target)?,
    ) {
        let probe = recovery::Probe {
            source: pair.source.as_ref(),
            target: pair.target.as_ref(),
            left,
            right,
        };
        recovery::visit(&probe, |item| {
            if item.stage_missing {
                missing_stages += 1;
                if missing_examples.len() < 5 {
                    missing_examples.push(item.path.unwrap_or(item.receipt));
                }
            } else if let (Some(stage), Some(side), Some(_)) =
                (item.stage, item.side, item.staged_bytes)
            {
                known[usize::from(side == Side::Target)].insert(stage);
            }
        })?;
    }
    Ok(StorageReport {
        source: usage(pair.source.as_ref(), &known[0])?,
        target: usage(pair.target.as_ref(), &known[1])?,
        history: pair.storage(keep)?,
        local_trash_bytes: local_trash_bytes()?,
        missing_stages,
        missing_examples,
    })
}

pub fn apply(job: &SingleTargetJob, keep: usize, approval: &str) -> io::Result<()> {
    with_pair(job, |pair| {
        for (side, root) in [(Side::Source, pair.source), (Side::Target, pair.target)] {
            if let Some(reason) = guard::roots::write_blocker(side, root.as_ref(), &[], true, true)
            {
                return Err(io::Error::other(reason));
            }
        }
        pair.maintain(keep, approval)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::vfs::memory::MemVfs;

    #[test]
    fn reports_unmatched_stages_and_preservation_stores_without_touching_them() {
        let root = MemVfs::new("storage-test");
        let known = format!("nested/{TEMP_PREFIX}known");
        let entries = [
            (known.clone(), 3),
            (format!("other/{TEMP_PREFIX}known"), 7),
            (format!("{APP_DIR}/shared-v1-test/snapshot"), 11),
            (format!("{APP_DIR}/prepare-v1-test/witness"), 17),
            (
                format!("{APP_DIR}/shared-v1-test/{TEMP_PREFIX}abandoned"),
                23,
            ),
            (format!("{APP_DIR}/trash/1/{TEMP_PREFIX}old"), 13),
            (format!("{APP_DIR}/restore/copy"), 2),
            (format!("{VERSION_STORE_DIR}/first"), 5),
            ("ignored.bin".into(), 120),
        ];
        for (path, size) in &entries {
            root.seed_file(path, *size, 1);
        }
        let measured = usage(&root, &[known].into()).unwrap();
        assert_eq!(measured.stage_count, 3);
        assert_eq!(measured.unmatched_stages, 2);
        assert_eq!(measured.unmatched_examples.len(), 2);
        assert_eq!(measured.stage_bytes, 33);
        assert_eq!(measured.trash_bytes, 13);
        assert_eq!(measured.history_bytes, 28);
        assert_eq!(measured.version_bytes, 7);
        for (path, size) in entries {
            assert_eq!(root.stat(&path).unwrap().unwrap().size, size as u64);
        }
    }

    #[test]
    fn stage_examples_are_bounded_and_unsafe_display_totals_are_rejected() {
        let root = MemVfs::new("storage-stage");
        for i in 0..21 {
            root.seed_file(&format!("{TEMP_PREFIX}{i}"), 0, 5);
        }
        let measured = usage(&root, &BTreeSet::new()).unwrap();
        assert_eq!(measured.unmatched_stages, 21);
        assert_eq!(measured.unmatched_examples.len(), 5);
        let mut total = 9_007_199_254_740_991;
        assert!(add(&mut total, 1).is_err());
        assert!(add(&mut total, u64::MAX).is_err());
    }
}
