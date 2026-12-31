//! Apply retains immutable details and an append-only JSONL index. Compare keeps only an index
//! record. Reject corrupt records and ambiguous paths before display or cleanup.

mod codec;
pub mod connections;
mod migration;
mod model;
mod paths;
mod recording;
mod relocation;
mod repository;
mod retention;
mod storage;

pub use migration::validate_log_dir;
pub use model::{
    LatestRunRecord, LogArtifactKind, RunArtifacts, RunJobBinding, RunKind, RunRecord, RunSubject,
};
pub use paths::logs_dir;
pub use recording::{compare_summary, Recorder};
pub use relocation::{migrate_log_dir, validate_log_dir_change, MigrateReport};
pub use repository::{
    artifact_lines, history, history_merged, history_merged_for_registered_job, latest_by_job,
    with_validated_reveal_target,
};
pub use retention::{prune, prune_log_dir};

#[cfg(test)]
mod tests;
