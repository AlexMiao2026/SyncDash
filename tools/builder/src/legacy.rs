use crate::artifacts::{
    direct_candidate_paths, direct_exe_files, direct_file_name, real_directory_entries,
    require_real_entry, require_single_pair, validate_existing_macos_installer,
    validate_real_entry,
};
use crate::project::{
    cli_binary, cli_file_name, cli_store_relative, parent_directory, published_cli, release_dir,
    tier_desktop_binary, tier_file_name, tier_store_relative, windows_installer_home,
    LEGACY_RESCUE_DIRECTORY, PACKAGED_TIERS, PROJECT_ID, WINDOWS_OUTPUT_HOME,
};
use crate::windows::publish_file;
use builder_core::{
    ArtifactBundleEntry, ArtifactSourceKind, BuildError, BuildResult, Host, Runtime,
};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Prefer existing published outputs. Move rescued copies, but only copy from Cargo targets
/// because running tiers can still hold those files until cleanup.
pub(crate) fn adopt_legacy_windows_outputs(runtime: &Runtime) -> BuildResult<()> {
    if runtime.host() != Host::Windows {
        return Ok(());
    }
    let parked = runtime.path(LEGACY_RESCUE_DIRECTORY);
    let rescue_dirs = rescue_directories(runtime, &parked)?;
    let mut moves = Vec::new();
    for tier in PACKAGED_TIERS {
        let name = tier_file_name(runtime, tier);
        let home = tier_desktop_binary(runtime, tier)?;
        let parked_tier = parked.join("tiers").join(tier.key()).join(&name);
        let old_tier = runtime
            .path("target/builder-tiers")
            .join(tier.key())
            .join(&name);
        moves.push((parked_tier, home.clone(), true));
        moves.push((old_tier, home, false));
    }
    moves.push((
        parked.join("cli").join(cli_file_name(runtime)),
        published_cli(runtime)?,
        true,
    ));
    let installers = windows_installer_home(runtime);
    for (root, move_source) in [
        (parked.join("installers"), true),
        (runtime.path("target/builder-installers"), false),
    ] {
        if move_source && rescue_dirs.is_empty() {
            continue;
        }
        for setup in direct_exe_files(&root)? {
            let name = direct_file_name(&setup, "legacy installer")?;
            moves.push((setup, installers.join(name), move_source));
        }
    }
    let mut pending = Vec::new();
    for (source, destination, move_source) in moves {
        if move_source {
            if rescue_dirs.is_empty()
                || !managed_entry_exists(runtime, &source, ArtifactSourceKind::File)?
            {
                continue;
            }
        } else if !source.is_file() {
            continue;
        }
        let published = managed_entry_exists(runtime, &destination, ArtifactSourceKind::File)?;
        if move_source {
            let backup = destination.with_extension("exe.previous");
            if managed_entry_exists(runtime, &backup, ArtifactSourceKind::File)? {
                return Err(BuildError::new(format!(
                    "Review interrupted publication at {}",
                    backup.display()
                )));
            }
        }
        if move_source || !published {
            pending.push((source, destination, move_source));
        }
    }
    if pending.is_empty() && rescue_dirs.is_empty() {
        return Ok(());
    }
    if runtime.dry_run() {
        runtime.print_dry_run(&format!(
            "move legacy Windows outputs into {}",
            runtime.path(WINDOWS_OUTPUT_HOME).display()
        ));
        return Ok(());
    }
    for (source, destination, move_source) in pending {
        runtime.create_directory(parent_directory(&destination)?)?;
        if move_source && !managed_entry_exists(runtime, &source, ArtifactSourceKind::File)? {
            return Err(BuildError::new(format!(
                "rescue source disappeared: {}",
                source.display()
            )));
        }
        // A rescued file and a Cargo output may share the same destination.
        if managed_entry_exists(runtime, &destination, ArtifactSourceKind::File)? {
            if move_source {
                runtime.remove_file(&source)?;
            }
            continue;
        }
        if move_source {
            // Both paths are under tools/builder. Under the operation lock a rename
            // cannot leave a partial copy that the next adoption mistakes for a release.
            fs::rename(&source, &destination).map_err(|error| {
                BuildError::new(format!(
                    "failed to adopt {} into {}: {error}",
                    source.display(),
                    destination.display()
                ))
            })?;
        } else {
            publish_file(runtime, &source, &destination)?;
        }
        println!("  [Adopt] kept {}", destination.display());
    }
    remove_empty_rescue_directories(runtime, rescue_dirs)
}

// Validate every component before inspecting or moving a legacy output.
fn managed_entry_exists(
    runtime: &Runtime,
    path: &Path,
    expected: ArtifactSourceKind,
) -> BuildResult<bool> {
    let relative = path.strip_prefix(runtime.root()).map_err(|_| {
        BuildError::new(format!(
            "legacy path outside the project: {}",
            path.display()
        ))
    })?;
    let mut current = runtime.root().to_path_buf();
    if relative.as_os_str().is_empty() {
        return Err(BuildError::new("legacy path cannot be the project root"));
    }
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(BuildError::new(format!(
                "invalid legacy path: {}",
                path.display()
            )));
        };
        current.push(name);
        let metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(BuildError::new(format!(
                    "failed to inspect {}: {error}",
                    current.display()
                )))
            }
        };
        let kind = if current == path {
            expected
        } else {
            ArtifactSourceKind::Directory
        };
        validate_real_entry(&current, &metadata, kind, "legacy output path")?;
        if kind == ArtifactSourceKind::File && metadata.len() == 0 {
            return Err(BuildError::new(format!(
                "empty legacy output: {}",
                current.display()
            )));
        }
    }
    Ok(true)
}

fn rescue_directories(runtime: &Runtime, root: &Path) -> BuildResult<Vec<PathBuf>> {
    if !managed_entry_exists(runtime, root, ArtifactSourceKind::Directory)? {
        return Ok(Vec::new());
    }
    let mut directories = vec![root.to_path_buf()];
    let mut index = 0;
    while index < directories.len() {
        let directory = &directories[index];
        let entries =
            real_directory_entries(directory, "Builder rescue directory")?.ok_or_else(|| {
                BuildError::new(format!(
                    "rescue directory disappeared: {}",
                    directory.display()
                ))
            })?;
        directories.extend(
            entries
                .into_iter()
                .filter_map(|(path, metadata)| metadata.is_dir().then_some(path)),
        );
        index += 1;
    }
    Ok(directories)
}

fn remove_empty_rescue_directories(
    runtime: &Runtime,
    directories: Vec<PathBuf>,
) -> BuildResult<()> {
    // A file arriving after discovery must stop cleanup, even after the last inspection.
    for directory in directories.into_iter().rev() {
        if !managed_entry_exists(runtime, &directory, ArtifactSourceKind::Directory)? {
            continue;
        }
        let Some(entries) = real_directory_entries(&directory, "Builder rescue directory")? else {
            continue;
        };
        if !entries.is_empty() {
            let remaining = entries
                .into_iter()
                .map(|(path, _)| path.display().to_string())
                .collect::<Vec<_>>();
            return Err(BuildError::new(format!(
                "unrecognized files remain in the Builder rescue directory: {}",
                remaining.join(", ")
            )));
        }
        fs::remove_dir(&directory).map_err(|error| {
            BuildError::new(format!(
                "failed to remove empty directory {}: {error}",
                directory.display()
            ))
        })?;
    }
    Ok(())
}

pub(crate) fn adopt_legacy_artifacts(runtime: &Runtime) -> BuildResult<()> {
    let cli = cli_binary(runtime)?;
    match runtime.host() {
        Host::Windows => {
            let published = published_cli(runtime)?;
            if cli.is_file() && !published.exists() {
                runtime.create_directory(parent_directory(&published)?)?;
                runtime.copy_file(&cli, &published)?;
                if !runtime.dry_run() {
                    println!("  [Adopt] kept CLI {}", published.display());
                }
            }
        }
        Host::Macos => {
            for tier in PACKAGED_TIERS {
                let legacy = runtime.path("target/builder-tiers").join(tier.key());
                let desktop = legacy.join(tier_file_name(runtime, tier));
                if desktop.is_file() {
                    runtime.adopt_artifact_file(
                        PROJECT_ID,
                        &desktop,
                        tier_store_relative(runtime, tier),
                    )?;
                }
            }
            if cli.is_file() {
                runtime.adopt_artifact_file(PROJECT_ID, &cli, cli_store_relative(runtime))?;
            }
        }
    }

    let bundle = release_dir(runtime)?.join("bundle");
    match runtime.host() {
        Host::Windows => {
            let home = windows_installer_home(runtime);
            for setup in direct_exe_files(&bundle.join("nsis"))? {
                let name = setup.file_name().ok_or_else(|| {
                    BuildError::new(format!("installer has no file name: {}", setup.display()))
                })?;
                let destination = home.join(name);
                if destination.is_file() {
                    continue;
                }
                runtime.create_directory(&home)?;
                runtime.copy_file(&setup, &destination)?;
                if !runtime.dry_run() {
                    println!("  [Adopt] kept installer {}", destination.display());
                }
            }
        }
        Host::Macos => {
            adopt_macos_installer_bundle(runtime, &bundle)?;
        }
    }
    Ok(())
}

fn adopt_macos_installer_bundle(runtime: &Runtime, bundle: &Path) -> BuildResult<()> {
    let apps = direct_candidate_paths(&bundle.join("macos"), ".app")?;
    let images = direct_candidate_paths(&bundle.join("dmg"), ".dmg")?;
    if apps.is_empty() && images.is_empty() {
        return Ok(());
    }
    let relative = Path::new("installers");
    let destination = runtime.artifact_path(PROJECT_ID, relative)?;
    if validate_existing_macos_installer(&destination, "published SyncDash installer")? {
        return Ok(());
    }
    let Some((app, image)) = require_single_pair(&apps, &images, "legacy SyncDash installer")?
    else {
        unreachable!("at least one legacy installer candidate exists");
    };
    require_real_entry(app, ArtifactSourceKind::Directory, "legacy app bundle")?;
    require_real_entry(image, ArtifactSourceKind::File, "legacy disk image")?;
    let app_name = direct_file_name(app, "legacy app bundle")?;
    let image_name = direct_file_name(image, "legacy disk image")?;

    runtime.adopt_artifact_bundle(
        PROJECT_ID,
        relative,
        &[
            ArtifactBundleEntry {
                source: app,
                relative: &app_name,
                kind: ArtifactSourceKind::Directory,
            },
            ArtifactBundleEntry {
                source: image,
                relative: &image_name,
                kind: ArtifactSourceKind::File,
            },
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use builder_core::CommonArgs;

    fn windows_runtime(label: &str) -> Runtime {
        let root =
            std::env::temp_dir().join(format!("syncdash-rescue-{label}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Runtime::new(
            root,
            &CommonArgs {
                host: Host::Windows,
                dry_run: false,
                yes: false,
                command: vec![],
            },
        )
        .unwrap()
    }

    #[test]
    fn rescue_preserves_unknown_files_and_prefers_existing_publications() {
        let runtime = windows_runtime("adopt");
        let rescue = runtime.path(LEGACY_RESCUE_DIRECTORY);
        let cli = rescue.join(cli_store_relative(&runtime));
        let setup = rescue.join("installers/setup.exe");
        let unknown = rescue.join("notes/keep.txt");
        let published = published_cli(&runtime).unwrap();
        for (file, contents) in [
            (&cli, "old"),
            (&setup, "setup"),
            (&unknown, "keep"),
            (&published, "current"),
        ] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, contents).unwrap();
        }
        let error = adopt_legacy_windows_outputs(&runtime).unwrap_err();
        assert!(error.to_string().contains("keep.txt"));
        assert_eq!(fs::read(&unknown).unwrap(), b"keep");
        assert_eq!(fs::read(&published).unwrap(), b"current");
        assert_eq!(
            fs::read(windows_installer_home(&runtime).join("setup.exe")).unwrap(),
            b"setup"
        );
        assert!(!cli.exists() && !setup.exists());

        fs::remove_file(unknown).unwrap();
        adopt_legacy_windows_outputs(&runtime).unwrap();
        assert!(!rescue.exists());
        runtime.remove_directory(&runtime.path("tools")).unwrap();
        fs::remove_dir(runtime.root()).unwrap();
    }

    #[test]
    fn rescue_keeps_the_only_complete_copy_after_interrupted_publication() {
        let runtime = windows_runtime("incomplete");
        let rescue = runtime.path(LEGACY_RESCUE_DIRECTORY);
        let source = rescue.join(cli_store_relative(&runtime));
        let published = published_cli(&runtime).unwrap();
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::create_dir_all(published.parent().unwrap()).unwrap();
        fs::write(&source, b"complete").unwrap();
        fs::write(&published, []).unwrap();
        assert!(adopt_legacy_windows_outputs(&runtime).is_err());
        assert_eq!(fs::read(&source).unwrap(), b"complete");
        assert!(fs::read(&published).unwrap().is_empty());

        let backup = published.with_extension("exe.previous");
        fs::write(&published, b"partial").unwrap();
        fs::write(&backup, b"previous").unwrap();
        assert!(adopt_legacy_windows_outputs(&runtime).is_err());
        assert_eq!(fs::read(&source).unwrap(), b"complete");
        assert_eq!(fs::read(&published).unwrap(), b"partial");
        assert_eq!(fs::read(&backup).unwrap(), b"previous");

        runtime.remove_directory(&runtime.path("tools")).unwrap();
        fs::remove_dir(runtime.root()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rescue_rejects_redirected_ancestors_sources_and_publications_before_copying() {
        use std::os::unix::fs::symlink;
        let runtime = windows_runtime("links");
        let rescue = runtime.path(LEGACY_RESCUE_DIRECTORY);
        let outside = runtime.path("outside");
        let external_cli = outside.join(cli_file_name(&runtime));
        fs::create_dir(&outside).unwrap();
        fs::write(&external_cli, "outside").unwrap();
        let published = published_cli(&runtime).unwrap();
        for link in [
            runtime.path("tools"),
            runtime.path("tools/builder"),
            rescue.clone(),
            rescue.join("cli"),
            rescue.join("unknown/nested"),
        ] {
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(&outside, &link).unwrap();
            assert!(
                adopt_legacy_windows_outputs(&runtime).is_err(),
                "{}",
                link.display()
            );
            assert!(!published.exists());
            assert_eq!(fs::read(&external_cli).unwrap(), b"outside");
            fs::remove_file(link).unwrap();
        }

        let cli = rescue.join(cli_store_relative(&runtime));
        fs::create_dir_all(cli.parent().unwrap()).unwrap();
        symlink(&external_cli, &cli).unwrap();
        assert!(adopt_legacy_windows_outputs(&runtime).is_err());
        assert!(!published.exists());
        fs::remove_file(&cli).unwrap();

        fs::write(&cli, "rescued").unwrap();
        fs::create_dir_all(published.parent().unwrap()).unwrap();
        symlink(&external_cli, &published).unwrap();
        assert!(adopt_legacy_windows_outputs(&runtime).is_err());
        assert_eq!(fs::read(&cli).unwrap(), b"rescued");
        assert_eq!(fs::read(&external_cli).unwrap(), b"outside");
        fs::remove_file(published).unwrap();
        runtime.remove_directory(&runtime.path("tools")).unwrap();
        runtime.remove_directory(&outside).unwrap();
        fs::remove_dir(runtime.root()).unwrap();
    }
}
