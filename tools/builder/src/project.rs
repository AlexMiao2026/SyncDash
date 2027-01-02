use builder_core::{BuildError, BuildResult, BuildTier as Tier, Host, Runtime};
use std::path::{Path, PathBuf};

pub(crate) const PROJECT_ID: &str = "syncdash";
pub(crate) const PROJECT_NAME: &str = "SyncDash";
pub(crate) const VITE_PORT: u16 = 5173;
pub(crate) const BUNDLE_ID: &str = "com.dosmiao.syncdash";
/// Keep Windows outputs outside build and deep-clean targets. Only purge removes them.
pub(crate) const WINDOWS_OUTPUT_HOME: &str = "tools/builder/out";
/// Import-only location for Windows outputs rescued during older supervised cleans.
pub(crate) const LEGACY_RESCUE_DIRECTORY: &str = "tools/builder/.rescue";
/// Cargo's default for the workspace. Builder can place it on another volume on a Mac.
const WORKSPACE_TARGET: &str = "target";
pub(crate) const PACKAGED_TIERS: [Tier; 3] = [Tier::Dist, Tier::Max, Tier::Release];

/// Every Cargo run of a checkout shares the one target folder that Builder names for it.
pub(crate) fn target_root(runtime: &Runtime) -> BuildResult<PathBuf> {
    runtime.cargo_target_directory(PROJECT_ID, WORKSPACE_TARGET)
}

pub(crate) fn release_dir(runtime: &Runtime) -> BuildResult<PathBuf> {
    Ok(target_root(runtime)?.join("release"))
}

pub(crate) fn desktop_binary(runtime: &Runtime) -> BuildResult<PathBuf> {
    let name = format!("syncdash-desktop{}", runtime.host().exe_suffix());
    Ok(release_dir(runtime)?.join(name))
}

pub(crate) fn cli_binary(runtime: &Runtime) -> BuildResult<PathBuf> {
    Ok(release_dir(runtime)?.join(cli_file_name(runtime)))
}

pub(crate) fn cargo_environment(
    runtime: &Runtime,
    base: &[(String, Option<String>)],
) -> BuildResult<Vec<(String, Option<String>)>> {
    let target = runtime.claim_cargo_target_directory(PROJECT_ID, WORKSPACE_TARGET)?;
    let mut environment = base
        .iter()
        .filter(|(name, _)| name != "CARGO_TARGET_DIR")
        .cloned()
        .collect::<Vec<_>>();
    environment.push((
        "CARGO_TARGET_DIR".to_owned(),
        Some(target.display().to_string()),
    ));
    Ok(environment)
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
