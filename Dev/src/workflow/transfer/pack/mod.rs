//! `syncdash::transfer::pack` writes the plan, payloads and manifest in protocol order. Validate
//! the entire archive and stage verified payloads before delegating to Apply.

mod application;
mod creation;
mod format;

pub use application::apply_pack;
pub use creation::pack;
pub(crate) use creation::pack_to_open_file;
pub use format::{Manifest, PackSummary, PayloadEntry, PACK_VERSION};
