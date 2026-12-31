/// Peer connection parameters produced by a live probe.
///
/// Desktop Compare and Apply are independent IPC rounds, so Apply probes again instead of relying
/// on a connection retained from Compare.
pub struct PeerLink {
    pub host: String,
    /// Hostname stamped by the peer itself, which may differ from its SSH address or alias.
    pub peer_host: String,
    pub executable: String,
    pub peer_root: String,
    /// `|mount=` must expose the same tree as the peer. Pulls require it because only pushes use
    /// peer packages.
    pub mount: Option<std::path::PathBuf>,
    pub shell: crate::transfer::peer::PeerShell,
    /// The live ssh session, held for the whole stage. The old transport handshook once per
    /// command; a compare stage runs several.
    pub session: crate::transfer::peer::PeerSession,
}

impl PeerLink {
    pub(super) fn command(&self, arguments: &[String]) -> String {
        crate::transfer::peer::peer_command(self.shell, &self.executable, arguments)
    }
}
