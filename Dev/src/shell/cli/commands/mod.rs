//! Capability-level command routing.

mod credentials;
mod execution;
mod history;
mod jobs;
mod packages;
mod recovery;
mod snapshots;
pub(super) mod system;

use super::args::Cmd;

pub(super) fn dispatch(command: Cmd) -> std::io::Result<i32> {
    match command {
        Cmd::SshBlocks => {
            syncdash::pipeline::scan::ssh_blocks::serve(
                std::io::stdin().lock(),
                std::io::stdout().lock(),
            )?;
            Ok(0)
        }
        command @ (Cmd::Probe | Cmd::Gui | Cmd::Caps { .. }) => system::execute(command),
        command @ (Cmd::Jobs
        | Cmd::Run { .. }
        | Cmd::Junk { .. }
        | Cmd::Territories { .. }
        | Cmd::GenJobs { .. }) => jobs::execute(command),
        command @ (Cmd::Scan { .. } | Cmd::Compare { .. } | Cmd::Chunks { .. }) => {
            snapshots::execute(command)
        }
        command @ (Cmd::Pack { .. } | Cmd::Recv { .. } | Cmd::ApplyPack { .. }) => {
            packages::execute(command)
        }
        command @ (Cmd::Versions { .. }
        | Cmd::Restore { .. }
        | Cmd::Mark { .. }
        | Cmd::Trash { .. }) => recovery::execute(command),
        command @ Cmd::Cred { .. } => credentials::execute(command),
        command @ (Cmd::Logs { .. }
        | Cmd::History { .. }
        | Cmd::Conflicts { .. }
        | Cmd::PairExport { .. }
        | Cmd::PairImport { .. }
        | Cmd::Baseline { .. }
        | Cmd::Undo { .. }
        | Cmd::RepairStorage { .. }
        | Cmd::Cleanup { .. }
        | Cmd::Storage { .. }
        | Cmd::Recovery { .. }
        | Cmd::SharedHistory { .. }
        | Cmd::Diagnose { .. }) => history::execute(command),
        command @ Cmd::Apply { .. } => execution::execute(command),
    }
}

#[cfg(test)]
mod peer_tests {
    use crate::cli::{args::Cli, run_cli};
    use clap::Parser;

    #[test]
    fn required_peer_marker_precedes_scan_and_package_access() {
        let token = syncdash::foundation::token::random_token_128().unwrap();
        let dir = std::env::temp_dir().join(format!("syncdash-marker-{token}"));
        std::fs::create_dir(&dir).unwrap();
        let root = dir.to_str().unwrap();
        let missing = dir.join("missing.tar");
        let package = missing.to_str().unwrap();
        for args in [
            vec!["syncdash", "scan", root, "--require-marker", "--progress"],
            vec![
                "syncdash",
                "apply-pack",
                package,
                "--target-root",
                root,
                "--apply",
                "--require-marker",
            ],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            let error = run_cli(cli).unwrap_err();
            assert!(error.to_string().contains(".syncdash-root"), "{error}");
        }
        assert!(
            Cli::try_parse_from(["syncdash", "apply-pack", package, "--require-marker"]).is_err()
        );
        std::fs::remove_dir(dir).unwrap();
    }
}
