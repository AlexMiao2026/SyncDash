use crate::job::SingleTargetJob;
use crate::model::plan::{Op, Plan};
use crate::run::peer::configuration::parse_peer_link_settings;

pub(in crate::run::peer::apply) fn require_pull_mount(
    mount: Option<&std::path::Path>,
    require_marker: bool,
) -> std::io::Result<&std::path::Path> {
    let mount = mount.ok_or_else(|| std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "source-side actions require |mount=<local path serving the peer tree>. This job is push-only without it",
    ))?;
    if !mount.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "the peer pull mount '{}' is not an accessible directory",
                mount.display()
            ),
        ));
    }
    if require_marker {
        crate::run::peer::require_marker(mount)?;
    }
    Ok(mount)
}

/// Prove deletion-share and peer-mount requirements before any write can start.
pub fn preflight_peer_job(
    job: &SingleTargetJob,
    plan: &Plan,
    ops: &[Op],
) -> crate::pipeline::guard::Verdict {
    let g = job.configuration().guards();
    let st = crate::pipeline::guard::stats::stat_plan(ops);
    let mut gv = crate::pipeline::guard::Verdict::default();
    let settings = match parse_peer_link_settings(job) {
        Ok(settings) => settings,
        Err(error) => {
            gv.blockers.push(error.to_string());
            return gv;
        }
    };
    let configuration = job.configuration();
    if plan.header.source_root != configuration.source
        || plan.header.source_host != crate::foundation::machine::host_name()
        || plan.header.target_root != settings.peer_root
    {
        gv.blockers
            .push("the plan does not match the current peer job roots — run Compare again".into());
        return gv;
    }
    crate::pipeline::guard::roots::check_root(
        "source",
        configuration.source_path(),
        g.require_marker,
        &mut gv,
    );
    crate::pipeline::guard::ratio::check_delete_ratio(
        "target",
        &st.target,
        plan.header.target_entries,
        &g,
        &mut gv,
    );
    crate::pipeline::guard::ratio::check_delete_ratio(
        "source",
        &st.source,
        plan.header.source_entries,
        &g,
        &mut gv,
    );
    let needs_pull_mount = ops
        .iter()
        .any(|op| op.side == crate::model::plan::Side::Source && op.action.is_executable());
    if needs_pull_mount {
        if let Err(error) = require_pull_mount(settings.mount.as_deref(), g.require_marker) {
            gv.blockers.push(error.to_string());
        }
    }
    gv
}
