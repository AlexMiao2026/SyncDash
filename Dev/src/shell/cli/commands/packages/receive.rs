//! Publish an uploaded package only after its complete stdin stream arrives.

use std::io::{Error, ErrorKind, Read};
use std::path::Path;

use crate::cli::args::Cmd;
use syncdash::foundation::path::RootRelativePath;
use syncdash::fs::local_root::LocalRoot;

pub(super) fn execute(command: Cmd) -> std::io::Result<i32> {
    match command {
        Cmd::Recv {
            path,
            expected_bytes,
        } => {
            let n = receive(&path, expected_bytes, std::io::stdin().lock())?;
            eprintln!("received {n} bytes -> {}", path.display());
            Ok(0)
        }
        _ => unreachable!("receive handler received another command"),
    }
}

fn receive(path: &Path, expected_bytes: Option<u64>, input: impl Read) -> std::io::Result<u64> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let file = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid package filename"))?;
    let relative = RootRelativePath::try_from(file)
        .map_err(|e| Error::new(ErrorKind::InvalidInput, e.to_string()))?;
    let root = LocalRoot::create(parent.to_path_buf())?;
    let mut stage = root.create_staged(&relative)?;
    restrict_package_access(&stage)?;
    // One byte beyond the advertised size distinguishes a complete upload from a prefix.
    let limit = expected_bytes.unwrap_or(u64::MAX).saturating_add(1);
    let n = stage.write_all_from(&mut input.take(limit))?;
    if let Some(expected) = expected_bytes {
        if n != expected {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("expected {expected} package bytes, received {n}"),
            ));
        }
    }
    stage.commit_noreplace()?;
    Ok(n)
}

#[cfg(unix)]
fn restrict_package_access(
    stage: &syncdash::fs::local_root::LocalStagedFile,
) -> std::io::Result<()> {
    stage.set_mode(0o600)
}

#[cfg(windows)]
fn restrict_package_access(_: &syncdash::fs::local_root::LocalStagedFile) -> std::io::Result<()> {
    // The Windows peer receives in the user's home and inherits its ACL.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_uploads_never_publish_or_replace_a_package() {
        let token = syncdash::foundation::token::random_token_128().unwrap();
        let dir = std::env::temp_dir().join(format!("syncdash-recv-{token}"));
        let path = dir.join("package.tar");
        for expected in [3, 5] {
            let err = receive(&path, Some(expected), &b"data"[..]).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        }
        assert_eq!(receive(&path, Some(4), &b"data"[..]).unwrap(), 4);
        assert!(receive(&path, None, &b"other"[..]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"data");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
