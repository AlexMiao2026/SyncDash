use crate::artifacts::{installer_version, require_fresh_file, require_real_entry};
use crate::package::Package;
use crate::processes::{
    free_desktop, free_exact_executable, require_installer_disk_images_unmounted,
    require_installer_processes_stopped, require_package_outputs_idle,
};
use crate::project::PROJECT_NAME;
use crate::project::{desktop_binary, release_dir, BUNDLE_ID, PROJECT_ID};
use builder_core::{ArtifactBundleEntry, ArtifactSourceKind, BuildError, BuildResult, Runtime};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(crate) fn build_macos_installer(runtime: &Runtime, package: Package) -> BuildResult<()> {
    runtime.total(|| {
        runtime.capture("xcode-select", ["-p"], runtime.root(), &[])?;
        let start = SystemTime::now();
        package.build(runtime, "app,dmg")?;
        let bundle = release_dir(runtime)?.join("bundle");
        let version = if runtime.dry_run() {
            "<version>".to_owned()
        } else {
            installer_version(runtime)?
        };
        let app = checked_app(runtime, &bundle, &version, start)?;
        let dmg = bundle.join("dmg").join(format!(
            "{PROJECT_NAME}_{version}_{}.dmg",
            std::env::consts::ARCH
        ));
        if !runtime.dry_run() {
            require_real_entry(
                &bundle.join("dmg"),
                ArtifactSourceKind::Directory,
                "disk image folder",
            )?;
            require_fresh_file(&dmg, start)?;
            runtime.run(
                "hdiutil",
                ["verify".as_ref(), dmg.as_os_str()],
                runtime.root(),
                &[],
            )?;
        }
        let app_name = app.file_name().ok_or_else(|| {
            BuildError::new(format!("app bundle has no file name: {}", app.display()))
        })?;
        let dmg_name = dmg.file_name().ok_or_else(|| {
            BuildError::new(format!("disk image has no file name: {}", dmg.display()))
        })?;
        require_installer_processes_stopped(runtime)?;
        require_installer_disk_images_unmounted(runtime)?;
        if package == Package::LegacyInstaller {
            free_desktop(runtime)?;
        } else {
            require_package_outputs_idle(runtime)?;
        }
        let installer_relative = Path::new("installers");
        let app_entry = PathBuf::from(app_name);
        let dmg_entry = PathBuf::from(dmg_name);
        let installer_destination = runtime.artifact_path(PROJECT_ID, installer_relative)?;
        let app_destination = installer_destination.join(&app_entry);
        runtime.wait_unlocked(&app_destination)?;
        let dmg_destination = installer_destination.join(&dmg_entry);
        runtime.wait_unlocked(&dmg_destination)?;
        let published_installer = runtime.publish_artifact_bundle(
            PROJECT_ID,
            installer_relative,
            &[
                ArtifactBundleEntry {
                    source: &app,
                    relative: &app_entry,
                    kind: ArtifactSourceKind::Directory,
                },
                ArtifactBundleEntry {
                    source: &dmg,
                    relative: &dmg_entry,
                    kind: ArtifactSourceKind::File,
                },
            ],
        )?;
        let published_dmg = published_installer.join(dmg_entry);
        runtime.print_artifact(&published_dmg, "INSTALLER SUCCESS")?;
        if package == Package::LegacyInstaller {
            runtime.reveal(&published_dmg)?;
        }
        Ok(())
    })
}

pub(crate) fn build_app_self(runtime: &Runtime, package: Package) -> BuildResult<()> {
    runtime.ensure_node_modules(runtime.root())?;
    free_exact_executable(
        runtime,
        &desktop_binary(runtime)?,
        "syncdash-desktop source",
    )?;
    runtime.total(|| {
        let start = SystemTime::now();
        package.build(runtime, "app")?;
        let version = if runtime.dry_run() {
            "<version>".to_owned()
        } else {
            installer_version(runtime)?
        };
        let app = checked_app(
            runtime,
            &release_dir(runtime)?.join("bundle"),
            &version,
            start,
        )?;
        let app_name = app.file_name().ok_or_else(|| {
            BuildError::new(format!("app bundle has no file name: {}", app.display()))
        })?;
        free_desktop(runtime)?;
        let relative = PathBuf::from("app-self").join(app_name);
        let destination = runtime.artifact_path(PROJECT_ID, &relative)?;
        runtime.wait_unlocked(&destination)?;
        let published = runtime.publish_artifact_directory(PROJECT_ID, &app, relative)?;
        let installed = runtime.install_macos_app(&published, &[BUNDLE_ID])?;
        runtime.launch_macos_app(&installed)
    })
}

fn checked_app(
    runtime: &Runtime,
    bundle: &Path,
    version: &str,
    start: SystemTime,
) -> BuildResult<PathBuf> {
    let dir = bundle.join("macos");
    let app = dir.join(format!("{PROJECT_NAME}.app"));
    if !runtime.dry_run() {
        for path in [bundle, &dir, &app, &app.join("Contents")] {
            require_real_entry(
                path,
                ArtifactSourceKind::Directory,
                "macOS bundle directory",
            )?;
        }
        let plist = app.join("Contents/Info.plist");
        require_fresh_file(&plist, start)?;
        for (key, expected) in [
            ("CFBundleIdentifier", BUNDLE_ID),
            ("CFBundleShortVersionString", version),
        ] {
            let value = runtime.capture(
                "/usr/libexec/PlistBuddy",
                [
                    std::ffi::OsStr::new("-c"),
                    std::ffi::OsStr::new(&format!("Print :{key}")),
                    plist.as_os_str(),
                ],
                runtime.root(),
                &[],
            )?;
            if value.trim() != expected {
                return Err(BuildError::new(format!(
                    "Unexpected {key} for {}",
                    app.display()
                )));
            }
        }
        runtime.run(
            "codesign",
            [
                "--verify".as_ref(),
                "--deep".as_ref(),
                "--strict".as_ref(),
                app.as_os_str(),
            ],
            runtime.root(),
            &[],
        )?;
    }
    Ok(app)
}
