//! Shared persisted types and codecs belong here. Engine policy stays with the consumers.

pub mod chunk;
pub mod digest;
pub mod event;
pub mod plan;
pub mod table;
pub(crate) mod undo;
