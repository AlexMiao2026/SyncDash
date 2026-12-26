//! Opt-in export of de-identified test cases from one retained mirror result on stdin.
//! Never open the live store, resolve observed paths or serialize a raw input struct.

mod aliases;

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use syncdash::model::digest::is_sampled_digest;
use syncdash::model::plan::{Action, Op, PlanHeader, Side, PLAN_SCHEMA};
use syncdash::model::table::{ObservedEntry, TableArtifact, TableEvidence, TableHeader, TableKind};
use syncdash::pipeline::compare::evidence::{
    evidence_with_identical_rows, implied_row_meta, IdenticalIndex, RowMeta,
};
use syncdash::pipeline::compare::CompareOptions;

use aliases::Aliases;

use super::schema::{OperationRecord, ResultFooter, ResultManifest, SnapshotEntryRecord};
use super::{RESULT_CHECKSUM_DOMAIN, STORE_SCHEMA};

struct Capture {
    options: CompareOptions,
    operations: Vec<Op>,
    metadata: Vec<Option<RowMeta>>,
    identical: IdenticalIndex,
    source: TableArtifact,
    target: TableArtifact,
}

// A historical manifest may predate unread_paths. Check the original bytes, never
// re-encode them in today's format or relax the live repository's canonical codec.
fn read_capture(mut input: impl BufRead) -> Option<Capture> {
    fn read<T: DeserializeOwned>(input: &mut impl BufRead, hash: &mut blake3::Hasher) -> Option<T> {
        let mut line = Vec::new();
        input.read_until(b'\n', &mut line).ok()?;
        hash.update(&line);
        line.ends_with(b"\n")
            .then(|| serde_json::from_slice(&line).ok())?
    }
    let mut hash = blake3::Hasher::new();
    hash.update(RESULT_CHECKSUM_DOMAIN);
    let manifest: ResultManifest = read(&mut input, &mut hash)?;
    let plan = &manifest.plan_header;
    if manifest.record != "manifest"
        || manifest.schema != STORE_SCHEMA
        || plan.schema != PLAN_SCHEMA
        || plan.kind != "plan"
        || plan.mode != "mirror"
        || plan.op_count != manifest.operation_count
        || manifest.compare_options.sync_mode
        || manifest.compare_options.max_conflicts < -1
        || manifest.compare_options.mtime_window_ms < 0
    {
        return None;
    }
    let mut operations = Vec::new();
    let mut metadata = Vec::new();
    for _ in 0..manifest.operation_count {
        let row: OperationRecord = read(&mut input, &mut hash)?;
        if row.record != "operation"
            || row.operation.side != Side::Target
            || row.operation.link.is_some()
            || row.operation.mode.is_some()
        {
            return None;
        }
        operations.push(row.operation);
        metadata.push(row.metadata);
    }
    let mut snapshot = |header: &TableHeader, count: u64, record: &str| {
        if header.kind != TableKind::Snapshot
            || header.evidence != TableEvidence::Sampled
            || header.entry_count != count
            || header.vfs.is_none()
        {
            return None;
        }
        let mut entries = Vec::new();
        for _ in 0..count {
            let row: SnapshotEntryRecord = read(&mut input, &mut hash)?;
            if row.record != record || row.entry.as_symlink().is_some() {
                return None;
            }
            entries.push(row.entry);
        }
        TableArtifact::new(header.clone(), entries).ok()
    };
    let source = snapshot(
        &manifest.source_header,
        manifest.source_entry_count,
        "source_entry",
    )?;
    let target = snapshot(
        &manifest.target_header,
        manifest.target_entry_count,
        "target_entry",
    )?;
    let checksum = hash.finalize().to_hex();
    let footer: ResultFooter = read(&mut input, &mut hash)?;
    if footer.record != "checksum"
        || footer.checksum != checksum.as_str()
        || !input.fill_buf().ok()?.is_empty()
    {
        return None;
    }
    let (facts, identical) =
        evidence_with_identical_rows(&source, &target, &operations, &manifest.compare_options);
    if facts.identical_count != manifest.identical_count
        || facts.identical_bytes != manifest.identical_bytes
        || plan.source_entries != manifest.source_entry_count
        || plan.target_entries != manifest.target_entry_count
        || plan.conflict_count
            != operations
                .iter()
                .filter(|op| op.action == Action::Conflict)
                .count() as u64
        || operations
            .iter()
            .zip(&metadata)
            .zip(&facts.metas)
            .any(|((op, meta), measured)| match meta {
                Some(meta) => meta != measured,
                None => implied_row_meta(op).as_ref() != Some(measured),
            })
    {
        return None;
    }
    Some(Capture {
        options: manifest.compare_options,
        operations,
        metadata,
        identical,
        source,
        target,
    })
}

struct Sample<'a> {
    rows: Vec<usize>,
    paths: HashSet<&'a str>,
    identical: HashSet<&'a str>,
}

fn sample(capture: &Capture) -> Sample<'_> {
    let mut classes = HashSet::new();
    let mut paths = HashSet::new();
    let mut rows = Vec::new();
    for (index, op) in capture.operations.iter().enumerate() {
        // Keep rare actions and failed reads. Bound the much larger population of copies
        // by depth, empty-file status and whole-file versus sampled identity.
        if op.action == Action::Copy
            && op.hash.is_some()
            && !classes.insert((
                op.path.matches('/').count(),
                op.size == Some(0),
                op.hash.as_deref().is_some_and(is_sampled_digest),
            ))
        {
            continue;
        }
        paths.insert(op.path.as_str());
        paths.extend(op.from.as_deref());
        rows.push(index);
    }
    // Use the engine's Identical projection, including its unread-scope filtering.
    // Sampling in snapshot order makes the selection independent of map iteration.
    let twins: HashMap<_, _> = capture
        .identical
        .page("", 0, usize::MAX)
        .1
        .into_iter()
        .map(|row| (row.path, row.source_mtime_ms == row.target_mtime_ms))
        .collect();
    let mut identical = HashSet::new();
    let mut groups = HashSet::new();
    for file in capture
        .source
        .entries
        .iter()
        .filter_map(ObservedEntry::as_file)
    {
        let path = file.path.as_str();
        if let Some(&same_time) = twins.get(path) {
            if groups.insert((
                path.matches('/').count(),
                file.size == 0,
                same_time,
                std::mem::discriminant(&file.identity),
            )) {
                identical.insert(path);
            }
        }
    }
    paths.extend(identical.iter().copied());
    for root in [&capture.source, &capture.target] {
        paths.extend(root.header.unread_paths.iter().map(|p| p.as_str()));
    }
    for path in paths.clone() {
        paths.extend(path.match_indices('/').map(|(i, _)| &path[..i]));
    }
    Sample {
        rows,
        paths,
        identical,
    }
}

fn export(capture: &Capture) -> Value {
    let Sample {
        rows,
        paths,
        identical,
    } = sample(capture);
    let CompareOptions {
        case_insensitive,
        conflict,
        sync_mode,
        max_conflicts,
        mtime_window_ms,
    } = capture.options;
    let options = json!({
        "case_insensitive":case_insensitive, "conflict":conflict, "sync_mode":sync_mode,
        "max_conflicts":max_conflicts, "mtime_window_ms":mtime_window_ms
    });
    let keep = |entry: &&ObservedEntry| paths.contains(entry.path().as_str());
    let source = capture.source.entries.iter().filter(keep);
    let target = capture.target.entries.iter().filter(keep);
    let aliases = Aliases::new(
        &paths,
        source.clone().chain(target.clone()),
        mtime_window_ms,
    );
    let identical_bytes: u64 = source
        .filter(|e| identical.contains(e.path().as_str()))
        .map(|e| aliases.size(e.size()))
        .sum();
    let snapshot = |original: &TableArtifact, root: &str| {
        let mut entries: Vec<_> = original
            .entries
            .iter()
            .filter(keep)
            .map(|e| aliases.entry(e))
            .collect();
        entries.sort_by(|a, b| {
            a["observation"]["path"]
                .as_str()
                .cmp(&b["observation"]["path"].as_str())
        });
        let mut unread: Vec<_> = original
            .header
            .unread_paths
            .iter()
            .map(|p| aliases.path(p.as_str()))
            .collect();
        unread.sort();
        let vfs = original.header.vfs.as_ref().unwrap();
        json!({"entries":entries,"header":{
            "schema": original.header.schema,"kind":"snapshot","root":root,"host":"fixture","os":"test",
            "scanned_at_ms":0,"duration_ms":0,"entry_count":entries.len(),"evidence":original.header.evidence,
            "excluded_dirs":0,"excluded_files":0,"walk_errors":0,"walk_err_samples":[],
            "unread_paths":unread,"icloud_stubs":0,"icloud_stub_samples":[],"skipped_symlinks":0,
            "dataless_files":0,"vfs":{"protocol":"fixture","display_root":root,"medium":vfs.medium,
                "mtime_precision_ms":vfs.mtime_precision_ms,"name_rules":vfs.name_rules,"degraded":[]}
        }})
    };
    let source = snapshot(&capture.source, "/source");
    let target = snapshot(&capture.target, "/target");
    let (ops, metas): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .map(|i| aliases.operation(&capture.operations[i], capture.metadata[i].as_ref()))
        .unzip();
    let header: PlanHeader = serde_json::from_value(json!({
        "schema":PLAN_SCHEMA,"kind":"plan","mode":"mirror","generated_at_ms":0,
        "source_root":"/source","source_host":"fixture","target_root":"/target","target_host":"fixture",
        "source_entries":source["header"]["entry_count"],"target_entries":target["header"]["entry_count"],
        "source_unread_paths":source["header"]["unread_paths"],"target_unread_paths":target["header"]["unread_paths"],
        "op_count":ops.len(),"conflict_count":ops.iter().filter(|op|op.action==Action::Conflict).count()
    })).unwrap();
    json!({"source":source,"target":target,"compare_options":options,
        "plan":{"header":header,"ops":ops,"metas":metas,"mtime_window_ms":mtime_window_ms,
            "identical_count":identical.len(),"identical_bytes":identical_bytes}})
}

#[test]
#[ignore = "requires an explicit input stream and a new output path"]
fn export_recorded_compare() {
    let path = std::env::var_os("SYNCDASH_FIXTURE_OUT").expect("set SYNCDASH_FIXTURE_OUT");
    let capture =
        read_capture(std::io::stdin().lock()).expect("invalid or unsupported mirror result");
    let sanitized = export(&capture);
    let mut bytes = Vec::new();
    sanitized
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut bytes,
            RecordLines,
        ))
        .unwrap();
    bytes.push(b'\n');
    let mut file = std::fs::File::create_new(path).expect("output must be a new file");
    file.write_all(&bytes).unwrap();
}

// Keep a row on each line so fixture changes can be reviewed in a diff.
struct RecordLines;

impl serde_json::ser::Formatter for RecordLines {
    fn begin_array_value<W: Write + ?Sized>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        writer.write_all(if first { b"\n" } else { b",\n" })
    }
}

#[test]
fn export_checks_integrity_and_discards_private_fields_from_the_desktop_codec() {
    use super::super::model::result::{CompareResultArtifact, RetainedPlan};
    use super::artifact_codec::write_result_body;
    use super::artifact_validation::validate_compare_result;
    use crate::contracts::compare::CompareIdentity;

    let mut fixture: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/recorded/windows-mirror.json"
    )))
    .unwrap();
    let mut snapshot = |side: &str| {
        let mut header: TableHeader =
            serde_json::from_value(fixture[side]["header"].take()).unwrap();
        header
            .vfs
            .as_mut()
            .unwrap()
            .degraded
            .push("private-warning".into());
        let entries = serde_json::from_value(fixture[side]["entries"].take()).unwrap();
        TableArtifact::new(header, entries).unwrap()
    };
    let mut source = snapshot("source");
    let target = snapshot("target");
    let file = source
        .entries
        .iter_mut()
        .find_map(ObservedEntry::as_file_mut)
        .unwrap();
    file.file_system_id = Some("private-device".into());
    let plan = &mut fixture["plan"];
    let plan = RetainedPlan {
        header: serde_json::from_value(plan["header"].take()).unwrap(),
        operations: serde_json::from_value(plan["ops"].take()).unwrap(),
        metadata: serde_json::from_value(plan["metas"].take()).unwrap(),
        identical_count: plan["identical_count"].as_u64().unwrap(),
        identical_bytes: plan["identical_bytes"].as_u64().unwrap(),
    };
    let artifact = CompareResultArtifact {
        identity: CompareIdentity {
            job_id: "private-job".into(),
            config_revision: "private-revision".into(),
            compare_run_id: 1,
            target_index: 0,
            result_id: "1".repeat(32),
        },
        plan_digest: syncdash::model::plan::Plan::digest_parts(&plan.header, &plan.operations),
        plan,
        source,
        target,
        compare_options: serde_json::from_value(fixture["compare_options"].take()).unwrap(),
    };
    validate_compare_result(&artifact, None).unwrap();
    let mut bytes = Vec::new();
    let checksum = write_result_body(&mut bytes, &artifact).unwrap();
    assert!(read_capture(bytes.as_slice()).is_none());
    writeln!(
        bytes,
        "{}",
        json!({"record":"checksum", "checksum":checksum})
    )
    .unwrap();
    let output = export(&read_capture(bytes.as_slice()).unwrap());
    assert_eq!(output["plan"]["ops"].as_array().unwrap().len(), 80);
    assert!(!output.to_string().contains("private-"));
    let offset = bytes.windows(7).position(|s| s == b"private").unwrap();
    bytes[offset] = b'X';
    assert!(read_capture(bytes.as_slice()).is_none());
}
