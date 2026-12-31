//! One advisory lock serializes registry mutations. Direct-path CLI reads decode without
//! persisting identity.

mod codec;
mod migration;
mod mutation;
mod registry;
mod sample;
mod types;

pub use mutation::{
    delete_job, save_job, seed_job_file, swap_job_roots, update_job_root, SeedOutcome,
};
pub(crate) use registry::check_new_job_name;
pub use registry::{
    file_schema, file_schema_named, load, load_all, load_by_id, load_named, resolve_path,
};
pub use sample::SAMPLE;
pub use types::{DeletedJob, JobMutationEffect, JobRootField, JobRootMutation, SavedJob};
