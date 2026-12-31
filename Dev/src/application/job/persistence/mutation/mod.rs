//! Registry mutations share a directory lock and identity and revision checks. Publish file
//! changes through staged writes.

mod delete;
mod fence;
mod roots;
mod save;
mod seed;

#[cfg(test)]
mod tests;

pub use delete::delete_job;
pub use roots::{swap_job_roots, update_job_root};
pub use save::save_job;
pub use seed::{seed_job_file, SeedOutcome};
