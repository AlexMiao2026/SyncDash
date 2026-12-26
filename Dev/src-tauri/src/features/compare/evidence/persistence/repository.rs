//! Locked persistence coordinator, crash-safe publication protocol, and the startup pass that sets
//! aside stored results this build cannot validate.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use syncdash::foundation::names::TEMP_PREFIX;
use syncdash::foundation::path::{RootRelativeDir, RootRelativePath};
use syncdash::fs::local_root::LocalRoot;
use syncdash::pipeline::compare::evidence::IdenticalIndex;

use crate::contracts::compare::CompareIdentity;

use super::super::model::result::{CompareResultArtifact, CompareResultVersion};
use super::super::model::set_aside::SetAsideCompareResult;
use super::artifact_codec::{read_result_artifact, write_result_artifact};
use super::artifact_validation::validate_compare_result;
use super::error::invalid_data;
use super::index_validation::validate_index_envelope;
use super::integrity::{calculate_result_checksum, index_envelope, require_generation};
use super::io::{serialize_json, write_staged};
use super::paths::{
    index_path, lock_path, parse_result_file_name, result_directory, result_file_name, result_path,
    root_directory, set_aside_directory, set_aside_path,
};
use super::schema::{IndexEnvelope, IndexState};
use super::{
    CompareResultPersistence, LoadedCompareResults, PersistedForget, PersistedPublication,
    INDEX_FILE_NAME, LOCK_FILE_NAME, RESULT_DIRECTORY_NAME, SET_ASIDE_DIRECTORY_NAME,
    STORE_DIRECTORY_NAME,
};

const SET_ASIDE_NAME_ATTEMPTS: u32 = 1000;

/// What the unindexed-artifact sweep does with an artifact it cannot validate.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InvalidUnindexedArtifact {
    /// Mid-session this process cannot have left one, so the operation stops rather than guess;
    /// the next startup sets it aside.
    Refuse,
    /// At startup it may be what an interrupted set-aside left between its index write and its move.
    SetAside,
}

impl CompareResultPersistence {
    pub(in crate::features::compare::evidence) fn open_default(
    ) -> std::io::Result<(Self, LoadedCompareResults)> {
        Self::open_at(syncdash::foundation::dirs::data_dir().join(STORE_DIRECTORY_NAME))
    }

    pub(in crate::features::compare::evidence) fn open_at(
        path: PathBuf,
    ) -> std::io::Result<(Self, LoadedCompareResults)> {
        let persistence = Self {
            root: LocalRoot::create(path)?,
        };
        persistence.root.create_directory_all(&result_directory())?;
        let loaded = {
            let _lock = persistence.lock_store()?;
            persistence.open_locked()?
        };
        Ok((persistence, loaded))
    }

    pub(in crate::features::compare::evidence) fn publish(
        &self,
        expected_generation: u64,
        version: CompareResultArtifact,
        job_name: &str,
    ) -> std::io::Result<PersistedPublication> {
        self.with_lock(|this| {
            let current = this.read_index_locked()?;
            require_generation(&current.state, expected_generation)?;
            let mut identical_rows = IdenticalIndex::default();
            validate_compare_result(&version, Some(&mut identical_rows))?;
            let artifact_checksum = calculate_result_checksum(&version)?;
            let next = current
                .state
                .publish(&version.identity, artifact_checksum.clone(), job_name)?;
            let next_envelope = index_envelope(next)?;
            let artifact_path = result_path(&version.identity.result_id)?;
            write_result_artifact(
                &this.root,
                &artifact_path,
                &version,
                &artifact_checksum,
            )?;
            let version = version.into_version(identical_rows);
            let opened_artifact = this.root.open_read(&artifact_path)?;
            if let Err(error) = this.write_index_locked(&next_envelope) {
                if this
                    .read_index_locked()
                    .is_ok_and(|visible| {
                        visible.state.generation == next_envelope.state.generation
                            && visible.checksum == next_envelope.checksum
                    })
                {
                    return Ok(PersistedPublication {
                        generation: next_envelope.state.generation,
                        version: Arc::new(version),
                    });
                }
                let rollback = this
                    .root
                    .remove_open_file(&artifact_path, &opened_artifact)
                    .and_then(|()| this.root.sync_parent(&artifact_path));
                return match rollback {
                    Ok(()) => Err(error),
                    Err(rollback_error) => Err(std::io::Error::other(format!(
                        "Compare index publication failed ({error}); immutable artifact rollback also failed ({rollback_error})"
                    ))),
                };
            }
            Ok(PersistedPublication {
                generation: next_envelope.state.generation,
                version: Arc::new(version),
            })
        })
    }

    pub(in crate::features::compare::evidence) fn rebind_job_name(
        &self,
        expected_generation: u64,
        job_id: &str,
        job_name: &str,
    ) -> std::io::Result<Option<u64>> {
        self.with_lock(|this| {
            let current = this.read_index_locked()?;
            require_generation(&current.state, expected_generation)?;
            let Some(next) = current.state.rebind_job_name(job_id, job_name)? else {
                return Ok(None);
            };
            let next = index_envelope(next)?;
            this.write_index_locked(&next)?;
            Ok(Some(next.state.generation))
        })
    }

    pub(in crate::features::compare::evidence) fn forget(
        &self,
        expected_generation: u64,
        identity: &CompareIdentity,
    ) -> std::io::Result<PersistedForget> {
        self.with_lock(|this| {
            let current = this.read_index_locked()?;
            require_generation(&current.state, expected_generation)?;
            let next_state = current.state.forget(identity)?;
            let artifact_path = result_path(&identity.result_id)?;
            let artifact_file = this.root.open_read(&artifact_path)?;
            this.read_result_locked(identity, None, None)?;
            let next = index_envelope(next_state)?;
            this.write_index_locked(&next)?;
            let cleanup_error = this
                .root
                .remove_open_file(&artifact_path, &artifact_file)
                .and_then(|()| this.root.sync_parent(&artifact_path))
                .err()
                .map(|error| {
                    format!(
                        "Compare result was forgotten, but its unindexed artifact could not be removed; startup cleanup will retry: {error}"
                    )
                });
            Ok(PersistedForget {
                generation: next.state.generation,
                cleanup_error,
            })
        })
    }

    pub(in crate::features::compare::evidence) fn load_exact(
        &self,
        expected_generation: u64,
        identity: &CompareIdentity,
    ) -> std::io::Result<Arc<CompareResultVersion>> {
        self.with_lock(|this| {
            let index = this.read_index_locked()?;
            require_generation(&index.state, expected_generation)?;
            let indexed = index
                .state
                .results
                .get(&identity.result_id)
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        format!("Compare result '{}' is not retained", identity.result_id),
                    )
                })?;
            if indexed.identity != *identity {
                return Err(invalid_data(format!(
                    "Compare result ID '{}' belongs to a different immutable identity",
                    identity.result_id
                )));
            }
            let mut identical_rows = IdenticalIndex::default();
            let artifact = this.read_result_locked(
                identity,
                Some(&indexed.artifact_checksum),
                Some(&mut identical_rows),
            )?;
            Ok(Arc::new(artifact.into_version(identical_rows)))
        })
    }

    fn with_lock<T>(
        &self,
        operation: impl FnOnce(&Self) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        let _lock = self.lock_store()?;
        self.clean_unindexed_artifacts_locked(InvalidUnindexedArtifact::Refuse)?;
        operation(self)
    }

    /// Takes the store lock, held until the returned handle drops, discards staged files an
    /// interrupted write left behind, and creates the index of a new store.
    fn lock_store(&self) -> std::io::Result<std::fs::File> {
        let lock = self.root.open_lock_file(&lock_path())?;
        lock.lock()?;
        self.clean_staging_files_locked()?;
        self.ensure_index_locked()?;
        Ok(lock)
    }

    fn ensure_index_locked(&self) -> std::io::Result<()> {
        match self.root.open_read(&index_path()) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if !self
                    .root
                    .read_directory_names(&result_directory())?
                    .is_empty()
                {
                    return Err(invalid_data(
                        "Compare-result artifacts exist without their authoritative index",
                    ));
                }
                let envelope = index_envelope(IndexState::empty())?;
                match write_staged(&self.root, &index_path(), &serialize_json(&envelope)?, true) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        self.root.open_read(&index_path()).map(drop)
                    }
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Startup validation of every artifact. One this build cannot validate is removed from the
    /// index before anything is loaded and its bytes are moved to `set-aside/`, so it is never
    /// shown or executed and the results that do validate still open.
    fn open_locked(&self) -> std::io::Result<LoadedCompareResults> {
        let mut index = self.read_index_locked()?;
        self.validate_root_inventory_locked()?;
        let mut rejected = Vec::new();
        for indexed in index.state.results.values() {
            match self.read_result_locked(
                &indexed.identity,
                Some(indexed.artifact_checksum.as_str()),
                None,
            ) {
                Ok(_) => {}
                Err(error) if condemns_stored_result(&error) => {
                    rejected.push((indexed.identity.clone(), error));
                }
                Err(error) => return Err(error),
            }
        }
        let mut set_aside = Vec::with_capacity(rejected.len());
        if !rejected.is_empty() {
            let mut next = index.state.clone();
            for (identity, _) in &rejected {
                next = next.forget(identity)?;
            }
            let next = index_envelope(next)?;
            // The index is written before any artifact moves: an interruption then leaves only
            // unindexed artifacts that fail validation, which the next startup's sweep sets aside.
            self.write_index_locked(&next)?;
            for (identity, error) in rejected {
                set_aside.push(SetAsideCompareResult {
                    job_name: index.state.job_names.get(&identity.job_id).cloned(),
                    reason: describe_rejection(&identity.result_id, &error),
                    moved_to: self.set_aside_artifact_locked(&identity.result_id)?,
                    result_id: identity.result_id,
                });
            }
            index = next;
        }
        set_aside
            .extend(self.clean_unindexed_artifacts_locked(InvalidUnindexedArtifact::SetAside)?);
        let latest_by_scope = index
            .state
            .latest_by_scope
            .iter()
            .map(|latest| {
                let indexed = index
                    .state
                    .results
                    .get(&latest.result_id)
                    .expect("validated latest pointers reference an indexed result");
                (latest.scope(), indexed.identity.clone())
            })
            .collect();
        Ok(LoadedCompareResults {
            generation: index.state.generation,
            identities_by_id: index
                .state
                .results
                .values()
                .map(|indexed| (indexed.identity.result_id.clone(), indexed.identity.clone()))
                .collect(),
            latest_by_scope,
            job_names: index.state.job_names.into_iter().collect(),
            set_aside,
        })
    }

    fn read_index_locked(&self) -> std::io::Result<IndexEnvelope> {
        let bytes = self.root.read(&index_path())?;
        let envelope: IndexEnvelope = serde_json::from_slice(&bytes)
            .map_err(|error| invalid_data(format!("invalid Compare-result index JSON: {error}")))?;
        if serialize_json(&envelope)? != bytes {
            return Err(invalid_data(
                "Compare-result index contains non-canonical or unknown fields",
            ));
        }
        validate_index_envelope(&envelope)?;
        Ok(envelope)
    }

    fn write_index_locked(&self, envelope: &IndexEnvelope) -> std::io::Result<()> {
        validate_index_envelope(envelope)?;
        match write_staged(&self.root, &index_path(), &serialize_json(envelope)?, false) {
            Ok(()) => Ok(()),
            Err(_)
                if self.read_index_locked().is_ok_and(|visible| {
                    visible.state.generation == envelope.state.generation
                        && visible.checksum == envelope.checksum
                }) =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn read_result_locked(
        &self,
        identity: &CompareIdentity,
        expected_checksum: Option<&str>,
        identical_rows: Option<&mut IdenticalIndex>,
    ) -> std::io::Result<CompareResultArtifact> {
        let result = read_result_artifact(
            &self.root,
            &result_path(&identity.result_id)?,
            expected_checksum,
            identical_rows,
        )?;
        if result.identity != *identity {
            return Err(invalid_data(format!(
                "Compare artifact '{}' does not match its indexed identity",
                identity.result_id
            )));
        }
        Ok(result)
    }

    fn clean_staging_files_locked(&self) -> std::io::Result<()> {
        self.clean_staging_in_directory(&root_directory(), "")?;
        self.clean_staging_in_directory(&result_directory(), RESULT_DIRECTORY_NAME)
    }

    /// Removes the artifacts of publications whose index write never committed, and returns any
    /// unindexed artifact that failed validation and was set aside instead.
    fn clean_unindexed_artifacts_locked(
        &self,
        invalid: InvalidUnindexedArtifact,
    ) -> std::io::Result<Vec<SetAsideCompareResult>> {
        let index = self.read_index_locked()?;
        let indexed_names = index
            .state
            .results
            .keys()
            .map(|result_id| result_file_name(result_id))
            .collect::<HashSet<_>>();
        let mut set_aside = Vec::new();
        for name in self.root.read_directory_names(&result_directory())? {
            if indexed_names.contains(name.as_str()) {
                continue;
            }
            let Some(result_id) = parse_result_file_name(name.as_str()) else {
                return Err(invalid_data(format!(
                    "unexpected entry '{}' in the Compare-result artifact directory",
                    name.as_str()
                )));
            };
            let path = result_path(result_id)?;
            let opened = self.root.open_read(&path)?;
            let validated =
                read_result_artifact(&self.root, &path, None, None).and_then(|orphan| {
                    if orphan.identity.result_id == result_id {
                        Ok(())
                    } else {
                        Err(invalid_data(format!(
                            "uncommitted Compare artifact '{result_id}' contains result '{}'",
                            orphan.identity.result_id
                        )))
                    }
                });
            match validated {
                Ok(()) => {
                    self.root.remove_open_file(&path, &opened)?;
                    self.root.sync_parent(&path)?;
                }
                Err(error)
                    if invalid == InvalidUnindexedArtifact::SetAside
                        && error.kind() == std::io::ErrorKind::InvalidData =>
                {
                    drop(opened);
                    set_aside.push(SetAsideCompareResult {
                        result_id: result_id.to_string(),
                        job_name: None,
                        reason: error.to_string(),
                        moved_to: self.set_aside_artifact_locked(result_id)?,
                    });
                }
                Err(error) => return Err(error),
            }
        }
        Ok(set_aside)
    }

    /// Moves a result's artifact into `set-aside/` without replacing anything already there, and
    /// returns where it went, or `None` when there was no artifact to move.
    fn set_aside_artifact_locked(&self, result_id: &str) -> std::io::Result<Option<PathBuf>> {
        let source = result_path(result_id)?;
        match self.root.open_read(&source) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        self.root.create_directory_all(&set_aside_directory())?;
        for attempt in 0..SET_ASIDE_NAME_ATTEMPTS {
            let destination = set_aside_path(result_id, attempt)?;
            match self.root.rename_noreplace(&source, &destination) {
                Ok(()) => {
                    self.root.sync_parent(&destination)?;
                    self.root.sync_parent(&source)?;
                    return Ok(Some(self.root.display_path().join(destination.as_str())));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("no free name to set aside Compare result '{result_id}'"),
        ))
    }

    fn clean_staging_in_directory(
        &self,
        directory: &RootRelativeDir,
        prefix: &str,
    ) -> std::io::Result<()> {
        for name in self.root.read_directory_names(directory)? {
            if !name.as_str().starts_with(TEMP_PREFIX) {
                continue;
            }
            let relative = if prefix.is_empty() {
                name.as_str().to_string()
            } else {
                format!("{prefix}/{}", name.as_str())
            };
            let relative = RootRelativePath::new(relative)
                .expect("typed directory and entry names compose into a relative path");
            let opened = self.root.open_read(&relative)?;
            self.root.remove_open_file(&relative, &opened)?;
            self.root.sync_parent(&relative)?;
        }
        Ok(())
    }

    fn validate_root_inventory_locked(&self) -> std::io::Result<()> {
        for name in self.root.read_directory_names(&root_directory())? {
            match name.as_str() {
                INDEX_FILE_NAME
                | LOCK_FILE_NAME
                | RESULT_DIRECTORY_NAME
                | SET_ASIDE_DIRECTORY_NAME => {}
                unexpected => {
                    return Err(invalid_data(format!(
                        "unexpected entry '{unexpected}' in the Compare-result store"
                    )))
                }
            }
        }
        Ok(())
    }
}

/// Whether a failure to read a stored result describes that result's evidence, rather than this
/// machine's ability to read it.
///
/// Only those are set aside: a permission or device error says nothing about the evidence, and
/// removing a result from the index over one would discard a result that may be intact.
fn condemns_stored_result(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::InvalidData | std::io::ErrorKind::NotFound
    )
}

fn describe_rejection(result_id: &str, error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        format!(
            "its artifact '{RESULT_DIRECTORY_NAME}/{}' is missing",
            result_file_name(result_id)
        )
    } else {
        error.to_string()
    }
}
