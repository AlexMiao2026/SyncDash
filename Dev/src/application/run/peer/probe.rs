//! Verify the peer protocol before accepting a snapshot or preparing a write.

use std::io::{Error, ErrorKind};

use crate::job::SingleTargetJob;
use crate::transfer::peer::{probe_command, PeerSession, PeerShell, PEER_PROTOCOL};

use super::configuration::parse_peer_link_settings;
use super::link::PeerLink;

#[derive(serde::Deserialize, Debug)]
struct Probe {
    app: String,
    version: String,
    schema: u32,
    peer_protocol: u32,
    pack_version: u32,
    os: String,
    arch: String,
    host: String,
}

fn decode_probe(bytes: &[u8]) -> std::io::Result<(Probe, PeerShell)> {
    let peer: Probe = serde_json::from_slice(bytes).map_err(|e| {
        Error::new(
            ErrorKind::InvalidData,
            format!("invalid SyncDash probe ({e}) — install the same build on the peer"),
        )
    })?;
    if peer.app != "syncdash"
        || peer.version != env!("CARGO_PKG_VERSION")
        || peer.schema != crate::model::table::TABLE_SCHEMA
        || peer.peer_protocol != PEER_PROTOCOL
        || peer.pack_version != crate::transfer::pack::PACK_VERSION
        || peer.host.trim().is_empty()
    {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "incompatible SyncDash probe — install the same build on the peer",
        ));
    }
    let shell = PeerShell::from_os(&peer.os)?;
    Ok((peer, shell))
}

pub fn probe_peer(
    name: &str,
    job: &SingleTargetJob,
    ctx: &crate::obs::progress::RunCtx,
) -> std::io::Result<PeerLink> {
    let settings = parse_peer_link_settings(job)?;
    let command = probe_command(&settings.executable)?;
    ctx.checkpoint()?;
    let session = PeerSession::open(job.target())?;
    let (peer, shell) = decode_probe(&session.probe(&command, ctx)?)?;
    if settings.peer_root.starts_with('/') != (shell == PeerShell::Posix) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "the configured peer root is not an absolute path on the probed OS",
        ));
    }
    ctx.log(
        crate::model::event::LogLevel::Info,
        "peer",
        format!("[{name}] peer {}: {} {}", settings.host, peer.os, peer.arch),
    );
    Ok(PeerLink {
        host: settings.host,
        peer_host: peer.host,
        executable: settings.executable,
        peer_root: settings.peer_root,
        mount: settings.mount,
        shell,
        session,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn require_matching_peer_before_scanning_or_shipping() {
        let mut probe = json!({
            "app": "syncdash", "version": env!("CARGO_PKG_VERSION"),
            "schema": crate::model::table::TABLE_SCHEMA,
            "pack_version": crate::transfer::pack::PACK_VERSION,
            "peer_protocol": PEER_PROTOCOL, "host": "server", "os": "linux", "arch": "x86_64"
        });
        let decode = |probe: &serde_json::Value| decode_probe(&serde_json::to_vec(probe).unwrap());
        assert_eq!(decode(&probe).unwrap().1, PeerShell::Posix);
        for (field, invalid) in [
            ("app", json!("other")),
            ("version", json!("old")),
            ("schema", json!(999)),
            ("pack_version", json!(999)),
            ("peer_protocol", json!(0)),
            ("os", json!("other")),
            ("host", json!("")),
        ] {
            let old = probe[field].take();
            assert!(decode(&probe).is_err(), "missing {field}");
            probe[field] = invalid;
            assert!(decode(&probe).is_err(), "invalid {field}");
            probe[field] = old;
        }
    }
}
