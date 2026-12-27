use crate::artifacts::{installer_version, require_fresh_file, require_real_entry};
use crate::processes::require_installer_processes_stopped;
use crate::project::{parent_directory, release_dir, windows_installer_home, PROJECT_NAME};
use builder_core::{ArtifactSourceKind, BuildError, BuildResult, Runtime};
use std::fs;
use std::path::Path;
use std::time::SystemTime;

pub(crate) fn build_windows_installer(
    runtime: &Runtime,
    tauri_root: &Path,
    environment: &[(String, Option<String>)],
) -> BuildResult<()> {
    runtime.total(|| {
        let start = SystemTime::now();
        runtime.phase("INSTALLER - Vite bundle + exe + NSIS setup", || {
            runtime.run(
                "npx",
                ["tauri", "build", "--bundles", "nsis", "--", "--locked"],
                tauri_root,
                environment,
            )
        })?;
        let dir = release_dir(runtime).join("bundle/nsis");
        // Builder records this lookup for its install receipt. Keep the same validation
        // for a package requested on its own, when no receipt is being captured.
        let setup = runtime.newest_entry(&dir, "-setup.exe")?;
        if !runtime.dry_run() {
            let arch = match std::env::consts::ARCH {
                "x86_64" => "x64",
                "aarch64" => "arm64",
                "x86" => "x86",
                _ => return Err(BuildError::new("Unsupported NSIS architecture")),
            };
            validate_setup(&setup, &installer_version(runtime)?, arch, start)?;
        }
        let name = setup
            .file_name()
            .ok_or_else(|| BuildError::new("Missing setup file name"))?;
        require_installer_processes_stopped(runtime)?;
        let destination = windows_installer_home(runtime).join(name);
        runtime.wait_unlocked(&destination)?;
        runtime.create_directory(parent_directory(&destination)?)?;
        publish_file(runtime, &setup, &destination)?;
        runtime.print_artifact(&destination, "INSTALLER SUCCESS")?;
        runtime.reveal(&destination)
    })
}

pub(crate) fn validate_setup(
    path: &Path,
    version: &str,
    arch: &str,
    start: SystemTime,
) -> BuildResult<()> {
    let dir = parent_directory(path)?;
    require_real_entry(dir, ArtifactSourceKind::Directory, "NSIS directory")?;
    let expected = dir.join(format!("{PROJECT_NAME}_{version}_{arch}-setup.exe"));
    if path != expected {
        return Err(BuildError::new(format!("Expected {}", expected.display())));
    }
    require_fresh_file(path, start)
}

pub(crate) fn publish_file(
    runtime: &Runtime,
    source: &Path,
    destination: &Path,
) -> BuildResult<()> {
    if runtime.dry_run() {
        return runtime.copy_file(source, destination);
    }
    replace_file(source, destination, || {
        runtime.copy_file(source, destination)
    })
}

// The shared NSIS receipt checks the actual destination, so a staging name cannot
// stand in for it. Keep the last good executable until the new copy is complete.
pub(crate) fn replace_file(
    source: &Path,
    destination: &Path,
    copy: impl FnOnce() -> BuildResult<()>,
) -> BuildResult<()> {
    let io = |e: std::io::Error| BuildError::new(e.to_string());
    let dir = parent_directory(destination)?;
    require_real_entry(dir, ArtifactSourceKind::Directory, "output directory")?;
    require_real_entry(source, ArtifactSourceKind::File, "source executable")?;
    let size = fs::metadata(source).map_err(io)?.len();
    if size == 0 {
        return Err(BuildError::new("Empty executable"));
    }
    let backup = destination.with_extension("exe.previous");
    let exists = |p: &Path| match fs::symlink_metadata(p) {
        Ok(_) => {
            require_real_entry(p, ArtifactSourceKind::File, "published executable").map(|_| true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io(e)),
    };
    if exists(&backup)? {
        return Err(BuildError::new(format!(
            "Review interrupted publication at {}",
            backup.display()
        )));
    }
    let had_old = exists(destination)?;
    if had_old {
        fs::rename(destination, &backup).map_err(io)?;
    }
    let result = copy().and_then(|_| {
        require_real_entry(
            destination,
            ArtifactSourceKind::File,
            "published executable",
        )?;
        if fs::metadata(destination).map_err(io)?.len() != size {
            return Err(BuildError::new("Incomplete executable copy"));
        }
        Ok(())
    });
    if result.is_err() {
        if exists(destination)? {
            fs::remove_file(destination).map_err(io)?;
        }
        if had_old {
            fs::rename(&backup, destination).map_err(io)?;
        }
    } else if had_old {
        fs::remove_file(&backup).map_err(io)?;
    }
    result
}
