//! `syncdash::job` owns one TOML file per registered job, its revision and atomic persistence.
//! Both shells share the same validation, presets and execution policy.

pub mod junk;
pub mod rigor;
pub mod territory;

mod model;
mod persistence;
mod policy;
mod revision;

pub use model::{Job, SingleTargetJob, SCHEMA};
pub(crate) use persistence::check_new_job_name;
pub use persistence::{
    delete_job, file_schema, file_schema_named, load, load_all, load_by_id, load_named,
    resolve_path, save_job, swap_job_roots, update_job_root, DeletedJob, JobMutationEffect,
    JobRootField, JobRootMutation, SavedJob, SAMPLE,
};
pub use policy::validate_root_pair;
pub use revision::config_revision;
