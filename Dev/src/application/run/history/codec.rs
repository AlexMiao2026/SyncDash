//! Strict current-schema parsing and legacy value decoding.

use std::collections::HashSet;

use crate::foundation::path::EntryName;
use crate::foundation::text::fold;
use crate::foundation::token::{hex_lower, is_lower_hex, TOKEN_BYTES, TOKEN_HEX_LEN};
use crate::model::plan::{Action, Side};

use super::model::{RunArtifacts, RunJobBinding, RunKind, RunRecord, RUN_RECORD_SCHEMA};
use super::paths::run_identifier;

pub(super) fn invalid_data(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.into())
}

pub(super) fn validate_hex_identity(value: &str, label: &str) -> std::io::Result<()> {
    if is_lower_hex(value, TOKEN_HEX_LEN) {
        Ok(())
    } else {
        Err(invalid_data(format!(
            "{label} must be {TOKEN_HEX_LEN} lowercase hexadecimal characters"
        )))
    }
}

pub(super) fn validate_record(record: &RunRecord) -> std::io::Result<()> {
    if record.schema != RUN_RECORD_SCHEMA {
        return Err(invalid_data(format!(
            "run record schema v{} is not supported (expected v{RUN_RECORD_SCHEMA})",
            record.schema
        )));
    }
    validate_hex_identity(&record.record_id, "record_id")?;
    if record.subject.job_name.trim().is_empty() {
        return Err(invalid_data("run record job_name cannot be empty"));
    }
    if let RunJobBinding::Registered { job_id } = &record.subject.binding {
        validate_hex_identity(job_id, "registered run job_id")?;
        if record.subject.target_index.is_none() {
            return Err(invalid_data(
                "a registered run record must identify its target index",
            ));
        }
    }
    match &record.artifacts {
        RunArtifacts::Directory { run_id } => {
            run_identifier(run_id).map_err(invalid_data)?;
        }
        RunArtifacts::LegacyFile { file_name } => {
            EntryName::try_from(file_name.as_str()).map_err(|error| {
                invalid_data(format!("invalid legacy run artifact name: {error}"))
            })?;
        }
        RunArtifacts::SummaryOnly | RunArtifacts::Unavailable => {}
    }
    if record.kind.is_compare() {
        if record.ops_found.is_none()
            || !record.finished
            || !matches!(record.artifacts, RunArtifacts::SummaryOnly)
        {
            return Err(invalid_data(
                "compare records must be finished summary-only records with ops_found",
            ));
        }
    } else {
        if record.ops_found.is_some()
            || matches!(record.artifacts, RunArtifacts::SummaryOnly)
            || (!record.finished && !matches!(record.artifacts, RunArtifacts::Directory { .. }))
        {
            return Err(invalid_data(
                "apply records must not carry compare counts, and interrupted applies require a run directory",
            ));
        }
    }
    Ok(())
}

pub(super) fn parse_current_record(raw: &str, context: &str) -> std::io::Result<RunRecord> {
    let record = serde_json::from_str::<RunRecord>(raw)
        .map_err(|error| invalid_data(format!("invalid {context}: {error}")))?;
    validate_record(&record)
        .map_err(|error| invalid_data(format!("invalid {context}: {error}")))?;
    Ok(record)
}

pub(super) fn current_index_lines(
    text: &str,
) -> impl Iterator<Item = std::io::Result<(&str, RunRecord)>> {
    text.lines().enumerate().filter_map(|(i, line)| {
        let raw = line.trim();
        if raw.is_empty() {
            return None;
        }
        Some(
            parse_current_record(raw, &format!("run index line {}", i + 1))
                .map(|record| (raw, record)),
        )
    })
}

pub(super) fn parse_current_summary(
    raw: &str,
    directory: &EntryName,
) -> std::io::Result<RunRecord> {
    let record = parse_current_record(raw, &format!("run summary in directory '{directory}'"))?;
    if record.artifacts.run_id() != Some(directory.as_str()) {
        return Err(invalid_data(format!(
            "run summary in '{directory}' names a different artifact directory"
        )));
    }
    Ok(record)
}

pub(super) fn validate_run_identity(
    indexed: &RunRecord,
    summary: &RunRecord,
) -> std::io::Result<()> {
    // A finished index row may still have its original pending summary.
    if indexed.record_id != summary.record_id
        || indexed.artifacts != summary.artifacts
        || indexed.ts_ms != summary.ts_ms
        || indexed.subject != summary.subject
        || indexed.kind != summary.kind
    {
        return Err(invalid_data(format!(
            "run summary does not match index record '{}'",
            indexed.record_id
        )));
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct IndexReferences {
    pub(super) records: HashSet<String>,
    artifacts: HashSet<String>,
}

impl IndexReferences {
    pub(super) fn insert(&mut self, record: &RunRecord) -> std::io::Result<()> {
        if !self.records.insert(record.record_id.clone()) {
            return Err(invalid_data(format!(
                "duplicate run identity '{}'",
                record.record_id
            )));
        }
        let name = match &record.artifacts {
            RunArtifacts::Directory { run_id } => run_id,
            RunArtifacts::LegacyFile { file_name } => file_name,
            RunArtifacts::SummaryOnly | RunArtifacts::Unavailable => return Ok(()),
        };
        // A case-insensitive log volume can resolve distinct spellings to one artifact.
        if !self.artifacts.insert(fold(name)) {
            return Err(invalid_data(format!(
                "multiple records reference run detail '{name}'"
            )));
        }
        Ok(())
    }

    pub(super) fn references(&self, name: &EntryName) -> bool {
        self.artifacts.contains(&fold(name.as_str()))
    }
}

pub(super) fn legacy_record_id(raw: &str, discriminator: &str) -> String {
    let mut digest = blake3::Hasher::new();
    digest.update(b"syncdash-run-record-v2-legacy\0");
    digest.update(discriminator.as_bytes());
    digest.update(b"\0");
    digest.update(raw.as_bytes());
    hex_lower(&digest.finalize().as_bytes()[..TOKEN_BYTES])
}

pub(super) fn legacy_kind(kind: &str) -> std::io::Result<RunKind> {
    match kind {
        "apply" => Ok(RunKind::Apply),
        "remote-apply" => Ok(RunKind::PeerApply),
        "compare" => Ok(RunKind::Compare),
        "remote-compare" => Ok(RunKind::PeerCompare),
        _ => Err(invalid_data(format!(
            "legacy run kind '{kind}' is not recognized"
        ))),
    }
}

// The flat writer predates plan predecessors. Its error events stored free-form strings.
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum LegacyDetail {
    Op {
        #[serde(rename = "side")]
        _side: Side,
        #[serde(rename = "action")]
        _action: Action,
        #[serde(rename = "path")]
        _path: String,
        #[serde(rename = "reason")]
        _reason: String,
        #[serde(rename = "from")]
        _from: Option<String>,
        #[serde(rename = "size")]
        _size: Option<u64>,
        #[serde(rename = "mtime_ms")]
        _mtime_ms: Option<i64>,
        #[serde(rename = "hash")]
        _hash: Option<String>,
        #[serde(rename = "link")]
        _link: Option<String>,
        #[serde(rename = "mode")]
        _mode: Option<u32>,
    },
    Err {
        #[serde(rename = "path")]
        _path: String,
        #[serde(rename = "action")]
        _action: String,
        #[serde(rename = "side")]
        _side: String,
        #[serde(rename = "message")]
        _message: String,
    },
}
