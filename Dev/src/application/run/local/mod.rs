//! This process executes mounted and VFS jobs. `peer://` jobs execute on the peer.

mod apply;
mod compare;
pub(super) use compare::compare_watched;
mod execute;
mod protection;

pub use apply::{
    apply_job_guarded_with, apply_job_guarded_with_classified, apply_requirements, apply_resolved,
    apply_resolved_classified, preflight_resolved,
};
pub use compare::{compare_capabilities, compare_job_detailed, compare_resolved};
pub use execute::run_local_job;

/// Log capabilities in severity order without gating execution.
pub(super) fn log_capability_list(
    ctx: &crate::obs::progress::RunCtx,
    scope: &str,
    report: &crate::pipeline::guard::caps::CapReport,
) {
    use crate::model::event::LogLevel;
    use crate::pipeline::guard::caps::CapSeverity;

    for item in report.listed() {
        let level = match item.severity {
            CapSeverity::Unavailable | CapSeverity::Degraded => LogLevel::Warn,
            CapSeverity::Info => LogLevel::Info,
        };
        ctx.log(level, scope, item.render());
    }
}

#[cfg(test)]
mod tests;
