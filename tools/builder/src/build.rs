use crate::artifacts::{require_committed_dist, require_real_entry};
use crate::macos::build_macos_installer;
use crate::package::Package;
use crate::processes::{
    free_cli, free_desktop, free_exact_executable, require_installer_disk_images_unmounted,
    require_installer_processes_stopped, require_package_outputs_idle,
};
use crate::project::{
    cargo_environment, cli_binary, cli_store_relative, desktop_binary, parent_directory,
    published_cli, tier_desktop_binary, tier_store_relative, PROJECT_ID, VITE_PORT,
};
use crate::windows::{build_windows_installer, publish_file};
use builder_core::{
    format_duration, ArtifactSourceKind, BuildError, BuildResult, BuildTier as Tier, Host, Runtime,
};
use std::path::Path;
use std::time::Duration;

pub(crate) fn dev(runtime: &Runtime) -> BuildResult<()> {
    runtime.ensure_node_modules(runtime.root())?;
    free_desktop(runtime)?;
    runtime.kill_port(VITE_PORT)?;
    println!();
    println!("  [Dev] npx tauri dev from Dev/ - Vite + Tauri");
    runtime.run(
        "npx",
        ["tauri", "dev"],
        &runtime.path("Dev"),
        &cargo_environment(runtime, &[])?,
    )
}

/// Builds never take an upfront kill: a running packaged copy stays alive
/// through compilation and is displaced only by its own pack step, which
/// relaunches it as soon as the new copy is in place.
pub(crate) fn build_tiers(runtime: &Runtime, tiers: &[Tier]) -> BuildResult<()> {
    if tiers.is_empty() {
        return Err(BuildError::new("at least one build tier is required"));
    }
    match runtime.host() {
        Host::Windows => runtime.ensure_node_modules(runtime.root())?,
        Host::Macos => require_committed_dist(runtime)?,
    }
    free_exact_executable(
        runtime,
        &desktop_binary(runtime)?,
        "syncdash-desktop source",
    )?;
    runtime.total(|| {
        let frontend_steps = usize::from(runtime.host() == Host::Windows);
        let step_count = frontend_steps + tiers.len();
        let mut step = 1;
        if runtime.host() == Host::Windows {
            frontend_step(runtime, &format!("[{step}/{step_count}]"))?;
            step += 1;
        }
        let mut results: Vec<(Tier, Duration, u64)> = Vec::new();
        for tier in tiers.iter().copied() {
            let environment = tier.release_environment(runtime.host());
            let started = std::time::Instant::now();
            desktop_step(
                runtime,
                &format!("[{step}/{step_count}]"),
                tier,
                &environment,
            )?;
            step += 1;
            let (desktop_mb, displaced) = pack_desktop_tier(runtime, tier)?;
            if displaced {
                runtime.launch(&tier_desktop_binary(runtime, tier)?)?;
            }
            results.push((tier, started.elapsed(), desktop_mb));
        }

        println!();
        println!("  ===== SELECTED DESKTOP TIERS BUILT OK =====");
        for (tier, elapsed, desktop_mb) in results {
            println!(
                "  {:<9} {}  desktop {} MB",
                tier.output_label(),
                format_duration(elapsed),
                desktop_mb
            );
        }
        Ok(())
    })
}

pub(crate) fn build_cli(runtime: &Runtime) -> BuildResult<()> {
    runtime.require_program("cargo")?;
    free_cli(runtime)?;
    runtime.wait_unlocked(&cli_binary(runtime)?)?;
    let cache = std::env::var_os("BUILDER_SYNCDASH_CLI_CACHE");
    let environment = cli_environment(runtime, cache.as_deref().map(Path::new))?;
    let published_cli = published_cli(runtime)?;
    runtime.wait_unlocked(&published_cli)?;
    runtime.total(|| {
        cli_step(runtime, "[1/1]", Tier::Dist, &environment)?;
        free_cli(runtime)?;
        runtime.wait_unlocked(&cli_binary(runtime)?)?;
        runtime.wait_unlocked(&published_cli)?;
        let published = match runtime.host() {
            Host::Windows => {
                runtime.create_directory(parent_directory(&published_cli)?)?;
                publish_file(runtime, &cli_binary(runtime)?, &published_cli)?;
                published_cli.clone()
            }
            Host::Macos => runtime.publish_artifact_file(
                PROJECT_ID,
                &cli_binary(runtime)?,
                cli_store_relative(runtime),
            )?,
        };
        runtime.print_artifact(&published, "CLI OK - syncdash")
    })
}

fn frontend_step(runtime: &Runtime, counter: &str) -> BuildResult<()> {
    runtime
        .phase(&format!("{counter} FRONTEND - Vite build"), || {
            runtime.run("npm", ["run", "build"], runtime.root(), &[])
        })
        .map(|_| ())
}

fn desktop_step(
    runtime: &Runtime,
    counter: &str,
    tier: Tier,
    environment: &[(String, Option<String>)],
) -> BuildResult<()> {
    let environment = cargo_environment(runtime, environment)?;
    runtime
        .phase(
            &format!("{counter} CARGO - SyncDash {} Desktop", tier.output_label()),
            || {
                runtime.run(
                    "cargo",
                    ["build", "--release", "-p", "syncdash-desktop"],
                    runtime.root(),
                    &environment,
                )
            },
        )
        .map(|_| ())
}

pub(crate) fn cli_environment(
    runtime: &Runtime,
    cache: Option<&Path>,
) -> BuildResult<Vec<(String, Option<String>)>> {
    let mut environment =
        cargo_environment(runtime, &Tier::Dist.release_environment(runtime.host()))?;
    if let Some(cache) = cache {
        // Cargo expands template variables in build.build-dir. Only accept the
        // literal directory bound and verified by the snapshot worker.
        let path = cache
            .to_str()
            .filter(|s| cache.is_absolute() && !s.contains(['{', '}']))
            .ok_or_else(|| BuildError::new("Invalid SyncDash CLI build cache path"))?;
        require_real_entry(cache, ArtifactSourceKind::Directory, "CLI build cache")?;
        // The published binary must still come from this fresh workspace.
        environment.push(("CARGO_BUILD_BUILD_DIR".to_owned(), Some(path.to_owned())));
    }
    Ok(environment)
}

fn cli_step(
    runtime: &Runtime,
    counter: &str,
    tier: Tier,
    environment: &[(String, Option<String>)],
) -> BuildResult<()> {
    runtime
        .phase(
            &format!("{counter} CARGO - SyncDash {} CLI", tier.output_label()),
            || {
                runtime.run(
                    "cargo",
                    ["build", "--release", "-p", "syncdash"],
                    runtime.root(),
                    environment,
                )
            },
        )
        .map(|_| ())
}

/// Packs the built desktop binary into the tier's packaged copy. Returns the
/// packed size and whether a running instance of that copy had to be stopped
/// for the overwrite — the caller relaunches it once the pack is complete.
fn pack_desktop_tier(runtime: &Runtime, tier: Tier) -> BuildResult<(u64, bool)> {
    let source = desktop_binary(runtime)?;
    if runtime.host() == Host::Macos {
        runtime.run(
            "chmod",
            ["+x".as_ref(), source.as_os_str()],
            runtime.root(),
            &[],
        )?;
    }
    free_exact_executable(runtime, &source, "syncdash-desktop source")?;
    let destination = tier_desktop_binary(runtime, tier)?;
    let displaced = free_exact_executable(
        runtime,
        &destination,
        &format!("SyncDash {} tier", tier.output_label()),
    )?;
    let desktop = match runtime.host() {
        Host::Windows => {
            runtime.create_directory(parent_directory(&destination)?)?;
            publish_file(runtime, &source, &destination)?;
            destination
        }
        Host::Macos => runtime.publish_artifact_file(
            PROJECT_ID,
            &source,
            tier_store_relative(runtime, tier),
        )?,
    };
    let desktop_mb = runtime.file_size_mb(&desktop)?;
    runtime.print_artifact(
        &desktop,
        &format!("PACKAGED - SyncDash {}", tier.output_label()),
    )?;
    Ok((desktop_mb, displaced))
}

pub(crate) fn build_installer(runtime: &Runtime, package: Package) -> BuildResult<()> {
    runtime.ensure_node_modules(runtime.root())?;
    require_installer_processes_stopped(runtime)?;
    require_installer_disk_images_unmounted(runtime)?;
    if package == Package::LegacyInstaller {
        free_exact_executable(
            runtime,
            &desktop_binary(runtime)?,
            "syncdash-desktop source",
        )?;
    } else {
        require_package_outputs_idle(runtime)?;
    }
    match runtime.host() {
        Host::Windows => build_windows_installer(runtime, package),
        Host::Macos => build_macos_installer(runtime, package),
    }
}
