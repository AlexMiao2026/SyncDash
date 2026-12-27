//! Open the selected transport and resolve its home before exposing a session.
use super::{
    handshake, map_sftp_err, openssh, Conn, Connector, EndpointSpec, Session, VfsError,
    VfsErrorKind, VfsResult,
};
use std::sync::Arc;

async fn open_system(connector: &Connector) -> VfsResult<Conn> {
    let spec = &connector.spec;
    let (client, sftp, extensions, host) = openssh::open(connector).await?;
    connected(spec, client, sftp, extensions, "system OpenSSH", Some(host)).await
}

pub(super) async fn connect_and_open(connector: &Connector) -> VfsResult<Conn> {
    let spec = &connector.spec;
    if spec.scheme == "ssh" {
        return open_system(connector).await;
    }
    let user = spec
        .user
        .as_deref()
        .ok_or_else(|| VfsError::new(VfsErrorKind::Auth, "missing SFTP username"))?;
    let creds = super::super::cred::credentials_for(spec)?;
    let session = crate::fs::ssh::connect(
        &spec.host,
        spec.port.unwrap_or(22),
        user,
        &creds,
        spec.timeout(),
        &spec.display(),
    )
    .await?;
    let auth = session.auth_summary();
    let channel = session.handle.channel_open_session().await.map_err(|e| {
        VfsError::new(
            VfsErrorKind::Transient,
            format!("cannot open an SSH channel: {e}"),
        )
    })?;
    channel.request_subsystem(true, "sftp").await.map_err(|e| {
        VfsError::new(
            VfsErrorKind::Protocol,
            format!("the server refused the SFTP subsystem: {e}"),
        )
    })?;
    let (sftp, extensions) = handshake::start(channel.into_stream(), spec.timeout()).await?;
    connected(spec, session.handle, sftp, extensions, &auth, None).await
}

async fn connected(
    spec: &EndpointSpec,
    transport: impl Send + Sync + 'static,
    sftp: Session,
    extensions: handshake::Extensions,
    auth: &str,
    resolved_host: Option<String>,
) -> VfsResult<Conn> {
    let root_abs = if spec.root.is_empty() {
        sftp.channel
            .watch(async {
                sftp.api
                    .canonicalize(".")
                    .await
                    .map_err(|e| map_sftp_err("canonicalize home", e))
            })
            .await?
    } else {
        format!("/{}", spec.root)
    };
    let server_line = format!(
        "SFTP v3 via SSH, auth: {auth}, hardlink@openssh.com: {}, fsync@openssh.com: {}, copy-data: {}, block proofs: {}",
        extensions.hardlink.as_str(),
        extensions.fsync.as_str(),
        extensions.copy_data.as_str(),
        if spec.has_flag("blocks") { "verified" } else { "off" }
    );
    Ok(Conn {
        _transport: Box::new(transport),
        extensions,
        server_line,
        resolved_host,
        root_abs,
        sftp: Arc::new(sftp),
    })
}
