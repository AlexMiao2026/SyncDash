//! Explicit FTPS uses OS trust roots so locally installed certificates remain revocable. Never
//! bypass verification. Include host and port in handshake diagnostics.

use super::super::error::{VfsError, VfsErrorKind, VfsResult};
use super::session::map_ftp_err;
use super::stream::Stream;
use std::sync::{Arc, Mutex};
use suppaftp::FtpError;

/// Certificate failures require intervention and map to `Auth`. rustls returns a reason without
/// the chain, so include a command to inspect it.
pub(super) fn map_tls_err(host: &str, port: u16, e: FtpError) -> VfsError {
    let text = e.to_string();
    if !text.contains("invalid peer certificate") && !text.contains("CertificateError") {
        return map_ftp_err("AUTH TLS", e);
    }
    let why = if text.contains("UnknownIssuer") {
        "signed by an issuer this machine does not trust"
    } else if text.contains("Expired") {
        "that has expired"
    } else if text.contains("NotValidForName") {
        "that is not valid for this host"
    } else {
        "this machine's trust store will not accept"
    };
    VfsError::new(
        VfsErrorKind::Auth,
        format!(
            "ftps://{host}:{port} presented a certificate {why} ({text}). There is deliberately no \
             flag to skip verification — install the issuing certificate into this machine's trust \
             store instead, where you can see it and revoke it. To read the certificate being \
             refused: openssl s_client -starttls ftp -connect {host}:{port} -showcerts"
        ),
    )
}

pub(super) fn tls_connector() -> VfsResult<suppaftp::RustlsConnector> {
    let mut roots = rustls::RootCertStore::empty();
    let loaded = rustls_native_certs::load_native_certs();
    for cert in loaded.certs {
        // A malformed entry must not invalidate the remaining trust roots.
        let _ = roots.add(cert);
    }
    if roots.is_empty() {
        return Err(VfsError::new(
            VfsErrorKind::Io,
            format!(
                "no trusted root certificates could be read from this machine's store{} — ftps:// cannot verify anything without them",
                loaded
                    .errors
                    .first()
                    .map(|e| format!(" ({e})"))
                    .unwrap_or_default()
            ),
        ));
    }
    let cfg = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(suppaftp::RustlsConnector::from(std::sync::Arc::new(cfg)))
}

pub(super) struct FtpConn {
    pub(super) stream: Stream,
}

pub(super) type ConnSlot = Arc<Mutex<Option<FtpConn>>>;
