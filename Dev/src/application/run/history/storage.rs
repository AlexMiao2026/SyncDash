//! Descriptor-relative reads and verified run artifacts shared by migration and cleanup.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use crate::foundation::names::RUNLOG_LEGACY_SUMMARY_FILE;
use crate::foundation::path::{EntryName, RootRelativeDir, RootRelativePath};
use crate::fs::local_root::{LocalEntry, LocalRoot};

use super::codec::{invalid_data, parse_current_summary, LegacyDetail};
use super::model::{LogArtifactKind, RunRecord};
use super::paths::{artifact_relative_path, owned_run_directory};

pub(super) fn existing_log_root(path: &Path) -> io::Result<Option<LocalRoot>> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() && !metadata.is_symlink() => {
            LocalRoot::open(path.to_owned()).map(Some)
        }
        Ok(_) => Err(invalid_data("Expected a non-symlink log directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn optional_file(
    root: &LocalRoot,
    relative: &RootRelativePath,
) -> io::Result<Option<File>> {
    // Opening a named pipe can block before open_read can inspect the handle.
    match root.metadata_path(relative) {
        Ok(metadata) if metadata.is_file() && !metadata.is_symlink() => {
            root.open_read(relative).map(Some)
        }
        Ok(_) => Err(invalid_data(format!("'{relative}' is not a regular file"))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn read_optional_text(
    root: &LocalRoot,
    relative: &RootRelativePath,
) -> io::Result<Option<String>> {
    optional_file(root, relative)?
        .map(io::read_to_string)
        .transpose()
}

pub(super) struct RunDirectory {
    pub(super) record: RunRecord,
    pub(super) summary_path: RootRelativePath,
    pub(super) summary: File,
    pub(super) entries: Vec<LocalEntry>,
}

impl RunDirectory {
    pub(super) fn inspect(root: &LocalRoot, name: &EntryName) -> io::Result<Option<Self>> {
        let entries = match run_directory_files(root, name) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        // A previous cleanup can finish deleting details before publishing the index.
        if entries
            .iter()
            .all(|entry| entry.name.as_str() == RUNLOG_LEGACY_SUMMARY_FILE)
        {
            return Ok(None);
        }
        let summary_path = artifact_relative_path(name, LogArtifactKind::Summary);
        let mut summary = root.open_read(&summary_path)?;
        let mut raw = String::new();
        summary.read_to_string(&mut raw)?;
        let record = parse_current_summary(&raw, name)?;
        owned_run_directory(&record)?;
        Ok(Some(Self {
            record,
            summary_path,
            summary,
            entries,
        }))
    }
}

fn run_directory_files(root: &LocalRoot, name: &EntryName) -> io::Result<Vec<LocalEntry>> {
    let directory = RootRelativeDir::try_from(name.as_str())
        .expect("a run identifier is a valid relative directory");
    let listing = root.read_directory(&directory)?;
    if !listing.invalid_names.is_empty()
        || listing.entries.iter().any(|entry| {
            !entry.metadata.is_file()
                || entry.metadata.is_symlink()
                || (entry.name.as_str() != RUNLOG_LEGACY_SUMMARY_FILE
                    && LogArtifactKind::from_file_name(entry.name.as_str()).is_none())
        })
    {
        return Err(invalid_data(format!(
            "unrecognized entries in run directory '{name}'"
        )));
    }
    Ok(listing.entries)
}

// The flat writer emitted one planned operation or error per line, and no header.
pub(super) fn verify_legacy_stream(file: &File) -> io::Result<u64> {
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut verified = 0u64;
    while reader.read_line(&mut line)? != 0 {
        serde_json::from_str::<LegacyDetail>(&line)
            .map_err(|error| invalid_data(format!("invalid legacy detail: {error}")))?;
        verified = verified
            .checked_add(line.len() as u64)
            .ok_or_else(|| invalid_data("legacy detail size overflowed"))?;
        line.clear();
    }
    if verified != file.metadata()?.len() {
        return Err(invalid_data("legacy detail changed during validation"));
    }
    Ok(verified)
}
