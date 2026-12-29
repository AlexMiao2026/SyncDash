mod artifacts;
mod build;
mod cleanup;
mod commands;
mod legacy;
mod macos;
mod package;
mod processes;
mod project;
#[cfg(test)]
mod tests;
mod windows;

use crate::build::{build_cli, build_installer, build_tiers, dev};
use crate::cleanup::clean;
use crate::commands::{
    command_requires_adopted_outputs, command_requires_operation_lock, doctor, info,
    interactive_command, normalize_command, print_help, reveal, run_tier,
};
use crate::legacy::adopt_legacy_windows_outputs;
use crate::macos::build_app_self;
use crate::package::Package;
use crate::processes::{kill_and_unlock, kill_only};
use crate::project::PROJECT_ID;
use builder_core::{
    parse_common_args, parse_tier_selection, project_root_from_environment, BuildError,
    BuildResult, CleanLevel, Runtime,
};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!();
            eprintln!("  SYNCDASH BUILDER FAILED: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> BuildResult<()> {
    let args = parse_common_args()?;
    let root = project_root_from_environment(PROJECT_ID)?;
    let runtime = Runtime::new(root, &args)?;
    let command = if args.command.is_empty() {
        interactive_command(&runtime)?
    } else {
        normalize_command(&args.command)
    };
    let package = Package::parse(&command, runtime.host())?;
    let _operation_lock = if command_requires_operation_lock(&command) {
        Some(runtime.acquire_operation_lock()?)
    } else {
        None
    };
    if command_requires_adopted_outputs(&command) {
        adopt_legacy_windows_outputs(&runtime)?;
    }

    if let Some(package) = package {
        return match package {
            Package::AppSelf(_) => build_app_self(&runtime, package),
            Package::LegacyInstaller | Package::Installer(_) => build_installer(&runtime, package),
        };
    }

    match command.as_slice() {
        [action] if action == "quit" => Ok(()),
        [action] if action == "dev" => dev(&runtime),
        [action, target] if action == "build" && target == "cli" => build_cli(&runtime),
        [action, selection] if action == "build" => {
            build_tiers(&runtime, &parse_tier_selection(selection)?)
        }
        [action, tier] if action == "run" => run_tier(&runtime, tier),
        [action] if action == "kill" => kill_only(&runtime),
        [action] if action == "unlock" => kill_and_unlock(&runtime),
        [action] if action == "clean" => clean(&runtime, CleanLevel::Build),
        [action, level] if action == "clean" => clean(&runtime, CleanLevel::parse(level)?),
        [action] if action == "reveal" => reveal(&runtime),
        [action] if action == "doctor" => doctor(&runtime),
        [action] if action == "info" => info(&runtime),
        [action] if action == "help" => {
            print_help();
            Ok(())
        }
        _ => Err(BuildError::new(format!(
            "unknown SyncDash builder command: {}",
            command.join(" ")
        ))),
    }
}
