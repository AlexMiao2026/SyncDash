use super::super::error::VfsErrorKind;
use super::super::{Support, Vfs};
use super::*;
use crate::fs::vfs::spec::{parse, RootSpec};

fn backend(s: &str) -> FtpBackend {
    let RootSpec::Endpoint(r) = parse(s) else {
        panic!()
    };
    FtpBackend::new(r)
}

#[test]
fn caps_before_connect_assume_the_worst_honestly() {
    let b = backend("ftp://anonymous@nas/pub");
    let c = b.caps();
    assert_eq!(c.mtime_precision_ms, 60_000);
    assert_eq!(c.set_mtime, Support::Unknown);
    assert_eq!(c.fsync, Support::No);
    assert_eq!(c.max_parallel_streams, 1);
}

#[test]
fn abs_paths_are_rooted() {
    let b = backend("ftp://u@h/pub/data");
    assert_eq!(b.abs(""), "/pub/data");
    assert_eq!(b.abs("x/y.txt"), "/pub/data/x/y.txt");
    let r = backend("ftp://u@h");
    assert_eq!(r.abs(""), "/");
    assert_eq!(r.abs("a.txt"), "/a.txt");
}

/// Both schemes reach the same authentication checks before any network access.
/// The account store may be unavailable in an SSH session, so model an empty store explicitly.
#[test]
fn ftps_is_a_real_scheme_and_authenticates_like_ftp() {
    for scheme in ["ftp", "ftps"] {
        let mut named = backend(&format!("{scheme}://u@h/x"));
        named.credentials_for = |_| Ok(Default::default());
        let error = named.connect().unwrap_err();
        assert_eq!(error.kind, VfsErrorKind::Auth);
        assert!(error.detail.contains("syncdash cred set"));

        // Anonymous login must be explicit. A missing user cannot trigger a lookup.
        let mut unnamed = backend(&format!("{scheme}://h/x"));
        unnamed.credentials_for = |_| panic!("unexpected credential lookup");
        assert_eq!(unnamed.connect().unwrap_err().kind, VfsErrorKind::Auth);
    }
}

#[test]
fn an_unavailable_store_is_distinct_from_an_absent_password() {
    let mut ftps = backend("ftps://u@h/x");
    ftps.credentials_for = |_| Err(VfsError::new(VfsErrorKind::Io, "store unavailable"));
    let error = ftps.connect().unwrap_err();
    assert_eq!(error.kind, VfsErrorKind::Io);
    assert_eq!(error.detail, "store unavailable");
}

/// The trust store has to actually yield roots on this machine, or every `ftps://` connection
/// fails at verification for a reason that looks like the server's fault.
#[test]
fn the_os_trust_store_yields_usable_roots() {
    assert!(
        tls_connector().is_ok(),
        "no roots readable from this machine's store — ftps:// could not verify anything"
    );
}
