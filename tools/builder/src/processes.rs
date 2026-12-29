use crate::project::{
    cli_binary, desktop_binary, published_cli, published_root, release_dir, tier_desktop_binary,
    PACKAGED_TIERS, PROJECT_ID, VITE_PORT,
};
use builder_core::{
    normalize_process_path, BuildError, BuildResult, CleanLevel, CleanPlan, Host, Runtime,
};
use std::path::Path;

pub(crate) fn free_desktop(runtime: &Runtime) -> BuildResult<()> {
    println!();
    println!("  [Kill] Freeing syncdash-desktop ...");
    let needles = [
        format!("{}/", runtime.path("target").display()),
        format!("{}/", runtime.path("node_modules").display()),
        format!("{}/", published_root(runtime)?.display()),
    ];
    if runtime.dry_run() {
        runtime.print_dry_run("stop this checkout's SyncDash desktop processes");
        return Ok(());
    }
    let processes = runtime
        .processes_matching(&needles)?
        .into_iter()
        .filter(|process| is_syncdash_desktop_process(&process.name))
        .collect::<Vec<_>>();
    runtime.kill_processes(&processes, "this SyncDash checkout")?;
    Ok(())
}

pub(crate) fn is_syncdash_desktop_process(name: &str) -> bool {
    matches!(
        name.trim_end_matches(".exe").to_ascii_lowercase().as_str(),
        "syncdash-desktop" | "syncdash-dist" | "syncdash-max" | "syncdash-release"
    )
}

/// Stops any process running exactly this executable and waits for its file
/// lock to clear. Returns whether a process had to be stopped, so a pack step
/// can relaunch precisely what it displaced.
pub(crate) fn free_exact_executable(
    runtime: &Runtime,
    executable: &Path,
    label: &str,
) -> BuildResult<bool> {
    let stopped = if runtime.dry_run() {
        runtime.print_dry_run(&format!("stop exact {label} process"));
        false
    } else {
        let expected = normalize_process_path(&executable.display().to_string(), runtime.host());
        let processes = runtime
            .processes()?
            .into_iter()
            .filter(|process| {
                normalize_process_path(&process.executable, runtime.host()) == expected
            })
            .collect::<Vec<_>>();
        runtime.kill_processes(&processes, label)? > 0
    };
    runtime.wait_unlocked(executable)?;
    Ok(stopped)
}

pub(crate) fn free_cli(runtime: &Runtime) -> BuildResult<()> {
    if runtime.dry_run() {
        runtime.print_dry_run("inspect running syncdash CLI and ask before stopping it");
        return Ok(());
    }
    let roots = [
        format!("{}/", runtime.path("target").display()),
        format!("{}/", published_root(runtime)?.display()),
    ];
    let processes = runtime
        .processes_matching(&roots)?
        .into_iter()
        .filter(|process| {
            process
                .name
                .trim_end_matches(".exe")
                .eq_ignore_ascii_case("syncdash")
        })
        .collect::<Vec<_>>();
    if processes.is_empty() {
        return Ok(());
    }
    println!();
    for process in &processes {
        println!(
            "    syncdash  PID {}  {}",
            process.pid, process.command_line
        );
    }
    println!("  [Warn] A syncdash process is running; it may be mid-apply.");
    if runtime.prompt_yes_no("Kill it?", false)? {
        runtime.kill_processes(&processes, "syncdash CLI")?;
    } else {
        return Err(BuildError::new(
            "syncdash CLI was left running; refusing to replace its source or durable executable",
        ));
    }
    Ok(())
}

pub(crate) fn kill_only(runtime: &Runtime) -> BuildResult<()> {
    free_desktop(runtime)?;
    runtime.kill_port(VITE_PORT)?;
    free_cli(runtime)
}

pub(crate) fn kill_and_unlock(runtime: &Runtime) -> BuildResult<()> {
    kill_only(runtime)?;
    match runtime.host() {
        Host::Windows => {
            runtime.wait_unlocked(&desktop_binary(runtime))?;
            runtime.wait_unlocked(&runtime.path("target/debug/syncdash-desktop.exe"))?;
            runtime.wait_unlocked(&cli_binary(runtime))?;
            runtime.wait_unlocked(&published_cli(runtime)?)?;
            for tier in PACKAGED_TIERS {
                runtime.wait_unlocked(&tier_desktop_binary(runtime, tier)?)?;
            }
            Ok(())
        }
        Host::Macos => {
            runtime.kill_installed_app(Path::new("/Applications/SyncDash.app"))?;
            let removed = runtime.purge_appledouble()?;
            println!("  Removed {removed} AppleDouble files.");
            Ok(())
        }
    }
}

pub(crate) fn require_cleanup_process_safety(
    runtime: &Runtime,
    plan: &CleanPlan,
    allow_desktop_processes: bool,
) -> BuildResult<()> {
    let needles = plan
        .targets
        .iter()
        .filter(|target| target.present)
        .map(|target| {
            if target.path.is_dir() {
                format!("{}/", target.path.display())
            } else {
                target.path.display().to_string()
            }
        })
        .collect::<Vec<_>>();
    if needles.is_empty() {
        return Ok(());
    }
    if runtime.dry_run() {
        runtime.print_dry_run(if allow_desktop_processes {
            "block unknown/CLI processes in SyncDash cleanup targets; allow exact desktop processes until scoped release"
        } else {
            "verify no process remains in SyncDash cleanup targets"
        });
        return Ok(());
    }
    let blockers = runtime
        .processes_matching(&needles)?
        .into_iter()
        .filter(|process| !allow_desktop_processes || !is_syncdash_desktop_process(&process.name))
        .collect::<Vec<_>>();
    if blockers.is_empty() {
        return Ok(());
    }
    let detail = blockers
        .iter()
        .map(|process| format!("{} (PID {})", process.name, process.pid))
        .collect::<Vec<_>>()
        .join(", ");
    Err(BuildError::new(format!(
        "SyncDash cleanup target is used by a non-desktop or still-running process: {detail}; stop it and retry"
    )))
}

pub(crate) fn require_cleanup_blockers_stopped(
    runtime: &Runtime,
    include_published_artifacts: bool,
) -> BuildResult<()> {
    if runtime.dry_run() {
        runtime.print_dry_run("verify scoped SyncDash CLI and installer processes are stopped");
        return Ok(());
    }
    let mut roots = vec![format!("{}/", runtime.path("target").display())];
    if include_published_artifacts {
        roots.push(format!("{}/", published_root(runtime)?.display()));
    }
    let blockers = runtime
        .processes_matching(&roots)?
        .into_iter()
        .filter(|process| {
            let name = process.name.trim_end_matches(".exe").to_ascii_lowercase();
            name == "syncdash" || name.contains("setup") || name.contains("installer")
        })
        .collect::<Vec<_>>();
    if blockers.is_empty() {
        return Ok(());
    }
    let detail = blockers
        .iter()
        .map(|process| format!("{} (PID {})", process.name, process.pid))
        .collect::<Vec<_>>()
        .join(", ");
    Err(BuildError::new(format!(
        "cleanup is blocked by scoped SyncDash CLI or installer process(es): {detail}; stop them and retry"
    )))
}

/// Explicit packaging must not close a running app to reclaim an output.
pub(crate) fn require_package_outputs_idle(runtime: &Runtime) -> BuildResult<()> {
    if runtime.dry_run() {
        runtime.print_dry_run("refuse to package over running SyncDash outputs");
        return Ok(());
    }
    let host = runtime.host();
    let source = desktop_binary(runtime);
    let normalize = |path: &Path| normalize_process_path(&path.to_string_lossy(), host);
    let desktop = normalize(&source);
    let bundle = normalize(&release_dir(runtime).join("bundle"));
    let installers = normalize(&published_root(runtime)?.join("installers"));
    for process in runtime.processes()? {
        let executable = normalize_process_path(&process.executable, host);
        if executable == desktop
            || Path::new(&executable).starts_with(&bundle)
            || Path::new(&executable).starts_with(&installers)
        {
            return Err(BuildError::new(format!(
                "SyncDash packaging output in use by {} (PID {}), close it and retry",
                process.executable, process.pid
            )));
        }
    }
    runtime.wait_unlocked(&source)
}

pub(crate) fn require_installer_processes_stopped(runtime: &Runtime) -> BuildResult<()> {
    if runtime.dry_run() {
        runtime.print_dry_run("verify scoped SyncDash installer processes are stopped");
        return Ok(());
    }
    let roots = [
        format!("{}/", release_dir(runtime).join("bundle").display()),
        format!("{}/", published_root(runtime)?.display()),
    ];
    let blockers = runtime
        .processes_matching(&roots)?
        .into_iter()
        .filter(|process| {
            let name = process.name.trim_end_matches(".exe").to_ascii_lowercase();
            name.contains("setup") || name.contains("installer")
        })
        .collect::<Vec<_>>();
    if blockers.is_empty() {
        return Ok(());
    }
    let detail = blockers
        .iter()
        .map(|process| format!("{} (PID {})", process.name, process.pid))
        .collect::<Vec<_>>()
        .join(", ");
    Err(BuildError::new(format!(
        "SyncDash installer build is blocked by running installer process(es): {detail}; stop them and retry"
    )))
}

pub(crate) fn require_installer_disk_images_unmounted(runtime: &Runtime) -> BuildResult<()> {
    if runtime.host() != Host::Macos {
        return Ok(());
    }
    runtime.require_disk_images_unmounted(&[
        release_dir(runtime).join("bundle"),
        runtime.project_artifact_root(PROJECT_ID)?,
    ])
}

pub(crate) fn release_cleanup_desktop(runtime: &Runtime, level: CleanLevel) -> BuildResult<()> {
    let mut owned_roots = vec![
        format!("{}/", runtime.path("target").display()),
        format!("{}/", runtime.path("node_modules").display()),
    ];
    if level == CleanLevel::Purge {
        owned_roots.push(format!("{}/", published_root(runtime)?.display()));
    }
    let candidates = runtime
        .processes_matching(&owned_roots)?
        .into_iter()
        .filter(|process| is_syncdash_desktop_process(&process.name))
        .collect::<Vec<_>>();
    runtime
        .kill_processes(&candidates, "SyncDash desktop cleanup targets")
        .map(|_| ())
}
