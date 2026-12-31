//! With `versioning = true`, both clients can recover originals from `<root>/.version_syncDash/`.
//! Each `index.jsonl` row records ID, `ts_ms`, host, operations, preserved count and bytes. Under
//! `<id>/`, `plan.jsonl` records executed operations and `manifest.json` maps paths to payloads,
//! hashes, original mtime and mode.
//!
//! `files/<rel>` holds whole originals. Eligible overwrites from 4 MiB through 1 GiB use
//! `rdelta/<rel>` for FastCDC chunks missing from the current file. Restore verifies the base hash
//! and reconstructed original hash.

mod content;
mod model;
mod owned;
pub(crate) mod repair;
mod restore;
mod retention;
mod writer;

#[cfg(test)]
mod tests;

pub use model::{PreservedEntry, VersionIndexEntry, VersionManifest, VersionPayloadKind};
pub(crate) use owned::review_owned;
pub(crate) use restore::replay_delta;
pub use restore::restore;
pub(crate) use retention::{index_digest, unlist_verified};
pub use retention::{list, prune};
pub use writer::VersionWriter;
