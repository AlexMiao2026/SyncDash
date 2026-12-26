//! Canonical streaming JSONL codec for immutable Compare artifacts.

use std::io::{BufRead, BufReader, BufWriter, Write};

use serde::{Deserialize, Serialize};
use syncdash::foundation::path::RootRelativePath;
use syncdash::fs::local_root::LocalRoot;
use syncdash::model::table::TableArtifact;
use syncdash::pipeline::compare::evidence::IdenticalIndex;

use super::super::model::result::{CompareResultArtifact, RetainedPlan};
use super::artifact_validation::{validate_compare_result, validate_digest};
use super::error::invalid_data;
use super::integrity::require_schema;
use super::io::serialize_json;
use super::schema::{
    OperationRecord, OperationRecordRef, ResultFooter, ResultManifest, SnapshotEntryRecord,
    SnapshotEntryRecordRef,
};
use super::{RESULT_CHECKSUM_DOMAIN, STORE_SCHEMA};

const ARTIFACT_BUFFER_BYTES: usize = 64 * 1024;

pub(super) fn write_result_artifact(
    root: &LocalRoot,
    relative: &RootRelativePath,
    version: &CompareResultArtifact,
    expected_checksum: &str,
) -> std::io::Result<()> {
    let mut staged = root.create_staged(relative)?;
    let checksum = write_result_body(&mut staged, version)?;
    if checksum != expected_checksum {
        return Err(invalid_data(
            "Compare-result streaming checksum changed between validation and publication",
        ));
    }
    staged.write_all(&serialize_json(&ResultFooter {
        record: "checksum".to_string(),
        checksum,
    })?)?;
    staged.seal(true)?;
    staged.commit_noreplace()
}

pub(super) fn write_result_body(
    writer: &mut impl Write,
    version: &CompareResultArtifact,
) -> std::io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(RESULT_CHECKSUM_DOMAIN);
    // Buffer before hashing so both the checksum pass and the staged write consume chunks
    // instead of every JSON token. Flush failures must stop publication before sealing.
    let mut body = BufWriter::with_capacity(
        ARTIFACT_BUFFER_BYTES,
        HashingWriter {
            writer,
            hasher: &mut hasher,
        },
    );
    let manifest = ResultManifest {
        schema: STORE_SCHEMA,
        record: "manifest".to_string(),
        identity: version.identity.clone(),
        plan_digest: version.plan_digest.clone(),
        plan_header: version.plan.header.clone(),
        compare_options: version.compare_options,
        identical_count: version.plan.identical_count,
        identical_bytes: version.plan.identical_bytes,
        operation_count: version.plan.operations.len() as u64,
        source_header: version.source.header.clone(),
        source_entry_count: version.source.entries.len() as u64,
        target_header: version.target.header.clone(),
        target_entry_count: version.target.entries.len() as u64,
    };
    write_json_line(&mut body, &manifest)?;
    for (operation, metadata) in version
        .plan
        .operations
        .iter()
        .zip(version.plan.metadata.iter())
    {
        write_json_line(
            &mut body,
            &OperationRecordRef {
                record: "operation",
                operation,
                metadata,
            },
        )?;
    }
    for entry in &version.source.entries {
        write_json_line(
            &mut body,
            &SnapshotEntryRecordRef {
                record: "source_entry",
                entry,
            },
        )?;
    }
    for entry in &version.target.entries {
        write_json_line(
            &mut body,
            &SnapshotEntryRecordRef {
                record: "target_entry",
                entry,
            },
        )?;
    }
    body.flush()?;
    drop(body);
    Ok(hasher.finalize().to_hex().to_string())
}

pub(super) fn read_result_artifact(
    root: &LocalRoot,
    relative: &RootRelativePath,
    expected_checksum: Option<&str>,
    identical_rows: Option<&mut IdenticalIndex>,
) -> std::io::Result<CompareResultArtifact> {
    let file = root.open_read(relative)?;
    let artifact_size = file.metadata()?.len();
    let mut reader = BufReader::with_capacity(ARTIFACT_BUFFER_BYTES, file);
    let mut records = RecordBuffers::default();
    let mut hasher = blake3::Hasher::new();
    hasher.update(RESULT_CHECKSUM_DOMAIN);
    let manifest: ResultManifest = records.read(&mut reader, Some(&mut hasher), relative)?;
    require_schema(manifest.schema, "Compare-result artifact")?;
    require_record(&manifest.record, "manifest", relative)?;
    let operation_count = checked_record_count(
        manifest.operation_count,
        artifact_size,
        "operation",
        relative,
    )?;
    let source_entry_count = checked_record_count(
        manifest.source_entry_count,
        artifact_size,
        "source entry",
        relative,
    )?;
    let target_entry_count = checked_record_count(
        manifest.target_entry_count,
        artifact_size,
        "target entry",
        relative,
    )?;
    let mut operations = Vec::with_capacity(operation_count);
    let mut metadata = Vec::with_capacity(operation_count);
    for _ in 0..operation_count {
        let record: OperationRecord = records.read(&mut reader, Some(&mut hasher), relative)?;
        require_record(&record.record, "operation", relative)?;
        operations.push(record.operation);
        metadata.push(record.metadata);
    }
    let mut source_entries = Vec::with_capacity(source_entry_count);
    for _ in 0..source_entry_count {
        let record: SnapshotEntryRecord = records.read(&mut reader, Some(&mut hasher), relative)?;
        require_record(&record.record, "source_entry", relative)?;
        source_entries.push(record.entry);
    }
    let mut target_entries = Vec::with_capacity(target_entry_count);
    for _ in 0..target_entry_count {
        let record: SnapshotEntryRecord = records.read(&mut reader, Some(&mut hasher), relative)?;
        require_record(&record.record, "target_entry", relative)?;
        target_entries.push(record.entry);
    }
    let footer: ResultFooter = records.read(&mut reader, None, relative)?;
    drop(records);
    require_record(&footer.record, "checksum", relative)?;
    validate_digest(&footer.checksum, "Compare-result artifact checksum")?;
    let computed_checksum = hasher.finalize().to_hex().to_string();
    if footer.checksum != computed_checksum {
        return Err(invalid_data(format!(
            "Compare artifact '{}' checksum is invalid",
            relative.as_str()
        )));
    }
    if expected_checksum.is_some_and(|expected| expected != computed_checksum) {
        return Err(invalid_data(format!(
            "Compare artifact '{}' checksum does not match its index record",
            relative.as_str()
        )));
    }
    if !reader.fill_buf()?.is_empty() {
        return Err(invalid_data(format!(
            "Compare artifact '{}' has records after its checksum footer",
            relative.as_str()
        )));
    }
    let version = CompareResultArtifact {
        identity: manifest.identity,
        plan_digest: manifest.plan_digest,
        plan: RetainedPlan {
            header: manifest.plan_header,
            operations: operations.into(),
            metadata: metadata.into(),
            identical_count: manifest.identical_count,
            identical_bytes: manifest.identical_bytes,
        },
        source: TableArtifact {
            header: manifest.source_header,
            entries: source_entries,
        },
        target: TableArtifact {
            header: manifest.target_header,
            entries: target_entries,
        },
        compare_options: manifest.compare_options,
    };
    validate_compare_result(&version, identical_rows)?;
    Ok(version)
}

fn write_json_line(writer: &mut impl Write, value: &impl Serialize) -> std::io::Result<()> {
    serde_json::to_writer(&mut *writer, value)
        .map_err(|error| invalid_data(format!("cannot encode Compare-result record: {error}")))?;
    writer.write_all(b"\n")
}

#[derive(Default)]
struct RecordBuffers {
    line: Vec<u8>,
    canonical: Vec<u8>,
}

impl RecordBuffers {
    fn read<T: for<'de> Deserialize<'de> + Serialize>(
        &mut self,
        reader: &mut impl BufRead,
        hasher: Option<&mut blake3::Hasher>,
        relative: &RootRelativePath,
    ) -> std::io::Result<T> {
        let Self { line, canonical } = self;
        line.clear();
        if reader.read_until(b'\n', line)? == 0 {
            return Err(invalid_data(format!(
                "Compare artifact '{}' ended before all declared records were read",
                relative.as_str()
            )));
        }
        if !line.ends_with(b"\n") {
            return Err(invalid_data(format!(
                "Compare artifact '{}' contains an unterminated record",
                relative.as_str()
            )));
        }
        if let Some(hasher) = hasher {
            hasher.update(line);
        }
        let value: T = serde_json::from_slice(line).map_err(|error| {
            invalid_data(format!(
                "invalid Compare-result record in '{}': {error}",
                relative.as_str()
            ))
        })?;
        canonical.clear();
        serde_json::to_writer(&mut *canonical, &value).map_err(|error| {
            invalid_data(format!(
                "cannot canonicalize Compare-result record in '{}': {error}",
                relative.as_str()
            ))
        })?;
        canonical.push(b'\n');
        if canonical != line {
            return Err(invalid_data(format!(
                "Compare artifact '{}' {}",
                relative.as_str(),
                describe_non_canonical(line, canonical)
            )));
        }
        Ok(value)
    }
}

/// Says how a stored record differs from this build's encoding of the value read back from it.
///
/// A field can be absent without failing the parse only where its record type supplies a default,
/// so an absent field means the writer's type did not have it yet. An unknown field is one a record
/// type without `deny_unknown_fields` dropped while reading.
fn describe_non_canonical(stored: &[u8], canonical: &[u8]) -> String {
    let (Ok(stored), Ok(canonical)) = (
        serde_json::from_slice::<serde_json::Value>(stored),
        serde_json::from_slice::<serde_json::Value>(canonical),
    ) else {
        return "contains a record this build does not re-encode identically".to_string();
    };
    let mut drift = FieldDrift::default();
    drift.collect("", &stored, &canonical);
    let mut findings = Vec::new();
    if !drift.absent.is_empty() {
        findings.push(format!(
            "lacks the field(s) {} that this build writes, so an older SyncDash build most likely wrote it",
            drift.absent.join(", ")
        ));
    }
    if !drift.unknown.is_empty() {
        findings.push(format!(
            "has the field(s) {} that this build does not read",
            drift.unknown.join(", ")
        ));
    }
    if !drift.respelled.is_empty() {
        findings.push(format!(
            "encodes the field(s) {} differently from this build",
            drift.respelled.join(", ")
        ));
    }
    if findings.is_empty() {
        findings.push(
            "differs from this build's encoding only in spacing, key order, or escaping"
                .to_string(),
        );
    }
    let record = stored
        .get("record")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unlabelled");
    format!("has a '{record}' record that {}", findings.join("; "))
}

/// Field paths at which a stored record and its canonical re-encoding disagree.
#[derive(Default)]
struct FieldDrift {
    absent: Vec<String>,
    unknown: Vec<String>,
    respelled: Vec<String>,
}

impl FieldDrift {
    fn collect(&mut self, path: &str, stored: &serde_json::Value, canonical: &serde_json::Value) {
        use serde_json::Value;

        match (stored, canonical) {
            (Value::Object(stored), Value::Object(canonical)) => {
                for (key, canonical_value) in canonical {
                    let field = field_path(path, key);
                    match stored.get(key) {
                        Some(stored_value) => self.collect(&field, stored_value, canonical_value),
                        None => self.absent.push(field),
                    }
                }
                for key in stored.keys().filter(|key| !canonical.contains_key(*key)) {
                    self.unknown.push(field_path(path, key));
                }
            }
            (Value::Array(stored), Value::Array(canonical)) if stored.len() == canonical.len() => {
                for (position, (stored, canonical)) in stored.iter().zip(canonical).enumerate() {
                    self.collect(&format!("{path}[{position}]"), stored, canonical);
                }
            }
            _ if stored != canonical => self.respelled.push(path.to_string()),
            _ => {}
        }
    }
}

fn field_path(parent: &str, key: &str) -> String {
    if parent.is_empty() {
        key.to_string()
    } else {
        format!("{parent}.{key}")
    }
}

fn checked_record_count(
    count: u64,
    artifact_size: u64,
    label: &str,
    relative: &RootRelativePath,
) -> std::io::Result<usize> {
    if count > artifact_size {
        return Err(invalid_data(format!(
            "Compare artifact '{}' declares more {label} records than its byte length can contain",
            relative.as_str()
        )));
    }
    usize::try_from(count).map_err(|_| {
        invalid_data(format!(
            "Compare artifact '{}' declares too many {label} records for this platform",
            relative.as_str()
        ))
    })
}

fn require_record(
    actual: &str,
    expected: &str,
    relative: &RootRelativePath,
) -> std::io::Result<()> {
    if actual != expected {
        return Err(invalid_data(format!(
            "Compare artifact '{}' contains record '{actual}' where '{expected}' is required",
            relative.as_str()
        )));
    }
    Ok(())
}

struct HashingWriter<'a, W> {
    writer: &'a mut W,
    hasher: &'a mut blake3::Hasher,
}

impl<W: Write> Write for HashingWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.writer.write(bytes)?;
        self.hasher.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}
