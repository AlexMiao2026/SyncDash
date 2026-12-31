//! Compare records one reason per operation. Mirror makes the target match the source. Sync uses
//! the last agreement for two-way merges. Enrich preserves target-only entries. `matching` and
//! `planning` decide operations independently of the desktop evidence view.

mod conflicts;
mod entries;
pub mod evidence;
mod matching;
mod planning;
mod policy;

pub use conflicts::{conflict_name, is_conflict_copy};
pub(crate) use matching::{files_equal, matches_archive, mtime_outside_window, PathScope};
pub use planning::compare;
pub(crate) use planning::offer_resolutions;
pub(crate) use planning::order_operations;
pub use policy::{CompareOptions, ConflictPolicy, MTIME_SLACK_MS};

#[cfg(test)]
mod tests;
