use crate::artifacts::{
    direct_candidate_paths, direct_entries_with_suffix, direct_file_name, require_real_entry,
    require_single_pair, validate_existing_macos_installer,
};
use crate::project::{
    cli_binary, cli_file_name, cli_store_relative, parent_directory, published_cli, release_dir,
    tier_desktop_binary, tier_file_name, tier_store_relative, windows_installer_home,
    LEGACY_RESCUE_DIRECTORY, PACKAGED_TIERS, PROJECT_ID, WINDOWS_OUTPUT_HOME,
};
use builder_core::{
    ArtifactBundleEntry, ArtifactSourceKind, BuildError, BuildResult, Host, Runtime,
};
use std::fs;
use std::path::Path;

/// Before the output home moved out of the Cargo target, Windows outputs lived in
/// `target/builder-{tiers,installers}/` with the CLI at its Cargo output, and a supervised
/// clean parked them in the rescue directory. Brings any found there into the output home; a
/// copy already in the home was built later and wins. The old target homes are only copied
/// from, since a running tier holds its file there and the next clean removes them; parked
/// copies are moved.
pub(crate) fn adopt_legacy_windows_outputs(runtime: &Runtime) -> BuildResult<()> {
    if runtime.host() != Host::Windows {
        return Ok(());
    }
    let parked = runtime.path(LEGACY_RESCUE_DIRECTORY);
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
        for setup in direct_entries_with_suffix(&root, ".exe", false)? {
            let name = direct_file_name(&setup, "legacy installer")?;
            moves.push((setup, installers.join(name), move_source));
        }
    }
    moves.retain(|(source, destination, move_source)| {
        source.is_file() && (*move_source || !destination.exists())
    });
    if moves.is_empty() && !parked.exists() {
        return Ok(());
    }
    if runtime.dry_run() {
        runtime.print_dry_run(&format!(
            "move legacy Windows outputs into {}",
            runtime.path(WINDOWS_OUTPUT_HOME).display()
        ));
        return Ok(());
    }
    for (source, destination, move_source) in moves {
        if !destination.exists() {
            runtime.create_directory(parent_directory(&destination)?)?;
            runtime.copy_file(&source, &destination)?;
            println!("  [Adopt] kept {}", destination.display());
        }
        if move_source {
            runtime.remove_file(&source)?;
        }
    }
    if !parked.exists() {
        return Ok(());
    }
    require_empty_rescue_root(&parked)?;
    runtime.remove_directory(&parked)
}

fn require_empty_rescue_root(root: &Path) -> BuildResult<()> {
    let mut remaining = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).map_err(|error| {
            BuildError::new(format!("failed to read {}: {error}", directory.display()))
        })? {
            let path = entry
                .map_err(|error| {
                    BuildError::new(format!("failed to read {}: {error}", directory.display()))
                })?
                .path();
            if path.is_dir() {
                pending.push(path);
            } else {
                remaining.push(path.display().to_string());
            }
        }
    }
    if remaining.is_empty() {
        return Ok(());
    }
    Err(BuildError::new(format!(
        "unrecognized files remain in the Builder rescue directory: {}",
        remaining.join(", ")
    )))
}

pub(crate) fn adopt_legacy_artifacts(runtime: &Runtime) -> BuildResult<()> {
    let cli = cli_binary(runtime);
    match runtime.host() {
        // A published CLI already in the output home is the kept one.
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

    let bundle = release_dir(runtime).join("bundle");
    match runtime.host() {
        // A same-name setup already in the installer home is the kept one.
        Host::Windows => {
            let home = windows_installer_home(runtime);
            for setup in direct_entries_with_suffix(&bundle.join("nsis"), ".exe", false)? {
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
