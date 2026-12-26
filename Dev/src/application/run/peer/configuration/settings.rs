use crate::job::SingleTargetJob;

pub(in crate::run::peer) struct PeerLinkSettings {
    pub(in crate::run::peer) host: String,
    pub(in crate::run::peer) executable: String,
    pub(in crate::run::peer) peer_root: String,
    pub(in crate::run::peer) mount: Option<std::path::PathBuf>,
}

/// Restore a peer root to the absolute path the far side will resolve.
///
/// The phrase parser strips the first slash. Preserve absolute Windows drive paths
/// and restore the slash on POSIX so the peer never resolves a root relative to its login directory.
pub(in crate::run::peer) fn absolute_peer_root(root: &str) -> String {
    let b = root.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        root.to_string()
    } else {
        format!("/{root}")
    }
}

pub(in crate::run::peer) fn parse_peer_link_settings(
    job: &SingleTargetJob,
) -> std::io::Result<PeerLinkSettings> {
    let peer_spec = crate::transfer::peer::endpoint(job.target())?;
    let path = peer_spec.root.as_bytes();
    if matches!(path, [drive, b':', ..] if drive.is_ascii_alphabetic())
        && path.get(2) != Some(&b'/')
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "a Windows peer root needs a drive and absolute directory",
        ));
    }
    Ok(PeerLinkSettings {
        host: peer_spec.host.clone(),
        executable: peer_spec.opt("exe").unwrap_or("syncdash").to_string(),
        peer_root: absolute_peer_root(&peer_spec.root),
        mount: crate::run::peer_pull_mount(job.configuration()),
    })
}
