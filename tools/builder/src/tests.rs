use crate::artifacts::{
    direct_candidate_paths, require_real_entry, require_single_pair,
    validate_existing_macos_installer,
};
use crate::commands::{
    command_requires_adopted_outputs, command_requires_operation_lock, normalize_command,
};
use crate::package::Package;
use crate::processes::is_syncdash_desktop_process;
use builder_core::{ArtifactSourceKind, BuildTier as Tier, CommonArgs, Host, Runtime};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "syncdash-artifact-adoption-{label}-{}-{sequence}",
            std::process::id()
        ));
        // Builder can name another volume for Cargo output, which needs a project identity.
        let identity = root.join("tools/builder");
        fs::create_dir_all(&identity).unwrap();
        fs::write(
            identity.join("project.toml"),
            "schema_version = 1\nid = \"syncdash\"\n",
        )
        .unwrap();
        Self { root }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn automatic_process_release_is_product_only() {
    for name in [
        "syncdash-desktop.exe",
        "SyncDash-Dist.exe",
        "SyncDash-Max",
        "SyncDash-Release",
    ] {
        assert!(is_syncdash_desktop_process(name));
    }
    for name in [
        "syncdash.exe",
        "explorer.exe",
        "Code.exe",
        "node.exe",
        "setup.exe",
    ] {
        assert!(!is_syncdash_desktop_process(name));
    }
}

#[test]
fn menu_aliases_map_to_stable_commands() {
    assert_eq!(normalize_command(&["4".to_owned()]), ["build", "installer"]);
    assert_eq!(normalize_command(&["123".to_owned()]), ["build", "123"]);
    assert_eq!(normalize_command(&["s".to_owned()]), ["run", "dist"]);
    assert_eq!(normalize_command(&["C".to_owned()]), ["clean"]);
    assert_eq!(
        normalize_command(&["CLEAN".to_owned(), "DEEP".to_owned()]),
        ["clean", "deep"]
    );
    assert_eq!(
        normalize_command(&["CLEAN".to_owned(), "PURGE".to_owned()]),
        ["clean", "purge"]
    );
}

#[test]
fn packages_keep_legacy_defaults_and_require_exactly_one_named_tier_when_supplied() {
    for host in [Host::Macos, Host::Windows] {
        let installer = Package::parse(&normalize_command(&["4".into()]), host).unwrap();
        assert_eq!(installer, Some(Package::LegacyInstaller));
        assert_eq!(installer.unwrap().tier(), Tier::Release);
        assert!(Package::parse(&["build".into(), "123".into()], host)
            .unwrap()
            .is_none());
    }
    let app = normalize_command(&["a".into()]);
    assert_eq!(
        Package::parse(&app, Host::Macos).unwrap(),
        Some(Package::AppSelf(Tier::Max))
    );
    assert!(Package::parse(&app, Host::Windows).is_err());
    assert!(Package::parse(&["app-self".into(), "max".into()], Host::Windows).is_err());
    for prefix in ["app-self", "build installer"] {
        for suffix in [
            "dev",
            "1",
            "123",
            "dist,max",
            "dist max",
            "cli",
            "installer",
        ] {
            let args = format!("{prefix} {suffix}")
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            assert!(Package::parse(&args, Host::Macos).is_err(), "{args:?}");
            assert!(!command_requires_adopted_outputs(&args));
        }
    }
}

#[test]
fn cli_cache_only_moves_intermediates_and_rejects_unusable_paths() {
    let fixture = Fixture::new("cli-cache");
    let cache = fixture.root.join("syncdash-cli");
    fs::create_dir(&cache).unwrap();
    let template = fixture.root.join("{workspace-root}");
    fs::create_dir(&template).unwrap();
    for host in [Host::Macos, Host::Windows] {
        let runtime = Runtime::new(
            fixture.root.clone(),
            &CommonArgs {
                host,
                dry_run: true,
                yes: false,
                command: vec![],
            },
        )
        .unwrap();
        let environment =
            |path: Option<&std::path::Path>| crate::build::cli_environment(&runtime, path);
        let mut expected = Tier::Dist.release_environment(host);
        expected.push((
            "CARGO_TARGET_DIR".into(),
            Some(
                crate::project::target_root(&runtime)
                    .unwrap()
                    .display()
                    .to_string(),
            ),
        ));
        assert_eq!(environment(None).unwrap(), expected);
        expected.push((
            "CARGO_BUILD_BUILD_DIR".into(),
            Some(cache.display().to_string()),
        ));
        assert_eq!(environment(Some(&cache)).unwrap(), expected);
        assert_eq!(
            crate::project::cli_binary(&runtime).unwrap(),
            crate::project::release_dir(&runtime)
                .unwrap()
                .join(crate::project::cli_file_name(&runtime))
        );
        assert!(environment(Some(std::path::Path::new("."))).is_err());
        assert!(environment(Some(&template)).is_err());
        assert!(environment(Some(&cache.join("missing"))).is_err());
        #[cfg(unix)]
        {
            let link = fixture.root.join(format!("linked{}", host.exe_suffix()));
            std::os::unix::fs::symlink(&cache, &link).unwrap();
            assert!(environment(Some(&link)).is_err());
        }
    }
}

#[test]
fn package_log_and_tauri_environment_use_the_selected_desktop_tier() {
    let fixture = Fixture::new("package");
    for host in [Host::Macos, Host::Windows] {
        let runtime = Runtime::new(
            fixture.root.clone(),
            &CommonArgs {
                host,
                dry_run: true,
                yes: false,
                command: vec![],
            },
        )
        .unwrap();
        for tier in crate::project::PACKAGED_TIERS {
            let mut commands = vec![vec![
                "build".to_owned(),
                "installer".to_owned(),
                tier.key().to_owned(),
            ]];
            if host == Host::Macos {
                commands.push(vec!["app-self".to_owned(), tier.key().to_owned()]);
            }
            for command in commands {
                let package = Package::parse(&command, host).unwrap().unwrap();
                assert!(command_requires_operation_lock(&command));
                assert_eq!(
                    command_requires_adopted_outputs(&command),
                    command[0] == "build"
                );
                assert_eq!(
                    package,
                    if command[0] == "build" {
                        Package::Installer(tier)
                    } else {
                        Package::AppSelf(tier)
                    }
                );
                assert!(package.phase("test").contains(tier.output_label()));
                let mut expected = tier.release_environment(host);
                expected.push((
                    "CARGO_TARGET_DIR".into(),
                    Some(
                        crate::project::target_root(&runtime)
                            .unwrap()
                            .display()
                            .to_string(),
                    ),
                ));
                if host == Host::Macos && command[0] == "build" {
                    expected.push(("CI".into(), Some("true".into())));
                    expected.push(("TAURI_BUNDLER_DMG_IGNORE_CI".into(), None));
                }
                assert_eq!(package.environment(&runtime).unwrap(), expected);
            }
        }
    }
}

#[test]
fn output_touching_commands_adopt_legacy_outputs_first() {
    for command in [
        vec!["clean".to_owned()],
        vec!["clean".to_owned(), "deep".to_owned()],
        vec!["build".to_owned(), "dist".to_owned()],
        vec!["build".to_owned(), "123".to_owned()],
        vec!["build".to_owned(), "cli".to_owned()],
        vec!["build".to_owned(), "installer".to_owned()],
        vec!["run".to_owned(), "dist".to_owned()],
    ] {
        assert!(command_requires_adopted_outputs(&command), "{command:?}");
    }
    for command in [
        vec!["clean".to_owned(), "purge".to_owned()],
        vec!["dev".to_owned()],
        vec!["run".to_owned(), "dev".to_owned()],
        vec!["kill".to_owned()],
        vec!["unlock".to_owned()],
        vec!["doctor".to_owned()],
    ] {
        assert!(!command_requires_adopted_outputs(&command), "{command:?}");
    }
}

#[test]
fn state_changing_commands_require_the_operation_lock() {
    for action in ["dev", "build", "run", "kill", "unlock", "clean", "app-self"] {
        assert!(command_requires_operation_lock(&[action.to_owned()]));
    }
    for action in ["quit", "reveal", "doctor", "info", "help"] {
        assert!(!command_requires_operation_lock(&[action.to_owned()]));
    }
}

#[test]
fn legacy_installer_generation_requires_exactly_one_app_and_dmg() {
    let apps = vec![PathBuf::from("SyncDash.app")];
    let images = vec![PathBuf::from("SyncDash.dmg")];
    assert!(require_single_pair(&[], &[], "installer")
        .unwrap()
        .is_none());
    assert!(require_single_pair(&apps, &images, "installer")
        .unwrap()
        .is_some());
    assert!(require_single_pair(&apps, &[], "installer").is_err());
    assert!(require_single_pair(
        &apps,
        &[images[0].clone(), PathBuf::from("Old.dmg")],
        "installer"
    )
    .is_err());
}

#[test]
fn published_installer_requires_complete_directory_owned_shape() {
    let fixture = Fixture::new("installer-shape");
    let destination = fixture.root.join("installers");
    fs::create_dir_all(destination.join("SyncDash.app")).unwrap();
    fs::write(destination.join("SyncDash.dmg"), b"dmg").unwrap();
    assert!(validate_existing_macos_installer(&destination, "installer").unwrap());

    fs::write(destination.join(".DS_Store"), b"metadata").unwrap();
    assert!(validate_existing_macos_installer(&destination, "installer").unwrap());

    fs::create_dir_all(destination.join("Old.app")).unwrap();
    assert!(validate_existing_macos_installer(&destination, "installer")
        .unwrap_err()
        .to_string()
        .contains("exactly one"));
}

#[test]
fn published_installer_rejects_a_partial_generation() {
    let fixture = Fixture::new("installer-partial");
    let destination = fixture.root.join("installers");
    fs::create_dir_all(destination.join("SyncDash.app")).unwrap();
    assert!(validate_existing_macos_installer(&destination, "installer")
        .unwrap_err()
        .to_string()
        .contains("exactly one"));
}

#[test]
fn matching_source_candidate_with_wrong_kind_fails_closed() {
    let fixture = Fixture::new("source-kind");
    fs::write(fixture.root.join("Fake.app"), b"not a directory").unwrap();
    let candidates = direct_candidate_paths(&fixture.root, ".app").unwrap();
    let error = require_real_entry(&candidates[0], ArtifactSourceKind::Directory, "legacy app")
        .unwrap_err();
    assert!(error.to_string().contains("must be a real Directory"));
}

#[cfg(unix)]
#[test]
fn linked_source_candidate_fails_closed() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new("source-link");
    let outside = fixture.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    symlink(&outside, fixture.root.join("Linked.app")).unwrap();
    let candidates = direct_candidate_paths(&fixture.root, ".app").unwrap();
    assert!(
        require_real_entry(&candidates[0], ArtifactSourceKind::Directory, "legacy app").is_err()
    );
}

#[test]
fn installer_must_match_the_product_version_architecture_and_build() {
    use crate::windows::validate_setup;
    use std::time::{Duration, SystemTime};
    let fixture = Fixture::new("setup");
    for (name, bytes, after, valid) in [
        ("SyncDash_0.9.0_x64-setup.exe", "new", false, true),
        ("SyncDash_0.9.0_x64-setup.exe", "", false, false),
        ("SyncDash_0.9.0_x64-setup.exe", "stale", true, false),
        ("Other_0.9.0_x64-setup.exe", "other", false, false),
        ("SyncDash_0.8.0_x64-setup.exe", "old", false, false),
        ("SyncDash_0.9.0_arm64-setup.exe", "wrong", false, false),
        ("SyncDash.exe", "app", false, false),
    ] {
        let path = fixture.root.join(name);
        fs::write(&path, bytes).unwrap();
        let start = if after {
            SystemTime::now() + Duration::from_secs(10)
        } else {
            SystemTime::UNIX_EPOCH
        };
        assert_eq!(
            validate_setup(&path, "0.9.0", "x64", start).is_ok(),
            valid,
            "{name} {bytes}"
        );
    }
}

#[test]
fn publication_restores_the_last_executable_on_error_or_truncation() {
    use crate::windows::replace_file;
    let fixture = Fixture::new("copy");
    let source = fixture.root.join("new.exe");
    let dest = fixture.root.join("old.exe");
    fs::write(&source, "candidate").unwrap();
    for (bytes, failed) in [("partial", true), ("short", false), ("candidate", false)] {
        fs::write(&dest, "old").unwrap();
        let result = replace_file(&source, &dest, || {
            fs::write(&dest, bytes).unwrap();
            if failed {
                return Err(builder_core::BuildError::new("interrupted"));
            }
            Ok(())
        });
        assert_eq!(result.is_ok(), bytes == "candidate");
        assert_eq!(
            fs::read_to_string(&dest).unwrap(),
            if result.is_ok() { "candidate" } else { "old" }
        );
        assert!(!dest.with_extension("exe.previous").exists());
    }
}

#[test]
fn embedded_webviews_require_both_entry_points_and_their_assets() {
    use crate::artifacts::verify_webviews;
    let fixture = Fixture::new("webviews");
    let root = &fixture.root;
    fs::create_dir(root.join("assets")).unwrap();
    for name in [
        "index.html",
        "assets/main.js",
        "assets/progress.js",
        "assets/shared.css",
        "assets/shared.js",
        "assets/vendor.js",
        "assets/modulepreload-polyfill.js",
    ] {
        fs::write(root.join(name), "fixture").unwrap();
    }
    assert!(verify_webviews(root).is_err());
    fs::write(root.join("progress.html"), "fixture").unwrap();
    verify_webviews(root).unwrap();
    fs::write(root.join("assets/shared.js"), []).unwrap();
    assert!(verify_webviews(root).is_err());
}
