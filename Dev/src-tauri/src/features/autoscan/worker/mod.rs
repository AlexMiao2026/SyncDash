//! One authenticated AutoScan generation. If either journal becomes
//! unreliable, retire its snapshots and continue with full polling tickets.

use std::sync::{Arc, Mutex};

use super::model::AutoScanBinding;
use super::runtime::{AutoScanExecutionServices, WorkerCommand};
use super::state::AutoScanShared;

pub(in crate::features::autoscan) mod binding;
pub(crate) mod configuration;
mod native;
pub(in crate::features::autoscan) mod observation;
mod polling;

pub(super) fn run_worker(
    app: &tauri::AppHandle,
    generation: u64,
    binding: AutoScanBinding,
    job: syncdash::job::SingleTargetJob,
    commands: crossbeam_channel::Receiver<WorkerCommand>,
    shared: Arc<Mutex<AutoScanShared>>,
    execution: AutoScanExecutionServices,
) {
    let rearm_ssh = syncdash::run::watch::roots::Watches::uses_remote_journal(&job);
    while let native::NativeExit::PollingRequired {
        detail,
        next_ticket,
    } = native::run(
        app, generation, &binding, &job, &commands, &shared, &execution,
    ) {
        {
            let mut state = shared.lock().unwrap();
            state.coverage = None;
            state.snapshots = Default::default();
        }
        if !polling::run_polling(
            app,
            generation,
            &binding,
            &commands,
            &shared,
            &execution,
            polling::PollingStart {
                detail,
                next_ticket,
                rearm_ssh,
            },
        ) {
            break;
        }
    }
}
