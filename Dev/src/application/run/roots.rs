//! Turning a root phrase into an open backend.
//!
//! Every entry point resolves both roots before doing anything else, so an auth failure or an
//! unreachable host surfaces here rather than half way through a scan.

/// Open + connect a root phrase to a live backend (a plain local path resolves to `LocalVfs`).
///
/// Connecting here rather than lazily is the point: a protocol root's authentication and reachability
/// both resolve at this line, so a bad credential surfaces before a scan starts rather than part way
/// through one. A `peer://` phrase never reaches here — that root belongs to the far side's own
/// syncdash, so `vfs::open` refuses it rather than opening something local that looks similar.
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
