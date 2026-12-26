//! The `syncdash` command-line binary.
//!
//! Argument surface and dispatch live in `cli`; this file is the entry point and nothing else.

#[path = "shell/cli/mod.rs"]
mod cli;

use std::sync::Arc;

use clap::Parser;

use cli::args::Cli;

fn main() {
    let cli = Cli::parse();
    // The read-only SSH process must never create settings, logs or history on the server.
    let _session = (!matches!(cli.cmd, Some(cli::args::Cmd::SshBlocks))).then(|| {
        syncdash::boot::init(|cfg| {
            cfg.mirror_stderr.then(|| {
                Arc::new(syncdash::obs::logging::StderrSink {
                    min_level: cfg.level,
                }) as Arc<_>
            })
        })
    });
    let code = match cli::run_cli(cli) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            2
        }
    };
    std::process::exit(code);
}
