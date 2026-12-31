//! Durable verification transitions and their UI delivery.

use tauri::Emitter;

use crate::contracts::compare::CompareScopeExecutionStatusDto;
use crate::features::autoscan::model::{
    AutoScanBinding, AutoScanStatusDto, AutoScanVerificationTerminal,
};
use crate::features::autoscan::runtime::{ActiveAutoScan, AutoScanExecutionServices};
use crate::features::autoscan::worker::observation::mark_shared_inactive;
use crate::features::compare::evidence::model::verification::CompareVerificationTicket;
use crate::window::MAIN_WINDOW_LABEL;

/// Stop and Drop must cancel outstanding verification and deactivate the same generation.
pub(super) fn deactivate_generation(
    execution: &AutoScanExecutionServices,
    active: &ActiveAutoScan,
    detail: &str,
) -> (AutoScanStatusDto, Option<CompareScopeExecutionStatusDto>) {
    let mut shared = active.shared.lock().unwrap();
    let execution_status = shared.ticket.verification().and_then(|verification| {
        terminalize_repository_verification(
            execution,
            &active.binding,
            verification,
            &AutoScanVerificationTerminal::Cancelled,
        )
    });
    (mark_shared_inactive(&mut shared, detail), execution_status)
}

pub(in crate::features::autoscan) fn terminalize_repository_verification(
    execution: &AutoScanExecutionServices,
    binding: &AutoScanBinding,
    verification: &CompareVerificationTicket,
    terminal: &AutoScanVerificationTerminal,
) -> Option<CompareScopeExecutionStatusDto> {
    execution
        .results
        .complete_verification_terminal(verification, terminal.repository_outcome())
        .then(|| execution.results.execution_status(&binding.compare_scope()))
}

pub(in crate::features::autoscan) fn emit_execution_transition(
    app: &tauri::AppHandle,
    status: Option<CompareScopeExecutionStatusDto>,
) {
    if let Some(status) = status {
        let _ = app.emit_to(MAIN_WINDOW_LABEL, "compare-execution-status", status);
    }
}
