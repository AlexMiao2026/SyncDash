//! SFTP v3 metadata rules apply to both connection types and resumed writes.
use super::{VMeta, VfsEntryKind, VfsError, VfsErrorKind, VfsResult};
use russh_sftp::protocol::FileAttributes;

/// Never send `FileAttributes::default()` to setstat. It supplies zero size, UID, GID and mtime
/// plus `0o777|DIR` permissions, truncating files and changing ownership and mode.
pub(super) fn attrs_none() -> FileAttributes {
    FileAttributes {
        size: None,
        uid: None,
        user: None,
        gid: None,
        group: None,
        permissions: None,
        atime: None,
        mtime: None,
    }
}

pub(super) fn meta_of(a: &FileAttributes) -> VfsResult<VMeta> {
    use russh_sftp::protocol::FileType;
    let kind = match a.file_type() {
        FileType::Dir => VfsEntryKind::Directory,
        FileType::Symlink => VfsEntryKind::Symlink,
        FileType::File => VfsEntryKind::File,
        FileType::Other => {
            return Err(VfsError::unsupported(
                "missing or unsupported SFTP file type",
            ))
        }
    };
    let size = match (kind, a.size) {
        (VfsEntryKind::File, None) => {
            return Err(VfsError::new(
                VfsErrorKind::Protocol,
                "SFTP file has no size",
            ))
        }
        (_, size) => size.unwrap_or_default(),
    };
    let seconds = a.mtime.ok_or_else(|| {
        VfsError::new(
            VfsErrorKind::Protocol,
            "SFTP entry has no modification time",
        )
    })?;
    Ok(VMeta {
        kind,
        size,
        mtime_ms: i64::from(seconds) * 1000,
        mode: a.permissions.map(|p| p & 0o7777),
        file_id: None,
        link: None,
    })
}

pub(super) fn seconds(ms: i64) -> VfsResult<u32> {
    u32::try_from(ms.div_euclid(1000))
        .map_err(|_| VfsError::unsupported("timestamp outside the SFTP v3 range"))
}
