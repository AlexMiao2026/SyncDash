//! Open both roots before scanning so initial connection and authorization failures surface early.

/// Connect immediately to a local or protocol root. `vfs::open` rejects `peer://` roots
/// because the remote SyncDash process owns them.
pub fn resolve_root(s: &str) -> std::io::Result<std::sync::Arc<dyn crate::fs::vfs::Vfs>> {
    let v = crate::fs::vfs::open(s)?;
    v.connect().map_err(std::io::Error::from)?;
    Ok(v)
}

/// Two OpenSSH aliases can describe the same account and server. Reuse the job's
/// directory overlap policy with the effective identities before scanning either tree.
pub(super) fn check_resolved_pair(
    source: &dyn crate::fs::vfs::Vfs,
    target: &dyn crate::fs::vfs::Vfs,
) -> std::io::Result<()> {
    use crate::fs::vfs::spec::{parse, RootSpec};
    let (Some(left), Some(right)) = (source.resolved_host(), target.resolved_host()) else {
        return Ok(());
    };
    if left == right {
        let resolved = |root: &dyn crate::fs::vfs::Vfs| {
            let RootSpec::Endpoint(spec) = parse(&root.display()) else {
                return Err(std::io::Error::other("missing resolved SSH root"));
            };
            Ok(format!("ssh://{left}/{}", spec.root))
        };
        crate::job::validate_root_pair(&resolved(source)?, &resolved(target)?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    }
    Ok(())
}

use super::archive::shared::Pair;
use crate::job::SingleTargetJob;
use crate::pipeline::guard;
use std::io;

/// Metadata maintenance never opens a root outside the selected, validated job.
pub(super) fn with_pair<T>(
    job: &SingleTargetJob,
    op: impl FnOnce(Pair<'_>) -> io::Result<T>,
) -> io::Result<T> {
    if super::is_peer_target(job) {
        return Err(io::Error::other(
            "This action requires two directly accessible folders",
        ));
    }
    let config = job.configuration();
    config.validate().map_err(io::Error::other)?;
    let source = resolve_root(&config.source)?;
    let target = resolve_root(job.target())?;
    check_resolved_pair(source.as_ref(), target.as_ref())?;
    let mut verdict = guard::Verdict::default();
    guard::roots::check_root_vfs("source", &source, config.require_marker, &mut verdict);
    guard::roots::check_root_vfs("target", &target, config.require_marker, &mut verdict);
    super::fail_on_root_blockers(&verdict, &crate::obs::progress::RunCtx::null(), None)?;
    op(Pair {
        job: config,
        source: &source,
        target: &target,
    })
}
