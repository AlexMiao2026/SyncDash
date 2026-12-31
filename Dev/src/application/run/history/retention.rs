//! Two-axis retention and conservative orphan cleanup.

use std::io::{self, Write};
use std::path::Path;

use crate::foundation::names::RUNLOG_LEGACY_SUMMARY_FILE;
use crate::foundation::path::{EntryName, RootRelativeDir};
use crate::fs::local_root::LocalRoot;

use super::codec::{current_index_lines, invalid_data, validate_run_identity, IndexReferences};
use super::migration::with_index_lock;
use super::model::{LogArtifactKind, RunArtifacts, RunRecord};
use super::paths::{
    artifact_relative_path, index_relative_path, legacy_detail_relative_path, owned_legacy_detail,
    owned_run_directory, reveal_run_identifier, root_directory,
};
use super::storage::{
    existing_log_root, optional_file, read_optional_text, verify_legacy_stream, RunDirectory,
};

impl RunDirectory {
    fn remove(self, root: &LocalRoot, name: &EntryName) -> io::Result<()> {
        let mut files = Vec::new();
        let mut backup = false;
        for entry in self.entries {
            if entry.name.as_str() == RUNLOG_LEGACY_SUMMARY_FILE {
                backup = true;
                continue;
            }
            let kind = LogArtifactKind::from_file_name(entry.name.as_str())
                .expect("run_directory_files validated the artifact");
            if kind != LogArtifactKind::Summary {
                let path = artifact_relative_path(name, kind);
                let file = root.open_read(&path)?;
                files.push((path, file));
            }
        }
        // Keep the summary until the end. Never recurse into late arrivals or migration backups.
        if !root.same_open_file(&self.summary_path, &self.summary)? {
            return Err(invalid_data(format!("run summary changed in '{name}'")));
        }
        for (path, file) in files {
            root.remove_open_file(&path, &file)?;
        }
        root.remove_open_file(&self.summary_path, &self.summary)?;
        drop(self.summary);
        if !backup {
            let directory = RootRelativeDir::try_from(name.as_str())
                .expect("a run identifier is a valid relative directory");
            root.remove_directory(&directory)?;
        }
        Ok(())
    }
}

fn drop_detail(record: &RunRecord, root: &LocalRoot) -> io::Result<()> {
    match &record.artifacts {
        RunArtifacts::Directory { .. } => {
            let name = owned_run_directory(record)?;
            let Some(directory) = RunDirectory::inspect(root, &name)? else {
                return Ok(());
            };
            validate_run_identity(record, &directory.record)?;
            if !directory.record.finished {
                return Err(invalid_data("run summary is unfinished"));
            }
            directory.remove(root, &name)
        }
        RunArtifacts::LegacyFile { file_name } => {
            let detail = owned_legacy_detail(record, file_name)?;
            let path = legacy_detail_relative_path(&detail);
            let Some(file) = optional_file(root, &path)? else {
                return Ok(());
            };
            verify_legacy_stream(&file)?;
            root.remove_open_file(&path, &file)
        }
        RunArtifacts::SummaryOnly | RunArtifacts::Unavailable => Ok(()),
    }
}

/// Return the number of runs pruned by age in days and total size in MB. Zero disables the
/// corresponding limit.
pub fn prune(keep_days: u64, max_total_mb: u64) -> std::io::Result<u64> {
    prune_log_dir(&super::paths::logs_dir(), keep_days, max_total_mb)
}

/// Apply the limits to the chosen log root without resolving settings again.
pub fn prune_log_dir(path: &Path, keep_days: u64, max_total_mb: u64) -> io::Result<u64> {
    let Some(root) = existing_log_root(path)? else {
        return Ok(0);
    };
    with_index_lock(&root, |root| prune_at(root, keep_days, max_total_mb))
}

pub(super) fn prune_at(
    root: &LocalRoot,
    keep_days: u64,
    max_total_mb: u64,
) -> std::io::Result<u64> {
    let text = read_optional_text(root, &index_relative_path())?.unwrap_or_default();
    let retention_ms = keep_days.saturating_mul(24 * 60 * 60 * 1_000);
    let cutoff = (crate::foundation::time::now_ms() as i64)
        .saturating_sub(retention_ms.min(i64::MAX as u64) as i64);

    struct RetentionEntry<'a> {
        record: RunRecord,
        raw: &'a str,
        bytes: u64,
        drop: bool,
    }

    let mut references = IndexReferences::default();
    let mut entries = Vec::new();
    for row in current_index_lines(&text) {
        let (raw, record) = row?;
        references.insert(&record)?;
        let drop = keep_days > 0 && record.ts_ms < cutoff;
        entries.push(RetentionEntry {
            record,
            raw,
            bytes: 0,
            drop,
        });
    }

    for entry in &mut entries {
        if entry.drop || max_total_mb > 0 {
            match record_detail_size(root, &entry.record, !entry.drop)? {
                Some(bytes) if entry.record.finished => entry.bytes = bytes,
                _ => entry.drop = false,
            }
        }
    }

    if max_total_mb > 0 {
        let cap = max_total_mb.checked_mul(1024 * 1024).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "log size cap is too large",
            )
        })?;
        let mut total = entries
            .iter()
            .filter(|entry| !entry.drop)
            .try_fold(0u64, |total, entry| total.checked_add(entry.bytes))
            .ok_or_else(|| std::io::Error::other("run-log size total overflowed"))?;
        for entry in &mut entries {
            if total <= cap {
                break;
            }
            if !entry.drop && entry.bytes > 0 {
                entry.drop = true;
                total = total.saturating_sub(entry.bytes);
            }
        }
    }

    let mut dropped = 0;
    for entry in &mut entries {
        if entry.drop {
            match drop_detail(&entry.record, root) {
                Ok(()) => dropped += 1,
                Err(error) => {
                    entry.drop = false;
                    crate::log_warn!(
                        "runlog",
                        "Retaining run {}: {error}",
                        entry.record.record_id
                    );
                }
            }
        }
    }

    if dropped > 0 {
        let mut staged = root.create_staged(&index_relative_path())?;
        {
            let mut writer = io::BufWriter::new(&mut staged);
            for entry in entries.iter().filter(|entry| !entry.drop) {
                writeln!(writer, "{}", entry.raw)?;
            }
            writer.flush()?;
        }
        staged.seal(true)?;
        staged.commit()?;
    }

    if keep_days > 0 {
        sweep_orphans(root, &references, cutoff)?;
    }
    Ok(dropped)
}

fn record_detail_size(
    root: &LocalRoot,
    record: &RunRecord,
    counts_toward_cap: bool,
) -> io::Result<Option<u64>> {
    match &record.artifacts {
        RunArtifacts::Directory { .. } => {
            let name = owned_run_directory(record)?;
            let Some(directory) = RunDirectory::inspect(root, &name)? else {
                return Ok(Some(0));
            };
            validate_run_identity(record, &directory.record)?;
            if !directory.record.finished {
                return Ok(None);
            }
            directory
                .entries
                .iter()
                .filter(|entry| entry.name.as_str() != RUNLOG_LEGACY_SUMMARY_FILE)
                .try_fold(0u64, |bytes, entry| {
                    bytes
                        .checked_add(entry.metadata.len())
                        .ok_or_else(|| io::Error::other("run-log detail size overflowed"))
                })
                .map(Some)
        }
        RunArtifacts::LegacyFile { file_name } => {
            let detail = owned_legacy_detail(record, file_name)?;
            let path = legacy_detail_relative_path(&detail);
            let Some(file) = optional_file(root, &path)? else {
                return Ok(Some(0));
            };
            // An unowned stream must never displace older history under the size cap.
            if counts_toward_cap {
                return verify_legacy_stream(&file).map(Some);
            }
            Ok(Some(0))
        }
        RunArtifacts::SummaryOnly | RunArtifacts::Unavailable => Ok(Some(0)),
    }
}

pub(super) fn sweep_orphans(
    root: &LocalRoot,
    indexed: &IndexReferences,
    cutoff: i64,
) -> io::Result<()> {
    for entry in root.read_directory(&root_directory())?.entries {
        if !entry.metadata.is_dir()
            || entry.metadata.is_symlink()
            || indexed.references(&entry.name)
            || reveal_run_identifier(entry.name.as_str()).is_err()
        {
            continue;
        }
        let modified = entry.metadata.modified()?.into_std();
        let old_enough = modified
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| (duration.as_millis() as i64) < cutoff)
            .unwrap_or(false);
        if !old_enough {
            continue;
        }
        let directory = match RunDirectory::inspect(root, &entry.name) {
            Ok(Some(directory)) => directory,
            Ok(None) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                crate::log_warn!("runlog", "Retaining directory '{}': {error}", entry.name);
                continue;
            }
        };
        if !directory.record.finished
            || directory.record.ts_ms >= cutoff
            || indexed.records.contains(&directory.record.record_id)
        {
            continue;
        }
        directory.remove(root, &entry.name)?;
    }
    Ok(())
}
