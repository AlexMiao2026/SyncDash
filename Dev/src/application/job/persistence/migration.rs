//! Ordered, one-way migrations from legacy TOML shapes into the current in-memory schema.

use serde::de::DeserializeOwned;

use crate::job::model::Job;

/// Apply every migration newer than the schema declared by the file. Individual migrations never
/// stamp the version: the codec does that once after the whole ordered sequence succeeds.
pub(super) fn migrate(job: &mut Job, text: &str) -> Result<(), String> {
    if job.schema < 5 && job.shared_history {
        return Err("shared_history requires job schema 5. Upgrade both clients first".into());
    }
    if job.schema >= 4 {
        return Ok(());
    }

    // Decode only fields owned by this schema. Retired peer keys cannot override a target list.
    let mut fields: toml::Table =
        toml::from_str(text).map_err(|error| format!("cannot read legacy settings: {error}"))?;
    if job.schema < 2 {
        migrate_v1_junk_presets(job, &mut fields)?;
    }
    let mut target = take_setting(&mut fields, "target")?;
    if job.schema < 3 && job.targets.is_empty() {
        migrate_v2_peer_target(&mut target, &mut fields)?;
    }
    migrate_v3_current_schema(job, target, &mut fields)
}

fn take_setting<T: DeserializeOwned>(
    fields: &mut toml::Table,
    key: &str,
) -> Result<Option<T>, String> {
    let Some(value) = fields.remove(key) else {
        return Ok(None);
    };
    // Value::try_into turns TOML dates into strings, unlike direct job deserialization.
    if value.is_datetime() {
        return Err(format!("legacy setting '{key}' cannot be a date or time"));
    }
    value
        .try_into()
        .map(Some)
        .map_err(|error| format!("cannot read legacy setting '{key}': {error}"))
}

/// v1 → v2: materialize junk rules in `exclude`, preserving the exact old filter behavior.
fn migrate_v1_junk_presets(job: &mut Job, fields: &mut toml::Table) -> Result<(), String> {
    use crate::job::junk::{expand_junk_presets, same_exclude_entry};
    let os: Option<String> = take_setting(fields, "os_excludes")?;
    let mut ids: Vec<&str> = match os.as_deref().unwrap_or("auto").trim() {
        "off" => vec![],
        "windows" => vec!["windows"],
        "mac" => vec!["macos"],
        _ => vec!["windows", "macos"],
    };
    if take_setting(fields, "dev_excludes")?.unwrap_or(false) {
        ids.push("dev");
    }
    let mut merged = expand_junk_presets(ids);
    merged.retain(|pattern| {
        !job.exclude
            .iter()
            .any(|entry| same_exclude_entry(entry, pattern))
    });
    merged.append(&mut job.exclude);
    job.exclude = merged;
    Ok(())
}

/// v2 → v3: the scalar target is the peer's pull mount and must never replace a broken peer.
fn migrate_v2_peer_target(
    target: &mut Option<String>,
    fields: &mut toml::Table,
) -> Result<(), String> {
    use crate::fs::vfs::spec::{is_peer_scheme, parse, RootSpec};
    use crate::model::plan::Side;

    let host = take_setting::<String>(fields, "remote_host")?;
    let root = take_setting::<String>(fields, "remote_root")?.unwrap_or_default();
    let exe = take_setting::<String>(fields, "remote_exe")?.unwrap_or_default();
    let raw_target = target.as_deref().unwrap_or_default();
    // The old editor cleared each field independently. Only remote_host selected a peer.
    let Some(host) = host else {
        if !root.trim().is_empty() || !exe.trim().is_empty() {
            let endpoint = Job::validated_endpoint(Side::Target, raw_target)?;
            if endpoint.is_some_and(|endpoint| is_peer_scheme(&endpoint.scheme)) {
                return Err(
                    "legacy peer settings conflict with a peer target without remote_host".into(),
                );
            }
        }
        return Ok(());
    };
    let (host, root, exe) = (host.trim(), root.as_str(), exe.trim());
    if host.is_empty() {
        return Err("legacy remote_host cannot be empty".into());
    }
    let mount = raw_target.trim();
    if !mount.is_empty() && mount != raw_target {
        return Err("legacy target has whitespace that a peer mount would discard".into());
    }
    // Legacy paths are literal. The phrase grammar would reinterpret these as options or a path.
    if host.contains('/')
        || [host, root, exe, mount]
            .iter()
            .any(|part| part.contains('|'))
    {
        return Err("legacy peer fields contain a reserved phrase separator".into());
    }
    // The legacy CLI passed this argument verbatim. Peer phrases restore a leading slash
    // on POSIX and treat every backslash as a separator, even on a POSIX host.
    let posix = root.starts_with('/') && !root.starts_with("//") && !root.contains('\\');
    let windows =
        matches!(root.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
    if !posix && !windows {
        return Err("legacy remote_root needs an absolute POSIX path with forward slashes or an absolute Windows drive path".into());
    }
    let root = root.replace('\\', "/");
    if root.trim_end_matches('/').ends_with(char::is_whitespace) {
        return Err(
            "legacy remote_root ends in whitespace that a peer phrase would discard".into(),
        );
    }
    let mut phrase = format!("peer://{host}/{}", root.trim_matches('/'));
    if !exe.is_empty() {
        phrase.push_str(&format!("|exe={exe}"));
    }
    if !mount.is_empty() {
        phrase.push_str(&format!("|mount={mount}"));
    }
    let RootSpec::Endpoint(endpoint) = parse(&phrase) else {
        return Err("invalid legacy peer target".into());
    };
    endpoint
        .validate_account()
        .map_err(|reason| format!("invalid legacy remote_host or peer path: {reason}"))?;
    *target = Some(phrase);
    Ok(())
}

/// v3 → v4: remove settings that duplicated current target, AutoScan, and evidence policy.
fn migrate_v3_current_schema(
    job: &mut Job,
    target: Option<String>,
    fields: &mut toml::Table,
) -> Result<(), String> {
    if job.targets.is_empty() {
        let target =
            target.ok_or_else(|| "legacy job has neither `target` nor `targets`".to_string())?;
        job.targets.push(target);
    }
    job.autoscan_interval_secs = take_setting(fields, "watch_interval_secs")?;
    job.autoscan_auto_apply = take_setting(fields, "watch_auto_apply")?.unwrap_or(false);
    if take_setting(fields, "no_hash")?.unwrap_or(false) {
        let verify_writes = job.rigor_resolved().verify_writes;
        job.rigor = "custom".into();
        job.evidence = Some("none".into());
        job.use_cache = Some(false);
        job.escalate = Some(false);
        job.verify_writes = Some(verify_writes);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::junk::expand_junk_presets;
    use crate::job::SCHEMA;
    use crate::pipeline::filter::PathFilter;

    use crate::job::persistence::codec::file_schema_at;
    use crate::job::persistence::registry::{load, load_registered_path, validate_job_id};

    fn write_job(tag: &str, text: &str) -> std::path::PathBuf {
        let id = crate::foundation::token::random_token_128().unwrap();
        let path = std::env::temp_dir().join(format!("syncdash-job-{tag}-{id}.toml"));
        std::fs::write(&path, text).unwrap();
        path
    }

    fn load_text(tag: &str, text: &str) -> Job {
        let path = write_job(tag, text);
        let (_, job) = load(&path.to_string_lossy()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), text.as_bytes());
        std::fs::remove_file(path).unwrap();
        job
    }

    fn assert_rejected(text: &str, reason: &str) {
        let path = write_job("invalid", text);
        for registered in [false, true] {
            let result = if registered {
                load_registered_path(&path)
            } else {
                load(&path.to_string_lossy())
            };
            assert_eq!(std::fs::read(&path).unwrap(), text.as_bytes());
            let error = result.unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
            assert!(error.to_string().contains(reason), "{reason}: {error}");
        }
        std::fs::remove_file(path).unwrap();
    }

    const HEAD: &str = "mode = 'mirror'\nsource = 'S'\ntarget = 'T'\n";

    #[test]
    fn bad_legacy_settings_block_both_loaders_before_identity_assignment() {
        let mounted =
            "# keep this job\nmode = 'mirror'\nsource = '/work/code'\ntarget = '/mnt/code'\n";
        for (settings, field) in [
            ("os_excludes = 1\ndev_excludes = true", "os_excludes"),
            ("os_excludes = 'off'\ndev_excludes = 'yes'", "dev_excludes"),
            ("remote_host = 42\nremote_root = '/code'", "remote_host"),
            (
                "remote_host = 'studio'\nremote_root = 2026-12-31",
                "remote_root",
            ),
            ("remote_host = 'studio'\nremote_root = false", "remote_root"),
            (
                "remote_host = 'studio'\nremote_root = '/code'\nremote_exe = 7",
                "remote_exe",
            ),
            ("remote_host = 'studio'", "remote_root"),
            ("remote_host = 'studio'\nremote_root = ' '", "remote_root"),
            ("remote_host = ' '\nremote_root = '/code'", "remote_host"),
            ("remote_host = ''", "remote_host"),
            (
                "remote_host = 'bad host'\nremote_root = '/code'",
                "remote_host",
            ),
            ("remote_root = false", "remote_root"),
            ("remote_exe = 7", "remote_exe"),
            (
                "remote_host = 'studio'\nremote_root = '/code|key=other'",
                "separator",
            ),
            ("watch_interval_secs = -1", "watch_interval_secs"),
            ("watch_auto_apply = 1", "watch_auto_apply"),
            ("no_hash = 'false'", "no_hash"),
        ] {
            assert_rejected(&format!("{mounted}{settings}\n"), field);
            if !field.ends_with("_excludes") {
                assert_rejected(&format!("schema = 2\n{mounted}{settings}\n"), field);
            }
        }
    }

    #[test]
    fn leftover_peer_strings_need_an_unambiguous_target_when_the_host_is_absent() {
        for leftover in [
            "remote_root = 'old/project'",
            "remote_exe = '~/bin/syncdash'",
        ] {
            let local = load_text("host-cleared", &format!("{HEAD}{leftover}\n"));
            assert_eq!(local.targets, ["T"]);
        }
        let base = "schema = 2\nmode = 'mirror'\nsource = '/src'\nremote_root = '/data'\n";
        let sftp = load_text(
            "old-vfs",
            &format!("{base}target = 'sftp://ben@studio/code'\n"),
        );
        assert_eq!(sftp.targets, ["sftp://ben@studio/code"]);
        assert!(!crate::run::is_peer_job(&sftp));
        assert_rejected(base, "target");
        assert_rejected(&format!("{base}target = ' '\n"), "target");
        assert_rejected(
            &format!("{base}target = 'peer://other/data'\n"),
            "remote_host",
        );
        assert_rejected(
            &format!("{base}target = 'unknown://other/data'\n"),
            "unknown scheme",
        );
    }

    #[test]
    fn legacy_pull_mount_cannot_be_trimmed_to_a_different_directory() {
        let base = "schema = 2\nmode = 'sync'\nsource = '/src'\nremote_host = 'studio'\nremote_root = '/srv/code'\n";
        for mount in [" /mnt/code", "/mnt/code ", r"\\studio\Code Share "] {
            assert_rejected(&format!("{base}target = '{mount}'\n"), "legacy target");
        }
        let valid = load_text("pull-space", &format!("{base}target = '/mnt/Code Share'\n"));
        assert_eq!(
            crate::run::peer_pull_mount(&valid),
            Some("/mnt/Code Share".into())
        );
    }

    #[test]
    fn legacy_peer_roots_that_would_change_directories_are_refused() {
        for root in [
            "work/code",
            "./work/code",
            "~/code",
            "D:work",
            r"\work\code",
            r"\\studio\work\code",
            "//studio/work/code",
            r"/work/project\name",
            " /work/code",
            "/work/code ",
            "/work/code /",
        ] {
            for schema in [1, 2] {
                let text = format!(
                    "schema = {schema}\nmode = 'mirror'\nsource = '/work/code'\n\
                     target = '/mnt/code'\nremote_host = 'studio'\nremote_root = '{root}'\n"
                );
                assert_rejected(&text, "remote_root");
            }
        }
    }

    #[test]
    fn inactive_legacy_fields_do_not_override_or_invalidate_newer_settings() {
        let list = load_text(
            "v2-list",
            &format!(
                "schema = 2\n{HEAD}targets = ['A', 'B']\nremote_host = 'old'\nremote_exe = 7\n\
                 remote_root = 'work/code'\nos_excludes = 1\nexclude = ['*/private/']\nwatch_interval_secs = 60\n"
            ),
        );
        assert_eq!(list.targets, ["A", "B"]);
        assert_eq!(list.exclude, ["*/private/"]);
        assert_eq!(list.autoscan_interval_secs, Some(60));

        let scalar = load_text(
            "v3-retired",
            &format!("schema = 3\n{HEAD}remote_host = 7\n"),
        );
        assert_eq!(scalar.targets, ["T"]);

        let current = load_text(
            "v4-retired",
            &format!("schema = 4\n{HEAD}targets = ['A']\nwatch_auto_apply = 7\nno_hash = 1\n"),
        );
        assert_eq!(current.targets, ["A"]);
        assert!(!current.autoscan_auto_apply);
        assert!(current.rigor_resolved().hash);
    }

    #[test]
    fn v1_migration_is_ordered_idempotent_and_preserves_user_rules() {
        let job = load_text(
            "auto-dev",
            &format!("{HEAD}os_excludes = 'auto'\ndev_excludes = true\n"),
        );
        assert_eq!(job.schema, SCHEMA);
        assert_eq!(
            job.exclude,
            expand_junk_presets(["windows", "macos", "dev"])
        );
        let filter = PathFilter::build(&job.include, &job.exclude);
        assert!(!filter.pass_file("a/Thumbs.db"));
        assert!(!filter.pass_file("a/.DS_Store"));
        assert!(!filter.pass_dir("proj/.git").0);

        let job = load_text("implicit", HEAD);
        assert_eq!(job.exclude, expand_junk_presets(["windows", "macos"]));

        let job = load_text("off", &format!("{HEAD}os_excludes = 'off'\n"));
        assert!(job.exclude.is_empty());

        let job = load_text("mac", &format!("{HEAD}os_excludes = 'mac'\n"));
        assert_eq!(job.exclude, expand_junk_presets(["macos"]));
        assert!(!PathFilter::build(&[], &job.exclude).pass_file("a/.DS_Store"));
        assert!(PathFilter::build(&[], &job.exclude).pass_file("a/Thumbs.db"));

        let job = load_text(
            "mixed",
            &format!("{HEAD}os_excludes = 'windows'\nexclude = ['*/big_temp/', '*\\Thumbs.db', '!*/keep.log']\n"),
        );
        assert_eq!(
            job.exclude
                .iter()
                .filter(|entry| entry.to_lowercase().contains("thumbs.db"))
                .count(),
            1
        );
        assert!(job.exclude.contains(&"*/big_temp/".to_string()));
        assert!(job.exclude.contains(&"!*/keep.log".to_string()));
        let filter = PathFilter::build(&[], &job.exclude);
        assert!(!filter.pass_file("x/big_temp/f"));
        assert!(filter.pass_file("x/keep.log"));

        let job = load_text(
            "v2",
            &format!("schema = 2\n{HEAD}exclude = ['*/only_this/']\n"),
        );
        assert_eq!(job.exclude, vec!["*/only_this/".to_string()]);
        let job = load_text("v2-empty", &format!("schema = 2\n{HEAD}"));
        assert!(job.exclude.is_empty());

        let job = load_text(
            "v1-peer",
            "mode = 'mirror'\nsource = 'S'\ntarget = 'T'\nos_excludes = 'windows'\n\
             remote_host = 'mac'\nremote_root = '/Users/ben/x'\n",
        );
        assert_eq!(job.schema, SCHEMA);
        assert_eq!(job.exclude, expand_junk_presets(["windows"]));
        assert_eq!(job.targets, vec!["peer://mac/Users/ben/x|mount=T"]);
    }

    #[test]
    fn a_v2_peer_job_migrates_into_one_phrase_without_losing_the_pull_path() {
        let job = load_text(
            "v2-peer",
            "schema = 2\nmode = 'sync'\nsource = 'D:\\Code\\x'\ntarget = '\\\\mac\\share\\x'\n\
             remote_host = 'mac'\nremote_root = '/Users/ben/Code/x'\nremote_exe = '~/bin/syncdash'\n",
        );
        assert_eq!(job.schema, SCHEMA);
        assert_eq!(
            job.targets,
            vec![r"peer://mac/Users/ben/Code/x|exe=~/bin/syncdash|mount=\\mac\share\x".to_string()]
        );
        assert!(crate::fs::vfs::spec::is_peer(&job.targets[0]));
        let crate::fs::vfs::spec::RootSpec::Endpoint(root) =
            crate::fs::vfs::spec::parse(&job.targets[0])
        else {
            panic!("a migrated peer target must parse as an endpoint root")
        };
        assert_eq!(root.host, "mac");
        assert_eq!(root.root, "Users/ben/Code/x");
        assert_eq!(root.opt("exe"), Some("~/bin/syncdash"));
        assert_eq!(root.opt("mount"), Some(r"\\mac\share\x"));

        let bare = load_text(
            "v2-peer-bare",
            "schema = 2\nmode = 'mirror'\nsource = 'D:\\Code\\x'\ntarget = ''\n\
             remote_host = 'mac'\nremote_root = '/Users/ben/x'\n",
        );
        assert_eq!(bare.targets, vec!["peer://mac/Users/ben/x".to_string()]);

        let local = load_text(
            "v2-nopeer",
            "schema = 2\nmode = 'mirror'\nsource = 'S'\ntarget = 'T'\n",
        );
        assert_eq!(local.targets, vec!["T"]);
        assert!(!crate::fs::vfs::spec::is_peer(&local.targets[0]));
    }

    #[test]
    fn legacy_peer_defaults_preserve_windows_and_posix_roots() {
        for (root, expected) in [
            (r"D:\Code\Project\", "peer://studio/D:/Code/Project"),
            ("c:/Work/My Files", "peer://studio/c:/Work/My Files"),
            ("/srv/My Files/", "peer://studio/srv/My Files"),
        ] {
            let text = format!(
                "schema = 2\nmode = 'mirror'\nsource = '/work/code'\ntargets = []\n\
                 remote_host = ' studio '\nremote_root = '{root}'\nremote_exe = '  '\n"
            );
            let path = write_job("absolute-peer", &text);
            let (_, direct) = load(&path.to_string_lossy()).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), text.as_bytes());
            let (_, registered) = load_registered_path(&path).unwrap();
            assert_eq!(direct.targets, [expected]);
            assert_eq!(registered.targets, direct.targets);
            assert!(crate::run::is_peer_job(&registered));
            assert!(crate::run::peer_pull_mount(&registered).is_none());
            registered.validate().unwrap();
            std::fs::remove_file(path).unwrap();
        }

        let root = load_text(
            "posix-root",
            &format!("schema = 2\n{HEAD}remote_host = 'studio'\nremote_root = '/'\n"),
        );
        assert_eq!(root.targets, ["peer://studio/|mount=T"]);
        assert!(crate::run::is_peer_job(&root));
        assert!(root.validate().is_err());
    }

    #[test]
    fn v3_storage_and_runtime_policy_migrate_to_current_fields() {
        let scalar = load_text(
            "v3-scalar-target",
            "schema = 3\nmode = 'mirror'\nsource = 'S'\ntarget = 'T'\n",
        );
        assert_eq!(scalar.targets, vec!["T"]);

        let list = load_text(
            "v3-list-targets",
            "schema = 3\nmode = 'mirror'\nsource = 'S'\ntarget = 'obsolete'\n\
             targets = ['A', 'B']\n",
        );
        assert_eq!(list.targets, vec!["A", "B"]);
        let serialized = toml::to_string_pretty(&list).unwrap();
        assert!(serialized.contains("targets = ["));
        assert!(!serialized.lines().any(|line| line.starts_with("target = ")));

        let migrated = load_text(
            "v3-canonical-policy",
            "schema = 3\nmode = 'mirror'\nsource = 'S'\ntarget = 'T'\n\
             rigor = 'paranoid'\nno_hash = true\nwatch_interval_secs = 45\nwatch_auto_apply = true\n",
        );
        assert_eq!(migrated.autoscan_interval_secs, Some(45));
        assert!(migrated.autoscan_auto_apply);
        assert_eq!(migrated.rigor, "custom");
        assert_eq!(migrated.evidence.as_deref(), Some("none"));
        assert_eq!(migrated.use_cache, Some(false));
        assert_eq!(migrated.escalate, Some(false));
        assert_eq!(migrated.verify_writes, Some(true));
        let resolved = migrated.rigor_resolved();
        assert!(!resolved.hash);
        assert!(resolved.verify_writes);

        let serialized = toml::to_string_pretty(&migrated).unwrap();
        for retired in ["no_hash", "watch_interval_secs", "watch_auto_apply"] {
            assert!(!serialized.lines().any(|line| line.starts_with(retired)));
        }
    }

    #[test]
    fn unsupported_current_and_future_shapes_are_refused() {
        assert_rejected(
            "schema = 4\nmode = 'mirror'\nsource = 'S'\n",
            "requires at least one target",
        );
        assert_rejected(
            "schema = 6\nmode = 'mirror'\nsource = 'S'\ntargets = ['T']\n",
            "schema v6 is newer",
        );
    }

    #[test]
    fn a_job_written_straight_to_toml_round_trips_untouched() {
        assert_eq!(Job::default().schema, SCHEMA);
        let job = Job {
            source: "S".into(),
            targets: vec!["T".into()],
            exclude: vec!["*/only_mine/".into()],
            ..Default::default()
        };
        let loaded = load_text("rt", &toml::to_string_pretty(&job).unwrap());
        assert_eq!(loaded.exclude, job.exclude);
        assert_eq!(loaded.schema, SCHEMA);
    }

    #[test]
    fn saving_stamps_the_current_schema() {
        let stale = Job {
            schema: 1,
            exclude: vec!["*/mine/".into()],
            ..Default::default()
        };
        let text = toml::to_string_pretty(&Job {
            schema: SCHEMA,
            ..stale
        })
        .unwrap();
        assert!(text.contains(&format!("schema = {SCHEMA}")));
        let job = load_text(
            "stale",
            &format!("schema = 1\n{HEAD}exclude = ['*/mine/']\n"),
        );
        assert!(job.exclude.len() > 1);
    }

    #[test]
    fn file_schema_reports_the_file_not_the_migrated_job() {
        let path = write_job("v1", &format!("{HEAD}os_excludes = 'auto'\n"));
        assert_eq!(
            crate::job::persistence::registry::file_schema(&path.to_string_lossy()).unwrap(),
            1
        );
        assert_eq!(load(&path.to_string_lossy()).unwrap().1.schema, SCHEMA);
        let _ = std::fs::remove_file(&path);

        let path = write_job("v2", &format!("schema = 2\n{HEAD}"));
        assert_eq!(
            crate::job::persistence::registry::file_schema(&path.to_string_lossy()).unwrap(),
            2
        );
        assert_eq!(load(&path.to_string_lossy()).unwrap().1.schema, SCHEMA);
        let _ = std::fs::remove_file(&path);

        let path = write_job("cur", &format!("schema = {SCHEMA}\n{HEAD}"));
        assert_eq!(
            crate::job::persistence::registry::file_schema(&path.to_string_lossy()).unwrap(),
            SCHEMA
        );
        let _ = std::fs::remove_file(&path);

        assert!(crate::job::persistence::registry::file_schema("no-such-job-exists-here").is_err());
    }

    #[test]
    fn assigning_registered_identity_preserves_legacy_schema_and_comments() {
        let text = format!(
            "# keep this explanation\n{HEAD}os_excludes = 'off'\ndev_excludes = true\n\
             remote_host = 'studio'\nremote_root = '/srv/code'\n"
        );
        let path = write_job("id-migration", &text);

        let (_, first) = load_registered_path(&path).unwrap();
        let (_, second) = load_registered_path(&path).unwrap();
        let persisted = std::fs::read_to_string(&path).unwrap();
        assert_eq!(first.job_id, second.job_id);
        validate_job_id(&first.job_id).unwrap();
        assert_eq!(file_schema_at(&path).unwrap(), 1);
        assert_eq!(persisted, format!("job_id = \"{}\"\n{text}", first.job_id));
        assert_eq!(first.targets, second.targets);
        assert_eq!(first.exclude, second.exclude);
        assert_eq!(first.exclude, expand_junk_presets(["dev"]));
        assert!(!crate::run::scan_opts(&first).filter.pass_dir("repo/.git").0);
        assert_eq!(first.targets, ["peer://studio/srv/code|mount=T"]);
        assert_eq!(crate::run::peer_pull_mount(&first), Some("T".into()));

        let _ = std::fs::remove_file(path);
    }
}
