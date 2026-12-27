//! SFTP v3 metadata rules apply to both connection types and resumed writes.
use super::{VMeta, VfsEntryKind, VfsError, VfsErrorKind, VfsResult};
use russh_sftp::protocol::FileAttributes;

/// An attributes packet that asserts NOTHING. Never use `FileAttributes::default()`
/// for setstat: that crate's Default is `size: Some(0), uid/gid: Some(0),
/// permissions: Some(0o777|DIR), mtime: Some(0)` — sent as-is it TRUNCATES the file
/// to zero and clobbers its owner and mode. Found the hard way: a live apply landed
/// every file at 0 bytes after a "successful" rename.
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
