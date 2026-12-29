use crate::artifacts::require_committed_dist;
use crate::cleanup::cleanup_manifest;
use crate::processes::free_desktop;
use crate::project::{
    tier_desktop_binary, windows_installer_home, windows_output_path, PROJECT_ID, PROJECT_NAME,
};
use builder_core::{
    normalize_standard_command, parse_tier_selection, print_standard_info,
    standard_project_command, BuildError, BuildResult, BuildTier as Tier, CleanLevel, Host,
    InfoLine, Runtime,
};

pub(crate) fn interactive_command(runtime: &Runtime) -> BuildResult<Vec<String>> {
    standard_project_command(runtime, "SyncDash Builder")
}

pub(crate) fn normalize_command(input: &[String]) -> Vec<String> {
    let command = normalize_standard_command(input);
    match command.as_slice() {
        [action, target] if action == "build" && target == "desktop" => {
            vec!["build".to_owned(), "dist".to_owned()]
        }
        [action, target] if action == "run" && target == "desktop" => {
            vec!["run".to_owned(), "dist".to_owned()]
        }
        _ => command,
    }
}

pub(crate) fn command_requires_operation_lock(command: &[String]) -> bool {
    command.first().is_some_and(|action| {
        matches!(
            action.as_str(),
            "dev" | "build" | "run" | "kill" | "unlock" | "clean" | "app-self"
        )
    })
}

/// Commands that read or write a packaged output, so Windows outputs left in their old homes
/// must be in the output home before they run. Purge is left out: it removes both homes, and
/// filling one first would change a target Builder General has already planned.
pub(crate) fn command_requires_adopted_outputs(command: &[String]) -> bool {
    match command {
        [action] => action == "clean",
        [action, target, tier] => {
            action == "build" && target == "installer" && Tier::parse(tier).is_ok()
        }
        [action, value] => match action.as_str() {
            "clean" => CleanLevel::parse(value).is_ok_and(|level| level != CleanLevel::Purge),
            // `build installer` adopts first so an old same-name setup can
            // never overwrite the fresh installer.
            "build" => {
                value == "cli" || value == "installer" || parse_tier_selection(value).is_ok()
            }
            "run" => Tier::parse(value).is_ok(),
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn run_tier(runtime: &Runtime, value: &str) -> BuildResult<()> {
    let binary = if value.eq_ignore_ascii_case("dev") {
        if runtime.host() != Host::Windows {
            return Err(BuildError::new(
                "the macOS dev binary depends on its Vite server and cannot be relaunched standalone",
            ));
        }
        runtime.path("target/debug/syncdash-desktop.exe")
    } else {
        tier_desktop_binary(runtime, Tier::parse(value)?)?
    };
    free_desktop(runtime)?;
    runtime.launch(&binary)
}

pub(crate) fn reveal(runtime: &Runtime) -> BuildResult<()> {
    match runtime.host() {
        Host::Windows => {
            let installers = windows_installer_home(runtime);
            let tiers = windows_output_path(runtime, "tiers");
            let target = if installers.is_dir() {
                installers
            } else if tiers.is_dir() {
                tiers
            } else {
                runtime.root().to_path_buf()
            };
            runtime.reveal(&target)
        }
        Host::Macos => runtime.reveal(&runtime.project_artifact_root(PROJECT_ID)?),
    }
}

pub(crate) fn info(runtime: &Runtime) -> BuildResult<()> {
    let extra = [
        InfoLine {
            suffix: "build cli",
            detail: "only CLI build path; never part of numbered tiers",
        },
        InfoLine {
            suffix: "build installer [tier]",
            detail: "package one desktop tier without installing it (default Release)",
        },
        InfoLine {
            suffix: "app-self [tier]",
            detail: "macOS: build, verify, and install the self-use app (default Max)",
        },
        InfoLine {
            suffix: "clean [build|deep|purge]",
            detail: "caches; + downloads; + published artifacts",
        },
    ];
    print_standard_info(runtime, PROJECT_NAME, &extra);
    Ok(())
}

pub(crate) fn doctor(runtime: &Runtime) -> BuildResult<()> {
    runtime.doctor_header(PROJECT_NAME);
    runtime.assert_file("Cargo.toml", "workspace manifest")?;
    runtime.assert_file("package.json", "frontend package")?;
    runtime.assert_file("Dev/src-tauri/Cargo.toml", "Tauri manifest")?;
    require_committed_dist(runtime)?;
    cleanup_manifest(runtime)?;
    println!(
        "  [ok] cleanup manifest: {}",
        runtime.path("tools/builder/cleanup.toml").display()
    );
    println!(
        "  [ok] cargo: {}",
        runtime.require_program("cargo")?.display()
    );
    println!(
        "  [ok] node:  {}",
        runtime.require_program("node")?.display()
    );
    println!(
        "  [ok] npm:   {}",
        runtime.require_program("npm")?.display()
    );
    println!(
        "  [ok] npx:   {}",
        runtime.require_program("npx")?.display()
    );
    println!(
        "  [ok] git:   {}",
        runtime.require_program("git")?.display()
    );
    println!("SyncDash builder doctor passed.");
    Ok(())
}

pub(crate) fn print_help() {
    println!(
        "SyncDash builder\n\n\
         Commands:\n\
           dev\n\
           build dist|max|release|12|13|23|123  Desktop tiers\n\
           build installer [dist|max|release]   Package only (default Release)\n\
           build desktop                 legacy alias for Dist\n\
           build cli                     standalone CLI only, Dist policy\n\
           run dev|dist|max|release\n\
           run desktop                   legacy alias for Dist\n\
           kill | unlock | clean [build|deep|purge] | doctor | info\n\
           app-self [dist|max|release]   macOS install and launch (default Max)\n\
           reveal\n\n\
         Global flags:\n\
           --dry-run\n\
           --yes                            confirm a cleanup plan without prompting\n\
           --host windows|macos           with --dry-run only"
    );
}
