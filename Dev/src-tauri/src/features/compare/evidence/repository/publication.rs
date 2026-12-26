//! Atomic durable publication of a verified Compare result.

use std::sync::Arc;

use super::super::model::error::CompareResultRepositoryError;
use super::super::model::result::{SuccessfulComparePublication, SuccessfulCompareResult};
use super::super::model::verification::CompareVerificationTicket;
use super::super::persistence;
use super::{storage_error, CompareResultRepository};

impl CompareResultRepository {
    pub(crate) fn publish_successful_version(
        &self,
        verification: &CompareVerificationTicket,
        version: SuccessfulCompareResult,
    ) -> Result<SuccessfulComparePublication, CompareResultRepositoryError> {
        let mut store = self.store.lock().unwrap();
        store.validate_successful_publication(verification, &version.owner.identity)?;
        let (artifact, job_name) = version.into_artifact();
        let persisted = match &self.persistence {
            Some(persistence) => persistence
                .publish(store.persistence_generation, artifact, &job_name)
                .map_err(|error| {
                    storage_error("Cannot retain the successful Compare result", error)
                })?,
            None => {
                let (_, identical_rows) =
                    syncdash::pipeline::compare::evidence::evidence_with_identical_rows(
                        &artifact.source,
                        &artifact.target,
                        &artifact.plan.operations,
                        &artifact.compare_options,
                    );
                persistence::PersistedPublication {
                    generation: store.persistence_generation.checked_add(1).ok_or_else(|| {
                        CompareResultRepositoryError::Storage(
                            "The in-memory Compare-result generation is exhausted".to_string(),
                        )
                    })?,
                    version: Arc::new(artifact.into_version(identical_rows)),
                }
            }
        };
        store.commit_successful_publication(
            verification,
            persisted.version,
            job_name,
            persisted.generation,
        )
    }
}
