//! Serialized repository facade coordinating execution state and durable evidence.

mod error;
mod exact;
mod mutation;
mod publication;
mod query;
mod storage;
pub(crate) mod validation;
mod verification;

#[cfg(test)]
mod tests;

use std::sync::Mutex;

use super::model::error::CompareResultRepositoryError;
use super::model::set_aside::SetAsideCompareResult;
use super::persistence::{CompareResultPersistence, LoadedCompareResults};
use super::state::CompareResultStore;

use self::error::storage_error;

pub(crate) struct CompareResultRepository {
    store: Mutex<CompareResultStore>,
    persistence: Option<CompareResultPersistence>,
}

pub(crate) enum CompareWorkspaceJobState {
    Current { job_name: String },
    ConfigurationChanged,
    Deleted,
}

pub(crate) enum CompareResultForgetOutcome {
    Forgotten { cleanup_warning: Option<String> },
    AlreadyForgotten,
}

#[cfg(test)]
impl Default for CompareResultRepository {
    fn default() -> Self {
        Self::in_memory()
    }
}

impl CompareResultRepository {
    /// Opens this machine's retained results. A stored result that fails validation does not fail
    /// the opening: it is set aside, and the caller is handed each one to report.
    pub(crate) fn open_default(
    ) -> Result<(Self, Vec<SetAsideCompareResult>), CompareResultRepositoryError> {
        let (persistence, loaded) = CompareResultPersistence::open_default()
            .map_err(|error| storage_error("Cannot open durable Compare results", error))?;
        Ok(Self::with_persistence(persistence, loaded))
    }

    fn with_persistence(
        persistence: CompareResultPersistence,
        mut loaded: LoadedCompareResults,
    ) -> (Self, Vec<SetAsideCompareResult>) {
        let set_aside = std::mem::take(&mut loaded.set_aside);
        let repository = Self {
            store: Mutex::new(CompareResultStore::from_loaded(loaded)),
            persistence: Some(persistence),
        };
        (repository, set_aside)
    }

    #[cfg(test)]
    fn in_memory() -> Self {
        Self {
            store: Mutex::new(CompareResultStore::empty()),
            persistence: None,
        }
    }

    #[cfg(test)]
    fn open_at(
        path: std::path::PathBuf,
    ) -> Result<(Self, Vec<SetAsideCompareResult>), CompareResultRepositoryError> {
        let (persistence, loaded) = CompareResultPersistence::open_at(path)
            .map_err(|error| storage_error("Cannot open durable Compare results", error))?;
        Ok(Self::with_persistence(persistence, loaded))
    }
}
