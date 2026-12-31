//! Relocate verified run history and application logs between independent log roots.
//! Publish details before the target index, and retire source data only after publication.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::foundation::path::{EntryName, RootRelativeDir, RootRelativePath};
use crate::fs::local_root::LocalRoot;
use crate::obs::logging::{app_log_path, app_log_timestamp, open_app_log_lock};

use super::codec::{
    current_index_lines, invalid_data, parse_current_summary, validate_run_identity,
    IndexReferences,
};
use super::migration::{ensure_current_schema_locked, validate_log_root};
use super::model::{LogArtifactKind, RunArtifacts, RunRecord};
use super::paths::{
    artifact_relative_path, index_lock_relative_path, index_relative_path,
    legacy_detail_relative_path, owned_legacy_detail, owned_run_directory, reveal_run_identifier,
    root_directory,
};
use super::storage::{
    existing_log_root, optional_file, read_optional_text, verify_legacy_stream, RunDirectory,
};

#[derive(Serialize, Deserialize, Default, Debug, Clone, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct MigrateReport {
    #[ts(type = "number")]
    pub moved: u64,
    #[ts(type = "number")]
    pub skipped: u64,
    #[ts(type = "number")]
    pub failed: u64,
    /// Plain-language explanation, pasted straight into the UI
    pub messages: Vec<String>,
}

pub fn migrate_log_dir(old: &Path, new: &Path) -> MigrateReport {
    let mut report = MigrateReport::default();
    if let Err(error) = relocate(old, new, &mut report) {
        report.failed += 1;
        report
            .messages
            .push(format!("Log migration failed: {error}"));
    }
    report
}

fn resolved_directory(path: &Path) -> io::Result<PathBuf> {
    if path.is_symlink() {
        return Err(invalid_data("Log directories cannot be symbolic links"));
    }
    let absolute = std::path::absolute(path)?;
    let mut parent = absolute.as_path();
    while !parent.try_exists()? {
        if parent.file_name().is_none() || parent.is_symlink() {
            return Err(invalid_data("Cannot resolve the log directory"));
        }
        parent = parent
            .parent()
            .ok_or_else(|| invalid_data("Missing log directory parent"))?;
    }
    let suffix = absolute
        .strip_prefix(parent)
        .expect("ancestor of the log directory");
    Ok(parent.canonicalize()?.join(suffix))
}

pub fn validate_log_dir_change(old: &Path, new: &Path) -> io::Result<()> {
    let new = resolved_directory(new)?;
    // A missing or unreadable old location must not prevent repairing the setting.
    if let Ok(old) = old.canonicalize() {
        check_overlap(&old, &new)?;
    }
    Ok(())
}

fn check_overlap(old: &Path, new: &Path) -> io::Result<()> {
    if old != new && (old.starts_with(new) || new.starts_with(old)) {
        return Err(invalid_data("Log directories must not overlap"));
    }
    Ok(())
}

fn relocate(old: &Path, new: &Path, report: &mut MigrateReport) -> io::Result<()> {
    if old == new {
        return Ok(());
    }
    let Some(old) = existing_log_root(old)? else {
        return Ok(());
    };
    let old_path = old.display_path().canonicalize()?;
    let new_path = resolved_directory(new)?;
    check_overlap(&old_path, &new_path)?;
    if old_path == new_path {
        return Ok(());
    }
    let new = LocalRoot::create(new_path.clone())?;
    let (first, second) = if old_path < new_path {
        (&old, &new)
    } else {
        (&new, &old)
    };
    let first_lock = first.open_lock_file(&index_lock_relative_path())?;
    first_lock.try_lock().map_err(io::Error::from)?;
    let second_lock = second.open_lock_file(&index_lock_relative_path())?;
    second_lock.try_lock().map_err(io::Error::from)?;

    let first_log = open_app_log_lock(first)?;
    first_log.try_lock().map_err(io::Error::from)?;
    let second_log = open_app_log_lock(second)?;
    second_log.try_lock().map_err(io::Error::from)?;

    if let Err(error) = relocate_history(&old, &new, report) {
        report.failed += 1;
        report
            .messages
            .push(format!("Run history migration failed: {error}"));
    }
    if let Err(error) = relocate_app_log(&old, &new, report) {
        report.failed += 1;
        report
            .messages
            .push(format!("Application log migration failed: {error}"));
    }
    Ok(())
}

/// A missing file is different from one whose contents could not be read.
#[derive(Default)]
struct Stream {
    file: Option<File>,
    text: String,
}

impl Stream {
    fn read(root: &LocalRoot, path: &RootRelativePath) -> io::Result<Self> {
        let Some(mut file) = optional_file(root, path)? else {
            return Ok(Self::default());
        };
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        Ok(Self {
            file: Some(file),
            text,
        })
    }

    fn publish(
        &self,
        root: &LocalRoot,
        path: &RootRelativePath,
        lines: &[(i128, &str)],
    ) -> io::Result<()> {
        let mut staged = root.create_staged(path)?;
        {
            let mut writer = io::BufWriter::new(&mut staged);
            for (_, raw) in lines {
                writeln!(writer, "{raw}")?;
            }
            writer.flush()?;
        }
        staged.seal(true)?;
        if let Some(file) = &self.file {
            self.check(root, path, file)?;
            staged.commit()
        } else {
            staged.commit_noreplace()
        }
    }

    fn retire(&self, root: &LocalRoot, path: &RootRelativePath) -> io::Result<()> {
        if let Some(file) = &self.file {
            self.check(root, path, file)?;
            root.remove_open_file(path, file)?;
        }
        Ok(())
    }

    fn check(&self, root: &LocalRoot, path: &RootRelativePath, file: &File) -> io::Result<()> {
        if !root.same_open_file(path, file)? || root.read_to_string(path)? != self.text {
            return Err(invalid_data(format!("'{path}' changed during migration")));
        }
        Ok(())
    }
}

fn exists(root: &LocalRoot, path: &RootRelativePath) -> io::Result<bool> {
    match root.metadata_path(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn relocate_app_log(
    old: &LocalRoot,
    new: &LocalRoot,
    report: &mut MigrateReport,
) -> io::Result<()> {
    let path = app_log_path();
    let source = Stream::read(old, &path)?;
    if source.file.is_none() {
        return Ok(());
    }
    let target = Stream::read(new, &path)?;
    let mut lines = Vec::new();
    for stream in [&source, &target] {
        for raw in stream.text.lines().filter(|line| !line.trim().is_empty()) {
            let ts = app_log_timestamp(raw)?;
            lines.push((i128::from(ts), raw));
        }
    }
    lines.sort_by_key(|line| line.0);
    target.publish(new, &path, &lines)?;
    source.retire(old, &path).map_err(|error| {
        io::Error::new(error.kind(), format!(
            "The application log was merged, but the old copy could not be removed. Check both logs before retrying to avoid duplicate entries. {error}"
        ))
    })?;
    report.moved += 1;
    Ok(())
}

struct History<'a> {
    rows: Vec<(&'a str, RunRecord)>,
    references: IndexReferences,
}

impl<'a> History<'a> {
    fn read(root: &LocalRoot, stream: &'a Stream) -> io::Result<Self> {
        let mut references = IndexReferences::default();
        let mut rows = Vec::new();
        for line in current_index_lines(&stream.text) {
            let (raw, record) = line?;
            references.insert(&record)?;
            rows.push((raw, record));
        }
        // An unindexed summary may still have a live writer. Reserve its identity for
        // collision checks without treating it as an indexed run eligible for relocation.
        for entry in root.read_directory(&root_directory())?.entries {
            if !entry.metadata.is_dir()
                || references.references(&entry.name)
                || reveal_run_identifier(entry.name.as_str()).is_err()
            {
                continue;
            }
            let path = artifact_relative_path(&entry.name, LogArtifactKind::Summary);
            let Some(raw) = read_optional_text(root, &path)? else {
                continue;
            };
            let record = parse_current_summary(&raw, &entry.name)?;
            references.insert(&record)?;
        }
        Ok(Self { rows, references })
    }
}

fn relocate_history(
    old: &LocalRoot,
    new: &LocalRoot,
    report: &mut MigrateReport,
) -> io::Result<()> {
    validate_log_root(old)?;
    validate_log_root(new)?;
    ensure_current_schema_locked(old)?;
    ensure_current_schema_locked(new)?;
    let path = index_relative_path();
    let source = Stream::read(old, &path)?;
    let target = Stream::read(new, &path)?;
    let from = History::read(old, &source)?;
    let into = History::read(new, &target)?;
    let mut pending = from.references.records.len() - from.rows.len();
    let mut merge = Vec::new();
    let mut kept = Vec::new();
    let mut details = Vec::new();
    for (raw, record) in from.rows {
        let line = (i128::from(record.ts_ms), raw);
        if !record.finished {
            pending += 1;
            kept.push(line);
            continue;
        }
        let item = match &record.artifacts {
            RunArtifacts::Directory { .. } => Some(owned_run_directory(&record)?),
            RunArtifacts::LegacyFile { file_name } => {
                Some(owned_legacy_detail(&record, file_name)?)
            }
            RunArtifacts::Unavailable | RunArtifacts::SummaryOnly => None,
        };
        let collision = into.references.records.contains(&record.record_id)
            || match &item {
                Some(name) => {
                    into.references.references(name)
                        || exists(new, &legacy_detail_relative_path(name))?
                }
                None => false,
            };
        if collision {
            kept.push(line);
            report.skipped += 1;
            continue;
        }
        if let Some(name) = item {
            let Some(detail) = Detail::inspect(old, &name, &record)? else {
                pending += 1;
                kept.push(line);
                continue;
            };
            if !detail.files.is_empty() {
                details.push(detail);
            }
        }
        merge.push(line);
    }
    if pending > 0 {
        report.messages.push(format!(
            "Kept {pending} unfinished or unindexed runs in the old directory"
        ));
    }

    if !merge.is_empty() {
        merge.extend(
            into.rows
                .into_iter()
                .map(|(raw, record)| (i128::from(record.ts_ms), raw)),
        );
        merge.sort_by_key(|line| line.0);
        publish_history(old, new, &details, &target, &merge)?;
        if kept.is_empty() {
            source.retire(old, &path)?;
        } else {
            source.publish(old, &path, &kept)?;
        }
        report.moved += 1;
    }
    for detail in details {
        detail.retire(old, new)?;
        report.moved += 1;
    }
    Ok(())
}

fn publish_history(
    old: &LocalRoot,
    new: &LocalRoot,
    details: &[Detail],
    target: &Stream,
    lines: &[(i128, &str)],
) -> io::Result<()> {
    let path = index_relative_path();
    let mut copies = NewCopies::default();
    let result = (|| {
        for detail in details {
            detail.copy(old, new, &mut copies)?;
        }
        for detail in details {
            detail.verify(old, new)?;
        }
        target.publish(new, &path, lines)
    })();
    if let Err(error) = result {
        // A parent flush can fail after the index rename. Roll back only if the
        // original target is still in place and no published index needs the copies.
        let unchanged = match &target.file {
            Some(file) => target.check(new, &path, file).is_ok(),
            None => matches!(exists(new, &path), Ok(false)),
        };
        if !unchanged || copies.discard(old, new).is_err() {
            return Err(io::Error::new(error.kind(), format!(
                "{error}. Original history retained. Check the destination for copies before retrying."
            )));
        }
        return Err(error);
    }
    Ok(())
}

#[derive(Default)]
struct NewCopies<'a> {
    files: Vec<(&'a RootRelativePath, (u64, u64))>,
    directories: Vec<(&'a RootRelativeDir, Option<String>)>,
}

impl NewCopies<'_> {
    fn discard(self, old: &LocalRoot, new: &LocalRoot) -> io::Result<()> {
        for (path, identity) in self.files.into_iter().rev() {
            let copy = verified_source(new, old, path)?;
            if !new.matches_partial(path, identity)? || !new.same_open_file(path, &copy)? {
                return Err(invalid_data(format!("Copied file '{path}' changed")));
            }
            new.remove_open_file(path, &copy)?;
        }
        for (path, identity) in self.directories {
            if identity.is_none()
                || crate::fs::meta::capability_file_id(&new.metadata_directory(path)?) != identity
            {
                return Err(invalid_data(format!(
                    "Cannot verify copied directory '{path}'"
                )));
            }
            new.remove_directory(path)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Detail {
    directory: Option<RootRelativeDir>,
    files: Vec<RootRelativePath>,
}

impl Detail {
    fn inspect(root: &LocalRoot, name: &EntryName, record: &RunRecord) -> io::Result<Option<Self>> {
        if matches!(record.artifacts, RunArtifacts::LegacyFile { .. }) {
            let path = legacy_detail_relative_path(name);
            let Some(file) = optional_file(root, &path)? else {
                return Ok(Some(Self::default()));
            };
            verify_legacy_stream(&file)?;
            return Ok(Some(Self {
                directory: None,
                files: vec![path],
            }));
        }
        let Some(directory) = RunDirectory::inspect(root, name)? else {
            return Ok(Some(Self::default()));
        };
        validate_run_identity(record, &directory.record)?;
        if !directory.record.finished {
            return Ok(None);
        }
        let mut files: Vec<_> = directory
            .entries
            .into_iter()
            .map(|entry| {
                RootRelativePath::try_from(format!("{name}/{}", entry.name))
                    .expect("validated artifact name")
            })
            .collect();
        // An incomplete copy must not look like a run to a subsequent history query.
        files.sort_by_key(|path| path == &directory.summary_path);
        Ok(Some(Self {
            directory: Some(
                RootRelativeDir::try_from(name.as_str()).expect("valid directory name"),
            ),
            files,
        }))
    }

    fn copy<'a>(
        &'a self,
        old: &LocalRoot,
        new: &LocalRoot,
        copies: &mut NewCopies<'a>,
    ) -> io::Result<()> {
        if let Some(directory) = &self.directory {
            new.create_directory_new(directory)?;
            let identity = crate::fs::meta::capability_file_id(&new.metadata_directory(directory)?);
            copies.directories.push((directory, identity));
        }
        for path in &self.files {
            let mut source = detail_file(old, path)?;
            let metadata = source.metadata()?;
            let mut staged = new.create_staged(path)?;
            staged.write_all_from(&mut source)?;
            #[cfg(unix)]
            if let Some(mode) = crate::fs::meta::standard_unix_mode(&metadata) {
                staged.set_mode(mode)?;
            }
            staged.set_mtime(crate::foundation::time::systime_ms(metadata.modified()?))?;
            let (_, identity) = staged.partial_identity()?;
            staged.seal(true)?;
            let committed = staged.commit_noreplace();
            // A failed parent flush can leave the newly published file visible.
            if committed.is_ok()
                || (new
                    .metadata_path(path)
                    .is_ok_and(|metadata| metadata.is_file())
                    && matches!(new.matches_partial(path, identity), Ok(true)))
            {
                copies.files.push((path, identity));
            }
            committed?;
        }
        Ok(())
    }

    fn verify(&self, old: &LocalRoot, new: &LocalRoot) -> io::Result<()> {
        for path in &self.files {
            verified_source(old, new, path)?;
        }
        Ok(())
    }

    fn retire(&self, old: &LocalRoot, new: &LocalRoot) -> io::Result<()> {
        for path in &self.files {
            let source = verified_source(old, new, path)?;
            old.remove_open_file(path, &source)?;
        }
        if let Some(directory) = &self.directory {
            old.remove_directory(directory)?;
        }
        Ok(())
    }
}

fn detail_file(root: &LocalRoot, path: &RootRelativePath) -> io::Result<File> {
    optional_file(root, path)?.ok_or_else(|| invalid_data(format!("Missing run detail '{path}'")))
}

fn verified_source(old: &LocalRoot, new: &LocalRoot, path: &RootRelativePath) -> io::Result<File> {
    let mut source = detail_file(old, path)?;
    let mut target = detail_file(new, path)?;
    let original = blake3::Hasher::new().update_reader(&mut source)?.finalize();
    let copy = blake3::Hasher::new().update_reader(&mut target)?.finalize();
    if original != copy {
        return Err(invalid_data(format!(
            "Run detail '{path}' changed during migration"
        )));
    }
    Ok(source)
}

#[cfg(test)]
mod tests;
