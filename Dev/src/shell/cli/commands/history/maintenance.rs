//! Read pairing data on stdin. Neither a job file nor a pairing code may
//! supply an SSH command, a credential, or authority to synchronize files.

use super::Cmd;
use std::io::{self, Read};
use syncdash::run::{pairing, undo};

fn selected(name: &str, index: usize) -> io::Result<syncdash::job::SingleTargetJob> {
    syncdash::job::load(name)?
        .1
        .select_target(index)
        .map_err(io::Error::other)
}

pub(super) fn execute(command: Cmd) -> io::Result<i32> {
    match command {
        Cmd::PairExport { job } => println!("{}", pairing::export(&selected(&job, 0)?)?),
        Cmd::PairImport { name, host, apply } => {
            let mut code = String::new();
            io::stdin()
                .lock()
                .take((pairing::CODE_LIMIT + 3) as u64)
                .read_to_string(&mut code)?;
            if code.len() > pairing::CODE_LIMIT + 2 {
                return Err(io::Error::other("Pairing code is too long"));
            }
            if let Some(approval) = apply {
                let saved = pairing::import(code.trim(), &name, &host, &approval)?;
                println!("Created '{}'. Run Compare before syncing.", saved.name);
            } else {
                let preview = pairing::preview(code.trim(), &name, &host)?;
                println!("{}", serde_json::to_string_pretty(&preview)?);
            }
        }
        Cmd::Baseline { job, apply } => {
            let job = selected(&job, 0)?;
            if let Some(approval) = apply {
                pairing::baseline::apply(&job, &approval)?;
                println!("Shared baseline saved. No synchronized files were changed.");
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&pairing::baseline::preview(&job)?)?
                );
            }
        }
        Cmd::Undo {
            job,
            target_index,
            run,
            path,
            offset,
            apply,
        } => {
            let job = selected(&job, target_index)?;
            match (run, apply) {
                (Some(run), Some(approval)) => {
                    let n = undo::apply(&job, &run, path.as_deref(), &approval)?;
                    println!("Undid {n} change(s). Run Compare before syncing again.");
                }
                (Some(run), None) => {
                    let preview = undo::preview(&job, &run, path.as_deref(), offset)?;
                    println!("{}", serde_json::to_string_pretty(&preview)?);
                    if preview.protected != 0 {
                        return Ok(1);
                    }
                }
                (None, None) if path.is_none() => println!(
                    "{}",
                    serde_json::to_string_pretty(&undo::list(&job, offset)?)?
                ),
                _ => {
                    return Err(io::Error::other(
                        "Choose a run with --run before selecting paths or applying undo",
                    ))
                }
            }
        }
        _ => unreachable!("unexpected maintenance command"),
    }
    Ok(0)
}
