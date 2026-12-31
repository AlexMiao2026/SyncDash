//! Listings and staged writes must report identical mtime, mode and file IDs. `fs::meta` owns mode
//! and ID encoding.

use super::super::{VMeta, VfsEntryKind};

pub(super) fn meta_of(metadata: &cap_primitives::fs::Metadata) -> VMeta {
    let kind = if metadata.is_symlink() {
        VfsEntryKind::Symlink
    } else if metadata.is_dir() {
        VfsEntryKind::Directory
    } else {
        VfsEntryKind::File
    };
    VMeta {
        kind,
        size: metadata.len(),
        mtime_ms: metadata_mtime_ms(metadata),
        mode: crate::fs::meta::capability_unix_mode(metadata),
        file_id: crate::fs::meta::capability_file_id(metadata),
        link: None,
    }
}

pub(super) fn metadata_mtime_ms(metadata: &cap_primitives::fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .map(|time| crate::foundation::time::systime_ms(time.into_std()))
        .unwrap_or(0)
}
