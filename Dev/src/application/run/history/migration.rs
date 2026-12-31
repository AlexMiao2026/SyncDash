//! Locked, fail-closed migration from supported legacy indexes and summaries.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use crate::foundation::path::RootRelativePath;
use crate::fs::local_root::LocalRoot;

use super::codec::{
    invalid_data, legacy_kind, legacy_record_id, parse_current_record, parse_current_summary,
    validate_record, validate_run_identity, IndexReferences,
};
use super::model::{
    LegacyRunRecord, LogArtifactKind, RunArtifacts, RunJobBinding, RunRecord, RunSubject,
    RUN_RECORD_SCHEMA,
};
use super::paths::{
    artifact_relative_path, index_lock_relative_path, index_relative_path,
    legacy_index_relative_path, legacy_summary_relative_path, owned_legacy_detail,
    owned_run_directory, reveal_run_identifier, root_directory, schema_relative_path,
};
use super::storage::{existing_log_root, optional_file, read_optional_text};

fn registered_job_bindings() -> std::io::Result<HashMap<String, String>> {
    crate::job::load_all().map(|jobs| {
        jobs.into_iter()
            .filter(|(_, job)| job.targets.len() == 1)
            .map(|(name, job)| (name, job.job_id))
            .collect()
    })
}

pub(super) fn migrate_legacy_record(
    legacy: LegacyRunRecord,
    record_id: String,
    bindings: &HashMap<String, String>,
) -> std::io::Result<RunRecord> {
    let kind = legacy_kind(&legacy.kind)?;
    let binding = bindings
        .get(&legacy.job)
        .map_or(RunJobBinding::LegacyUnbound, |job_id| {
            RunJobBinding::Registered {
                job_id: job_id.clone(),
            }
        });
    let target_index = matches!(binding, RunJobBinding::Registered { .. }).then_some(0);
    let artifacts = match (legacy.run_id, legacy.detail, kind.is_compare()) {
        (Some(_), Some(_), _) => {
            return Err(invalid_data(
                "legacy run record names both a run directory and a flat detail file",
            ))
        }
        (Some(run_id), None, false) => RunArtifacts::Directory { run_id },
        (None, Some(file_name), false) => RunArtifacts::LegacyFile { file_name },
        (None, None, true) => RunArtifacts::SummaryOnly,
        (None, None, false) => RunArtifacts::Unavailable,
        (Some(_), None, true) | (None, Some(_), true) => {
            return Err(invalid_data(
                "legacy compare record unexpectedly names detail artifacts",
            ))
        }
    };
    let record = RunRecord {
        schema: RUN_RECORD_SCHEMA,
        record_id,
        ts_ms: legacy.ts_ms,
        subject: RunSubject {
            job_name: legacy.job,
            binding,
            target_index,
        },
        kind,
        done: legacy.done,
        skipped: legacy.skipped,
        errors: legacy.errors,
        bytes: legacy.bytes,
        elapsed_ms: legacy.elapsed_ms,
        cancelled: legacy.cancelled,
        artifacts,
        warnings: legacy.warnings,
        ops_found: legacy.ops_found,
        finished: legacy.finished,
    };
    validate_record(&record)?;
    Ok(record)
}

fn write_staged_text(
    root: &LocalRoot,
    relative: &RootRelativePath,
    text: &str,
    no_replace: bool,
) -> std::io::Result<()> {
    let mut staged = root.create_staged(relative)?;
    staged.write_all(text.as_bytes())?;
    staged.seal(true)?;
    if no_replace {
        staged.commit_noreplace()
    } else {
        staged.commit()
    }
}

fn ensure_immutable_backup(
    root: &LocalRoot,
    relative: &RootRelativePath,
    source: &str,
) -> std::io::Result<()> {
    match root.read_to_string(relative) {
        Ok(existing) if existing == source => Ok(()),
        Ok(_) => Err(invalid_data(format!(
            "migration backup '{relative}' does not match its source"
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match write_staged_text(root, relative, source, true) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let existing = root.read_to_string(relative)?;
                    if existing == source {
                        Ok(())
                    } else {
                        Err(invalid_data(format!(
                            "migration backup '{relative}' was concurrently published with different content"
                        )))
                    }
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}

enum SummaryMode {
    ValidateCurrent,
    ValidateBeforeMigration,
    Migrate,
}

fn check_summaries(
    root: &LocalRoot,
    indexed_records: &[RunRecord],
    bindings: &HashMap<String, String>,
    mode: SummaryMode,
) -> std::io::Result<()> {
    // Old writers reused a directory for runs within the same second. Keep all
    // index rows readable without assigning an arbitrary row's ID to the summary.
    let mut indexed_by_run_id = HashMap::new();
    for record in indexed_records {
        if let Some(name) = record.artifacts.run_id() {
            indexed_by_run_id
                .entry(name)
                .and_modify(|row| *row = None)
                .or_insert(Some(record));
        }
    }
    for entry in root.read_directory(&root_directory())?.entries {
        if !entry.metadata.is_dir() || reveal_run_identifier(entry.name.as_str()).is_err() {
            continue;
        }
        let summary_path = artifact_relative_path(&entry.name, LogArtifactKind::Summary);
        let Some(raw) = read_optional_text(root, &summary_path)? else {
            continue;
        };
        let indexed = indexed_by_run_id
            .get(entry.name.as_str())
            .copied()
            .flatten();
        let Ok(legacy) = serde_json::from_str::<LegacyRunRecord>(&raw) else {
            let current = parse_current_summary(&raw, &entry.name)?;
            owned_run_directory(&current)?;
            if let Some(indexed) = indexed {
                validate_run_identity(indexed, &current)?;
            }
            continue;
        };
        if matches!(mode, SummaryMode::ValidateCurrent) {
            return Err(invalid_data(format!(
                "legacy summary in '{}' has a current schema marker",
                entry.name
            )));
        }
        if legacy.run_id.as_deref() != Some(entry.name.as_str()) {
            return Err(invalid_data(format!(
                "legacy summary in '{}' does not identify its directory",
                entry.name
            )));
        }
        let record_id = indexed.map_or_else(
            || legacy_record_id(&raw, entry.name.as_str()),
            |record| record.record_id.clone(),
        );
        let migrated = migrate_legacy_record(legacy, record_id, bindings)?;
        owned_run_directory(&migrated)?;
        if let Some(indexed) = indexed {
            validate_run_identity(indexed, &migrated)?;
        }
        if matches!(mode, SummaryMode::Migrate) {
            ensure_immutable_backup(root, &legacy_summary_relative_path(&entry.name), &raw)?;
            let current = serde_json::to_string_pretty(&migrated)?;
            write_staged_text(root, &summary_path, &current, false)?;
        }
    }
    Ok(())
}

fn has_current_schema(root: &LocalRoot) -> std::io::Result<bool> {
    match read_optional_text(root, &schema_relative_path())? {
        Some(schema) if schema == format!("{RUN_RECORD_SCHEMA}\n") => Ok(true),
        Some(schema) => Err(invalid_data(format!(
            "run schema marker contains unsupported value {:?}",
            schema.trim_end()
        ))),
        None => Ok(false),
    }
}

/// Check a settings destination without creating a directory, lock, marker or backup.
pub fn validate_log_dir(path: &Path) -> std::io::Result<()> {
    let Some(root) = existing_log_root(path)? else {
        return Ok(());
    };
    let lock = optional_file(&root, &index_lock_relative_path())?;
    if let Some(lock) = &lock {
        lock.try_lock_shared().map_err(std::io::Error::from)?;
    }
    validate_log_root(&root)
}

pub(super) fn validate_log_root(root: &LocalRoot) -> std::io::Result<()> {
    let current = has_current_schema(root)?;
    let text = read_optional_text(root, &index_relative_path())?.unwrap_or_default();
    let bindings = HashMap::new();
    let (records, legacy) = decode_index(&text, &bindings)?;
    if current && legacy {
        return Err(invalid_data("legacy run index has a current schema marker"));
    }
    let mut references = IndexReferences::default();
    for record in &records {
        references.insert(record)?;
        match &record.artifacts {
            RunArtifacts::Directory { .. } => {
                owned_run_directory(record)?;
            }
            RunArtifacts::LegacyFile { file_name } => {
                owned_legacy_detail(record, file_name)?;
            }
            RunArtifacts::SummaryOnly | RunArtifacts::Unavailable => {}
        }
    }
    let mode = if current {
        SummaryMode::ValidateCurrent
    } else {
        SummaryMode::ValidateBeforeMigration
    };
    check_summaries(root, &records, &bindings, mode)
}

pub(super) fn ensure_current_schema_locked(root: &LocalRoot) -> std::io::Result<()> {
    if has_current_schema(root)? {
        return Ok(());
    }
    let bindings = registered_job_bindings()?;
    migrate_current_schema_locked(root, &bindings)
}

fn decode_index(
    index_text: &str,
    bindings: &HashMap<String, String>,
) -> std::io::Result<(Vec<RunRecord>, bool)> {
    let mut records = Vec::new();
    let mut legacy_index = None;
    for (line_index, line) in index_text.lines().enumerate() {
        let raw = line.trim();
        if raw.is_empty() {
            continue;
        }
        let legacy = serde_json::from_str::<LegacyRunRecord>(raw);
        if *legacy_index.get_or_insert(legacy.is_ok()) != legacy.is_ok() {
            return Err(invalid_data(
                "run index mixes current and legacy records; refusing an ambiguous migration",
            ));
        }
        let record = match legacy {
            Ok(legacy) => migrate_legacy_record(
                legacy,
                legacy_record_id(raw, &line_index.to_string()),
                bindings,
            )?,
            Err(_) => parse_current_record(raw, &format!("run index line {}", line_index + 1))?,
        };
        records.push(record);
    }
    Ok((records, legacy_index == Some(true)))
}

pub(super) fn migrate_current_schema_locked(
    root: &LocalRoot,
    bindings: &HashMap<String, String>,
) -> std::io::Result<()> {
    let Some(index_text) = read_optional_text(root, &index_relative_path())? else {
        check_summaries(root, &[], bindings, SummaryMode::Migrate)?;
        return write_staged_text(
            root,
            &schema_relative_path(),
            &format!("{RUN_RECORD_SCHEMA}\n"),
            true,
        );
    };
    let (records, legacy_index) = decode_index(&index_text, bindings)?;
    if legacy_index {
        ensure_immutable_backup(root, &legacy_index_relative_path(), &index_text)?;
    }
    check_summaries(root, &records, bindings, SummaryMode::Migrate)?;
    if legacy_index {
        let mut migrated_index = String::new();
        for record in &records {
            migrated_index.push_str(&serde_json::to_string(record)?);
            migrated_index.push('\n');
        }
        write_staged_text(root, &index_relative_path(), &migrated_index, false)?;
    }
    write_staged_text(
        root,
        &schema_relative_path(),
        &format!("{RUN_RECORD_SCHEMA}\n"),
        true,
    )
}

pub(super) fn with_index_lock<T>(
    root: &LocalRoot,
    operation: impl FnOnce(&LocalRoot) -> std::io::Result<T>,
) -> std::io::Result<T> {
    let lock = root.open_lock_file(&index_lock_relative_path())?;
    lock.lock()?;
    ensure_current_schema_locked(root)?;
    operation(root)
}
