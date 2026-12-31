//! The compile-time backstop lets platform routers exhaustively match supported hosts. Use
//! `HostOs` for host mechanisms and `VfsCaps` for each root's semantics.

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
compile_error!(
    "SyncDash supports Windows, macOS, and Linux hosts only; \
     add the new host here and to every seam the compiler then reports"
);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostOs {
    Windows,
    MacOs,
    Linux,
}

impl HostOs {
    #[cfg(windows)]
    pub const CURRENT: HostOs = HostOs::Windows;
    #[cfg(target_os = "macos")]
    pub const CURRENT: HostOs = HostOs::MacOs;
    #[cfg(target_os = "linux")]
    pub const CURRENT: HostOs = HostOs::Linux;
}

#[cfg(test)]
mod tests {
    use super::HostOs;

    #[test]
    fn the_running_host_is_one_of_the_declared_three() {
        let routed_os = match HostOs::CURRENT {
            HostOs::Windows => "windows",
            HostOs::MacOs => "macos",
            HostOs::Linux => "linux",
        };
        assert_eq!(routed_os, std::env::consts::OS);
    }
}
