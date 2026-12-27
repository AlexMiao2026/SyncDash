use builder_core::{BuildError, BuildResult, BuildTier as Tier, Host, Runtime};
use std::path::{Path, PathBuf};

pub(crate) const PROJECT_ID: &str = "syncdash";
pub(crate) const PROJECT_NAME: &str = "SyncDash";
pub(crate) const VITE_PORT: u16 = 5173;
pub(crate) const BUNDLE_ID: &str = "com.dosmiao.syncdash";
/// Windows keeps every packaged output inside the checkout, in the layout the macOS artifact
/// store uses, outside every build and deep cleanup target: `-c` leaves the apps in place and
/// running, and only purge removes them.
pub(crate) const WINDOWS_OUTPUT_HOME: &str = "tools/builder/out";
/// Where a supervised clean used to park Windows outputs before they moved out of the Cargo
/// target; read only to bring them home.
pub(crate) const LEGACY_RESCUE_DIRECTORY: &str = "tools/builder/.rescue";
pub(crate) const PACKAGED_TIERS: [Tier; 3] = [Tier::Dist, Tier::Max, Tier::Release];

pub(crate) fn release_dir(runtime: &Runtime) -> PathBuf {
    runtime.path("target/release")
}

pub(crate) fn desktop_binary(runtime: &Runtime) -> PathBuf {
    release_dir(runtime).join(format!("syncdash-desktop{}", runtime.host().exe_suffix()))
}

pub(crate) fn cli_binary(runtime: &Runtime) -> PathBuf {
    release_dir(runtime).join(format!("syncdash{}", runtime.host().exe_suffix()))
}

pub(crate) fn cargo_environment(
    runtime: &Runtime,
    base: &[(String, Option<String>)],
) -> Vec<(String, Option<String>)> {
    let mut environment = base
        .iter()
        .filter(|(name, _)| name != "CARGO_TARGET_DIR")
        .cloned()
        .collect::<Vec<_>>();
    environment.push((
        "CARGO_TARGET_DIR".to_owned(),
        Some(runtime.path("target").display().to_string()),
    ));
    environment
}

pub(crate) fn tier_file_name(runtime: &Runtime, tier: Tier) -> String {
    format!(
        "SyncDash-{}{}",
        tier.output_label(),
        runtime.host().exe_suffix()
    )
}

pub(crate) fn tier_store_relative(runtime: &Runtime, tier: Tier) -> PathBuf {
    Path::new("tiers")
        .join(tier.key())
        .join(tier_file_name(runtime, tier))
}

pub(crate) fn cli_file_name(runtime: &Runtime) -> String {
    format!("syncdash{}", runtime.host().exe_suffix())
}

pub(crate) fn cli_store_relative(runtime: &Runtime) -> PathBuf {
    Path::new("cli").join(cli_file_name(runtime))
}

pub(crate) fn windows_output_path(runtime: &Runtime, relative: impl AsRef<Path>) -> PathBuf {
    runtime.path(WINDOWS_OUTPUT_HOME).join(relative)
}

/// The root a purge removes published outputs from: the checkout's output home on Windows,
/// the durable Builder artifact namespace on macOS.
pub(crate) fn published_root(runtime: &Runtime) -> BuildResult<PathBuf> {
    match runtime.host() {
        Host::Windows => Ok(runtime.path(WINDOWS_OUTPUT_HOME)),
        Host::Macos => runtime.project_artifact_root(PROJECT_ID),
    }
}

pub(crate) fn tier_desktop_binary(runtime: &Runtime, tier: Tier) -> BuildResult<PathBuf> {
    match runtime.host() {
        Host::Windows => Ok(windows_output_path(
            runtime,
            tier_store_relative(runtime, tier),
        )),
        Host::Macos => runtime.artifact_path(PROJECT_ID, tier_store_relative(runtime, tier)),
    }
}

pub(crate) fn published_cli(runtime: &Runtime) -> BuildResult<PathBuf> {
    match runtime.host() {
        Host::Windows => Ok(windows_output_path(runtime, cli_store_relative(runtime))),
        Host::Macos => runtime.artifact_path(PROJECT_ID, cli_store_relative(runtime)),
    }
}

pub(crate) fn windows_installer_home(runtime: &Runtime) -> PathBuf {
    windows_output_path(runtime, "installers")
}

pub(crate) fn parent_directory(path: &Path) -> BuildResult<&Path> {
    path.parent()
        .ok_or_else(|| BuildError::new(format!("path has no parent directory: {}", path.display())))
}
