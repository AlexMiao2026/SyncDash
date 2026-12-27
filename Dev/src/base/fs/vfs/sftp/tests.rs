use super::*;
use crate::fs::vfs::spec::{parse, RootSpec};

fn backend(s: &str) -> SftpBackend {
    let RootSpec::Endpoint(r) = parse(s) else {
        panic!()
    };
    SftpBackend::new(r)
}

#[test]
fn reject_incomplete_file_metadata_and_out_of_range_timestamps() {
    let mut file = attrs_none();
    assert!(meta_of(&file).is_err());
    file.permissions = Some(0o100644);
    file.mtime = Some(1);
    assert!(meta_of(&file).is_err());
    file.size = Some(0);
    assert_eq!(meta_of(&file).unwrap().size, 0);
    file.mtime = None;
    assert!(meta_of(&file).is_err());
    assert!(seconds(-1).is_err());
    assert_eq!(seconds(1_999).unwrap(), 1);
    assert!(seconds((i64::from(u32::MAX) + 1) * 1000).is_err());
}

#[test]
fn caps_declare_the_sftp_profile() {
    let b = backend("sftp://ben@host/data");
    let c = b.caps();
    assert_eq!(c.mtime_precision_ms, 1000);
    assert_eq!(c.rename_overwrite, Support::No);
    assert_eq!(c.exclusive_staged_file_publish, Support::Unknown);
    assert_eq!(c.exclusive_entry_rename, Support::Unknown);
    assert_eq!(c.free_space, Support::No);
    assert!(b.free_space().unwrap().is_none());
    assert_eq!(
        backend("ssh://studio/srv/data").caps().free_space,
        Support::Unknown
    );
    assert!(c.ranged_read.yes());
}

#[test]
fn openssh_profile_is_local_and_never_falls_back_to_a_different_config() {
    let mut backend = backend("ssh://cloud/srv/data");
    let connector = &mut backend.connector;
    connector.config = None;
    assert!(!connector
        .system_command()
        .unwrap()
        .get_args()
        .any(|arg| arg == "-F"));

    let profile = std::env::current_exe().unwrap();
    let dir = profile.parent().unwrap();
    connector.config = Some(profile.clone());
    let command = connector.system_command().unwrap();
    assert!(command
        .get_args()
        .eq([std::ffi::OsStr::new("-F"), profile.as_os_str()]));
    for path in [
        dir.to_owned(),
        dir.join("missing ssh profile"),
        "relative-profile".into(),
    ] {
        connector.config = Some(path);
        let e = connector.system_command().unwrap_err();
        assert_eq!(e.kind, VfsErrorKind::Unsupported);
        assert!(!e.detail.contains("missing ssh profile"));
    }
    for option in [
        "config=/tmp/profile",
        "proxycommand=echo",
        "remotecommand=echo",
    ] {
        let RootSpec::Endpoint(spec) = parse(&format!("ssh://cloud/srv/data|{option}")) else {
            panic!()
        };
        assert!(spec.validate().is_err());
    }
}

#[test]
fn an_overlong_windows_path_cannot_authorize_a_delete_after_a_silent_listing_omission() {
    for phrase in ["ssh://cloud/D:/data", "sftp://ben@host/c:/data/"] {
        let backend = backend(phrase);
        let name = "x".repeat(251);
        assert!(backend.validate_absent_path(&name).is_ok());
        assert!(backend.validate_absent_path(&format!("{name}x")).is_err());
        assert!(backend.validate_absent_path(&"中".repeat(251)).is_ok());
        assert!(backend.validate_absent_path(&"🗂".repeat(126)).is_err());
    }
    assert!(backend("ssh://win/srv/data")
        .validate_absent_path(&"z".repeat(260))
        .is_ok());
}

#[test]
fn windows_drive_roots_do_not_claim_to_preserve_unix_permissions() {
    use crate::fs::vfs::NameRules;
    for phrase in ["ssh://cloud/D:/data", "sftp://ben@host/c:/"] {
        let backend = backend(phrase);
        assert_eq!(backend.caps().unix_mode, Support::No);
        assert_eq!(backend.caps().name_rules, NameRules::Windows);
        assert_eq!(
            backend.set_mode("x", 0o755).unwrap_err().kind,
            VfsErrorKind::Unsupported
        );
    }
    for phrase in ["ssh://win/data", "sftp://ben@host/c:other"] {
        let caps = backend(phrase).caps();
        assert_eq!(caps.unix_mode, Support::Yes);
        assert_eq!(caps.name_rules, NameRules::Unknown);
    }
}

#[test]
fn unconnected_backend_reports_transient_not_missing() {
    let b = backend("sftp://ben@host/data");
    let e = b.stat("x").unwrap_err();
    assert_eq!(e.kind, VfsErrorKind::Transient);
}

#[test]
fn write_side_still_needs_a_connection_first() {
    let b = backend("sftp://ben@host/data");
    let e = b.remove_file("x").unwrap_err();
    assert_eq!(
        e.kind,
        VfsErrorKind::Transient,
        "unconnected is a transient state, never a judgment about files"
    );
}
