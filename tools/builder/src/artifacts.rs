use builder_core::{ArtifactSourceKind, BuildError, BuildResult};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn require_single_pair<'a>(
    first: &'a [PathBuf],
    second: &'a [PathBuf],
    label: &str,
) -> BuildResult<Option<(&'a Path, &'a Path)>> {
    match (first, second) {
        ([], []) => Ok(None),
        ([first], [second]) => Ok(Some((first, second))),
        _ => Err(BuildError::new(format!(
            "{label} must contain exactly one real .app and one real .dmg; found {} app bundle(s) and {} disk image(s)",
            first.len(),
            second.len()
        ))),
    }
}

pub(crate) fn direct_file_name(path: &Path, label: &str) -> BuildResult<PathBuf> {
    path.file_name()
        .map(PathBuf::from)
        .ok_or_else(|| BuildError::new(format!("{label} has no file name: {}", path.display())))
}

pub(crate) fn require_real_entry(
    path: &Path,
    expected: ArtifactSourceKind,
    label: &str,
) -> BuildResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        BuildError::new(format!(
            "failed to inspect {label} {}: {error}",
            path.display()
        ))
    })?;
    if metadata_is_link_or_reparse(&metadata) || !metadata_matches_kind(&metadata, expected) {
        return Err(BuildError::new(format!(
            "{label} must be a real {:?}: {}",
            expected,
            path.display()
        )));
    }
    Ok(())
}

pub(crate) fn validate_existing_macos_installer(
    destination: &Path,
    label: &str,
) -> BuildResult<bool> {
    let Some(entries) = real_directory_entries(destination, label)? else {
        return Ok(false);
    };
    let mut apps = 0usize;
    let mut images = 0usize;
    for (path, metadata) in entries {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                BuildError::new(format!(
                    "{label} contains a non-UTF-8 entry: {}",
                    path.display()
                ))
            })?;
        if name.ends_with(".app") {
            if !metadata.is_dir() {
                return Err(BuildError::new(format!(
                    "{label} .app entry must be a real directory: {}",
                    path.display()
                )));
            }
            apps += 1;
        } else if name.ends_with(".dmg") {
            if !metadata.is_file() {
                return Err(BuildError::new(format!(
                    "{label} .dmg entry must be a real file: {}",
                    path.display()
                )));
            }
            images += 1;
        }
    }
    if apps != 1 || images != 1 {
        return Err(BuildError::new(format!(
            "{label} must contain exactly one real direct .app and one real direct .dmg; found {apps} app bundle(s) and {images} disk image(s): {}",
            destination.display()
        )));
    }
    Ok(true)
}

fn real_directory_entries(
    directory: &Path,
    label: &str,
) -> BuildResult<Option<Vec<(PathBuf, fs::Metadata)>>> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(BuildError::new(format!(
                "failed to inspect {label} {}: {error}",
                directory.display()
            )))
        }
    };
    if metadata_is_link_or_reparse(&metadata) || !metadata.is_dir() {
        return Err(BuildError::new(format!(
            "{label} must be a managed real directory: {}",
            directory.display()
        )));
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| {
        BuildError::new(format!(
            "failed to read {label} {}: {error}",
            directory.display()
        ))
    })? {
        let entry = entry.map_err(|error| {
            BuildError::new(format!(
                "failed to read {label} entry in {}: {error}",
                directory.display()
            ))
        })?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            BuildError::new(format!(
                "failed to inspect {label} entry {}: {error}",
                path.display()
            ))
        })?;
        if metadata_is_link_or_reparse(&metadata) {
            return Err(BuildError::new(format!(
                "{label} contains a direct link or reparse point: {}",
                path.display()
            )));
        }
        entries.push((path, metadata));
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(Some(entries))
}

pub(crate) fn direct_entries_with_suffix(
    directory: &Path,
    suffix: &str,
    expect_directory: bool,
) -> BuildResult<Vec<PathBuf>> {
    let container = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(BuildError::new(format!(
                "failed to inspect artifact container {}: {error}",
                directory.display()
            )))
        }
    };
    if !container.is_dir() || metadata_is_link_or_reparse(&container) {
        return Err(BuildError::new(format!(
            "artifact container is not a real directory: {}",
            directory.display()
        )));
    }
    let mut matches = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| {
        BuildError::new(format!("failed to read {}: {error}", directory.display()))
    })? {
        let entry = entry.map_err(|error| {
            BuildError::new(format!(
                "failed to read {} entry: {error}",
                directory.display()
            ))
        })?;
        let path = entry.path();
        let matches_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(suffix));
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            BuildError::new(format!("failed to inspect {}: {error}", path.display()))
        })?;
        if matches_name {
            let expected = if expect_directory {
                ArtifactSourceKind::Directory
            } else {
                ArtifactSourceKind::File
            };
            if metadata_is_link_or_reparse(&metadata) || !metadata_matches_kind(&metadata, expected)
            {
                return Err(BuildError::new(format!(
                    "artifact candidate must be a real {:?}: {}",
                    expected,
                    path.display()
                )));
            }
            matches.push(path);
        }
    }
    matches.sort();
    Ok(matches)
}

pub(crate) fn direct_candidate_paths(directory: &Path, suffix: &str) -> BuildResult<Vec<PathBuf>> {
    let container = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(BuildError::new(format!(
                "failed to inspect artifact container {}: {error}",
                directory.display()
            )))
        }
    };
    if !container.is_dir() || metadata_is_link_or_reparse(&container) {
        return Err(BuildError::new(format!(
            "artifact container is not a real directory: {}",
            directory.display()
        )));
    }
    let mut matches = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| {
        BuildError::new(format!("failed to read {}: {error}", directory.display()))
    })? {
        let entry = entry.map_err(|error| {
            BuildError::new(format!(
                "failed to read {} entry: {error}",
                directory.display()
            ))
        })?;
        let path = entry.path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(suffix))
        {
            matches.push(path);
        }
    }
    matches.sort();
    Ok(matches)
}

fn metadata_matches_kind(metadata: &fs::Metadata, kind: ArtifactSourceKind) -> bool {
    match kind {
        ArtifactSourceKind::File => metadata.is_file(),
        ArtifactSourceKind::Directory => metadata.is_dir(),
    }
}

#[cfg(windows)]
fn metadata_is_link_or_reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn metadata_is_link_or_reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

pub(crate) fn installer_version(runtime: &builder_core::Runtime) -> BuildResult<String> {
    let value = runtime.capture(
        "node",
        ["-p", "require('./Dev/src-tauri/tauri.conf.json').version"],
        runtime.root(),
        &[],
    )?;
    let version = value.trim();
    if version.is_empty()
        || version == "undefined"
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
    {
        return Err(BuildError::new("Invalid SyncDash bundle version"));
    }
    Ok(version.to_owned())
}

pub(crate) fn require_fresh_file(path: &Path, start: std::time::SystemTime) -> BuildResult<()> {
    require_real_entry(path, ArtifactSourceKind::File, "built file")?;
    let meta = fs::symlink_metadata(path).map_err(|e| BuildError::new(e.to_string()))?;
    if meta.len() == 0
        || meta
            .modified()
            .map_err(|e| BuildError::new(e.to_string()))?
            < start
    {
        return Err(BuildError::new(format!(
            "Expected a fresh, nonempty file at {}",
            path.display()
        )));
    }
    Ok(())
}

// Tier builds on a Mac can run without Node. The release audit checks the bytes
// against Vite, while this preflight rejects a partial checkout before compilation.
pub(crate) fn require_committed_dist(runtime: &builder_core::Runtime) -> BuildResult<()> {
    let dir = runtime.path("dist");
    runtime.require_directory(&dir, "committed frontend output")?;
    if !runtime.dry_run() {
        verify_webviews(&dir)?;
    }
    Ok(())
}

pub(crate) fn verify_webviews(dir: &Path) -> BuildResult<()> {
    require_real_entry(dir, ArtifactSourceKind::Directory, "webview root")?;
    require_real_entry(
        &dir.join("assets"),
        ArtifactSourceKind::Directory,
        "webview assets",
    )?;
    for name in [
        "index.html",
        "progress.html",
        "assets/main.js",
        "assets/progress.js",
        "assets/shared.css",
        "assets/shared.js",
        "assets/vendor.js",
        "assets/modulepreload-polyfill.js",
    ] {
        let path = dir.join(name);
        require_real_entry(&path, ArtifactSourceKind::File, "webview file")?;
        if fs::metadata(&path)
            .map_err(|e| BuildError::new(e.to_string()))?
            .len()
            == 0
        {
            return Err(BuildError::new(format!("Empty webview file: {name}")));
        }
    }
    Ok(())
}
