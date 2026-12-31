//! User mutations go through `local_root` to confine every path segment to a retained descriptor.
//! SFTP and peer execution share `ssh`. A watch event may trigger Compare but cannot replace a
//! verified snapshot.

pub mod chunk;
pub mod local_root;
pub mod lock;
pub mod meta;
pub mod ssh;
pub mod staged;
pub mod vfs;
pub mod watch;
