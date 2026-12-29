//! A receipt only describes expected bytes. Reopen through the selected
//! root, validate parent kinds and authenticate both the live name and the
//! retained payload. A matching size and timestamp alone never suffice.

use super::{invalid, Pair};
use crate::foundation::{
    names::{APP_DIR, VERSION_STORE_DIR},
    path::{parent, RootRelativePath},
};
use crate::fs::vfs::{local::LocalVfs, VMeta, Vfs, VfsEntryKind};
use crate::model::{
    digest::Blake3Digest,
    plan::Side,
    undo::{Change, Image, Retained},
};
use std::io::{self, Read};

pub(super) fn root<'a>(pair: Pair<'a>, side: &Side) -> &'a dyn Vfs {
    match side {
        Side::Source => pair.source.as_ref(),
        Side::Target => pair.target.as_ref(),
    }
}

pub(super) fn recovery_path(session: &str, path: &str) -> String {
    format!("{APP_DIR}/restore/undo-{session}/{path}")
}

pub(super) fn inspect(vfs: &dyn Vfs, path: &str) -> io::Result<Option<VMeta>> {
    vfs.validate_absent_path(path)?;
    for (i, _) in path.match_indices('/') {
        match vfs.stat(&path[..i])? {
            Some(meta) if meta.kind == VfsEntryKind::Directory => {}
            None => return Ok(None),
            _ => return Err(invalid("A parent is a link or is no longer a directory")),
        }
    }
    Ok(vfs.stat(path)?)
}

pub(super) fn parents(
    vfs: &dyn Vfs,
    path: &str,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    vfs.validate_absent_path(path)?;
    if let Some(dir) = parent(path) {
        match inspect(vfs, dir)? {
            None => {
                check()?;
                vfs.mkdir_all(dir)?;
                if !inspect(vfs, dir)?.is_some_and(|m| m.kind == VfsEntryKind::Directory) {
                    return Err(invalid("Could not prepare the destination directory"));
                }
            }
            Some(meta) if meta.kind == VfsEntryKind::Directory => {}
            _ => return Err(invalid("The destination parent changed")),
        }
    }
    Ok(())
}

pub(super) fn stream(
    mut input: impl Read,
    size: u64,
    digest: &Blake3Digest,
    mut consume: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; size.clamp(1, 512 * 1024) as usize];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        if hasher.count() > size {
            return Err(invalid("File grew during recovery"));
        }
        consume(&buf[..n])?;
    }
    if hasher.count() != size || hasher.finalize().to_hex().as_str() != digest.as_str() {
        return Err(invalid("File contents changed or are incomplete"));
    }
    Ok(())
}

pub(super) fn matches(vfs: &dyn Vfs, path: &str, image: &Image) -> io::Result<bool> {
    let Some(meta) = inspect(vfs, path)? else {
        return Ok(false);
    };
    match image {
        Image::Link { target } => {
            if meta.kind != VfsEntryKind::Symlink || vfs.read_link(path)? != *target {
                return Ok(false);
            }
        }
        Image::File {
            digest,
            size,
            mtime_ms,
            mode,
        } => {
            let tolerance = if vfs.caps().protocol == "sftp" || mtime_ms.rem_euclid(1000) == 0 {
                1000
            } else {
                1
            };
            if meta.kind != VfsEntryKind::File
                || meta.size != *size
                || meta.mtime_ms.div_euclid(tolerance) != mtime_ms.div_euclid(tolerance)
                || (vfs.caps().unix_mode.yes() && mode.is_some() && meta.mode != *mode)
            {
                return Ok(false);
            }
            if let Some(proof) = vfs.file_proof(path, *size, false, &mut |_| Ok(()))? {
                if proof.full != *digest {
                    return Ok(false);
                }
            } else if let Err(error) = stream(vfs.open_read(path)?, *size, digest, |_| Ok(())) {
                if error.kind() == io::ErrorKind::InvalidData {
                    return Ok(false);
                }
                return Err(error);
            }
        }
    }
    Ok(inspect(vfs, path)?.is_some_and(|after| {
        meta.size == after.size
            && meta.mtime_ms == after.mtime_ms
            && meta.kind == after.kind
            && meta.file_id == after.file_id
            && meta.mode == after.mode
    }))
}

fn retained(
    vfs: &dyn Vfs,
    path: &str,
    image: &Image,
    consume: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let meta =
        inspect(vfs, path)?.ok_or_else(|| invalid("The original is missing from storage"))?;
    match image {
        Image::File { size, digest, .. }
            if meta.kind == VfsEntryKind::File && meta.size == *size =>
        {
            stream(vfs.open_read(path)?, *size, digest, consume)
        }
        Image::Link { target }
            if meta.kind == VfsEntryKind::Symlink && vfs.read_link(path)? == *target =>
        {
            Ok(())
        }
        _ => Err(invalid("The retained original changed")),
    }
}

pub(super) fn original(
    pair: Pair<'_>,
    change: &Change,
    image: &Image,
    store: &Retained,
    mut consume: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let vfs = root(pair, &change.side);
    let rel = change.path.as_str();
    match store {
        Retained::MoveHold { name } => {
            let digest = blake3::hash(rel.as_bytes()).to_hex();
            let prefix = format!(
                "{}move.{}.",
                crate::foundation::names::TEMP_PREFIX,
                &digest.as_str()[..16]
            );
            let (pid, id) = name
                .as_str()
                .strip_prefix(&prefix)
                .and_then(|s| s.split_once('.'))
                .ok_or_else(|| invalid("Invalid move hold"))?;
            if pid.parse::<u32>().is_err() || id.parse::<u64>().is_err() {
                return Err(invalid("Invalid move hold"));
            }
            let path = match parent(rel) {
                Some(dir) => format!("{dir}/{}", name.as_str()),
                None => name.as_str().to_owned(),
            };
            retained(vfs, &path, image, consume)
        }
        Retained::Trash { batch } => retained(
            vfs,
            &format!("{APP_DIR}/trash/{batch}/{rel}"),
            image,
            consume,
        ),
        Retained::LocalTrash { batch } => {
            if pair.job.shared_history || vfs.local_root().is_none() {
                return Err(invalid(
                    "A shared undo cannot read this device's private trash",
                ));
            }
            let trash = LocalVfs::open(crate::store::trash::trash_root())?;
            retained(
                &trash,
                &format!("{batch}/{}/{rel}", change.side.as_str()),
                image,
                consume,
            )
        }
        Retained::Version { id } => {
            if !id
                .as_str()
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'-')
            {
                return Err(invalid("Invalid version reference"));
            }
            let path = format!("{VERSION_STORE_DIR}/{}/files/{rel}", id.as_str());
            if inspect(vfs, &path)?.is_some() {
                return retained(vfs, &path, image, consume);
            }
            let Image::File { size, digest, .. } = image else {
                return Err(invalid("Missing link version"));
            };
            let local = vfs.local_root().ok_or_else(|| {
                invalid(
                    "Missing whole-file version. Inspect the original device for a reverse delta",
                )
            })?;
            let mut hash = blake3::Hasher::new();
            crate::store::version::replay_delta(local, id, &change.path, |chunk| {
                hash.update(chunk);
                if hash.count() > *size {
                    return Err(invalid("Oversized version"));
                }
                consume(chunk)
            })?;
            if hash.count() != *size || hash.finalize().to_hex().as_str() != digest.as_str() {
                return Err(invalid(
                    "Reconstructed version does not match the reviewed original",
                ));
            }
            Ok(())
        }
    }
}

pub(super) fn validate_path(vfs: &dyn Vfs, path: &RootRelativePath) -> io::Result<()> {
    use crate::foundation::names::{is_internal_artifact_path, windows_name_fault};
    let lower = RootRelativePath::new(path.as_str().to_lowercase()).map_err(io::Error::other)?;
    if is_internal_artifact_path(path)
        || is_internal_artifact_path(&lower)
        || path
            .as_str()
            .split('/')
            .any(|p| p.eq_ignore_ascii_case(VERSION_STORE_DIR))
        || (vfs.caps().name_rules == crate::fs::vfs::NameRules::Windows
            && windows_name_fault(path.as_str()).is_some())
    {
        return Err(invalid(
            "An undo path is reserved or invalid on this device",
        ));
    }
    Ok(vfs.validate_absent_path(path.as_str())?)
}
