//! Validation of persisted settings and relationships among root phrases.

use crate::fs::vfs::spec::{
    default_port, is_peer_scheme, parse, EndpointSpec, RootSpec, KNOWN_SCHEMES,
};
use crate::job::model::{Job, SingleTargetJob};
use crate::model::plan::Side;

impl Job {
    /// Validate every persisted engine setting before the job can be compared or written.
    pub fn validate(&self) -> Result<(), String> {
        validate_choice("mode", &self.mode, &["mirror", "sync", "enrich"])?;
        validate_choice(
            "rigor",
            &self.rigor,
            &[
                "quick", "fast", "balanced", "standard", "paranoid", "custom",
            ],
        )?;
        if let Some(evidence) = self.evidence.as_deref() {
            validate_choice("evidence", evidence, &["none", "sampled", "full"])?;
        }
        validate_choice("symlinks", &self.symlinks, &["exclude", "direct"])?;
        validate_choice(
            "on_conflict",
            &self.on_conflict,
            &["report", "copy", "newer"],
        )?;

        validate_ratio("min_free_pct", self.min_free_pct)?;
        validate_non_negative("max_delete_ratio", self.max_delete_ratio)?;
        if self.max_conflicts < -1 {
            return Err("max_conflicts must be -1 (unlimited) or zero or greater".into());
        }
        if let Some(parallel) = self.parallel {
            if !(1..=16).contains(&parallel) {
                return Err("parallel must be between 1 and 16".into());
            }
        }
        if self.autoscan_interval_secs == Some(0) {
            return Err(
                "autoscan_interval_secs must be at least 1 when AutoScan is enabled".into(),
            );
        }
        if self.autoscan_auto_apply && self.autoscan_interval_secs.is_none() {
            return Err("autoscan_auto_apply requires autoscan_interval_secs".into());
        }
        if let Some(path) = &self.archive {
            let raw = path.to_string_lossy();
            if raw.trim().is_empty() || !matches!(parse(&raw), RootSpec::Local(_)) {
                return Err("archive must name a local or mounted file".into());
            }
        }

        if self.shared_history {
            if self.mode != "sync" || self.archive.is_none() || self.targets.len() != 1 {
                return Err("Shared history requires Sync mode, one target and a separate local archive for this device".into());
            }
            if self.on_conflict != "report" {
                return Err("Shared history requires Report conflicts so switching devices cannot pick a different winner".into());
            }
            for root in [&self.source, &self.targets[0]] {
                if let RootSpec::Endpoint(endpoint) = parse(root) {
                    if !matches!(endpoint.scheme.as_str(), "ssh" | "sftp") {
                        return Err(
                            "Shared history supports local, mounted, SSH and SFTP folders".into(),
                        );
                    }
                }
            }
        }
        self.validate_roots()
    }

    /// Validate the entire target set before selecting even one spoke for execution.
    pub fn validate_roots(&self) -> Result<(), String> {
        if self.targets.is_empty() {
            return Err("a job must contain at least one target root".into());
        }
        if self.targets.len() > 1 {
            if self.mode == "sync" {
                return Err("sync mode does not support multiple targets (N-way merge needs version-vector attribution) — use paired sync jobs instead (hub-and-spoke)".into());
            }
            if self
                .targets
                .iter()
                .any(|target| crate::fs::vfs::spec::is_peer(target))
            {
                return Err("peer:// targets do not support multiple targets yet".into());
            }
        }
        validate_root_relationships(&self.source, self.targets.iter().map(String::as_str))
    }

    /// Validate a single draft or persisted root without connecting. Only local paths return
    /// `None`. Never echo an invalid phrase, which may contain pasted credentials.
    pub fn validated_endpoint(side: Side, raw: &str) -> Result<Option<EndpointSpec>, String> {
        let label = side.as_str();
        if raw.trim().is_empty() {
            return Err(format!("{label} root cannot be empty"));
        }
        match parse(raw) {
            RootSpec::Local(_) => Ok(None),
            RootSpec::UnknownScheme { scheme, .. } => Err(format!(
                "{label}: unknown scheme '{scheme}://' — refusing to treat it as a local path (known: {})",
                KNOWN_SCHEMES.join(", ")
            )),
            RootSpec::Endpoint(endpoint) => {
                endpoint.validate().map_err(|error| format!("{label}: {error}"))?;
                if side == Side::Source && is_peer_scheme(&endpoint.scheme) {
                    return Err("source: a peer root can only be the target — this side packs, the far side applies".into());
                }
                Ok(Some(endpoint))
            }
        }
    }

    /// Bind the persisted configuration to exactly one target before entering a phrase-based
    /// compare or apply pipeline.
    pub fn select_target(&self, target_index: usize) -> Result<SingleTargetJob, String> {
        self.validate()?;
        let target = self.targets.get(target_index).cloned().ok_or_else(|| {
            format!(
                "target index {target_index} is out of range ({} total)",
                self.targets.len()
            )
        })?;
        let mut configuration = self.clone();
        configuration.targets = vec![target];
        Ok(SingleTargetJob {
            configuration,
            target_index,
        })
    }
}

fn validate_choice(field: &str, value: &str, accepted: &[&str]) -> Result<(), String> {
    if accepted.contains(&value) {
        Ok(())
    } else {
        Err(format!(
            "{field} must be one of {} (got '{value}')",
            accepted.join(", ")
        ))
    }
}

fn validate_ratio(field: &str, value: f64) -> Result<(), String> {
    if !value.is_finite() {
        return Err(format!("{field} must be a finite number"));
    }
    if !(0.0..=1.0).contains(&value) {
        return Err(format!("{field} must be between 0 and 1"));
    }
    Ok(())
}

fn validate_non_negative(field: &str, value: f64) -> Result<(), String> {
    if !value.is_finite() {
        return Err(format!("{field} must be a finite number"));
    }
    if value < 0.0 {
        return Err(format!("{field} must be zero or greater"));
    }
    Ok(())
}

enum Location {
    Local(String),
    Remote(EndpointSpec),
}

struct ComparableRoot {
    location: Location,
    segments: Vec<String>,
}

impl ComparableRoot {
    fn parse(side: Side, raw: &str) -> Result<Self, String> {
        let Some(mut endpoint) = Job::validated_endpoint(side, raw)? else {
            return Ok(comparable_local_root(raw));
        };
        if let Ok(address) = endpoint.host.parse::<std::net::Ipv6Addr>() {
            endpoint.host = address.to_string();
        }
        let segments = endpoint
            .root
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|segment| {
                if endpoint.scheme == "smb" {
                    segment.to_lowercase()
                } else {
                    segment.to_string()
                }
            })
            .collect();
        Ok(Self {
            location: Location::Remote(endpoint),
            segments,
        })
    }

    fn overlaps(&self, other: &Self) -> bool {
        let same_location = match (&self.location, &other.location) {
            (Location::Local(a), Location::Local(b)) => a == b,
            (Location::Remote(a), Location::Remote(b)) => same_endpoint(a, b),
            _ => false,
        };
        same_location
            && (self.segments.starts_with(&other.segments)
                || other.segments.starts_with(&self.segments))
    }
}

fn same_endpoint(a: &EndpointSpec, b: &EndpointSpec) -> bool {
    let uses_ssh = |scheme: &str| matches!(scheme, "sftp" | "ssh" | "peer");
    let ssh_pair = uses_ssh(&a.scheme) && uses_ssh(&b.scheme);
    if (!ssh_pair && a.scheme != b.scheme)
        || !a
            .host
            .trim_end_matches('.')
            .eq_ignore_ascii_case(b.host.trim_end_matches('.'))
    {
        return false;
    }
    // OpenSSH may fill in the account and port from a Host stanza. Missing values cannot
    // establish that two paths on the same SSH host are independent.
    let port = |endpoint: &EndpointSpec| match endpoint.scheme.as_str() {
        "ssh" | "peer" => endpoint.port,
        _ => Some(endpoint.port.unwrap_or(default_port(&endpoint.scheme))),
    };
    let same_user = a.user == b.user || (ssh_pair && (a.user.is_none() || b.user.is_none()));
    same_user && !matches!((port(a), port(b)), (Some(x), Some(y)) if x != y)
}

fn comparable_local_root(raw: &str) -> ComparableRoot {
    let unified = raw.trim().replace('\\', "/");
    // Case folding is decided per root spelling, plus one true host fact: on a Windows host every
    // local root passes through Win32 name folding regardless of how it is spelled. The host check
    // deliberately stops there — a UNC or drive-lettered spelling folds on any host, and a posix
    // spelling on macOS is left alone because APFS may be case-sensitive; overlap detection here
    // may claim less than the volume folds, never more than the spelling proves.
    let windows = crate::foundation::host::HostOs::CURRENT
        == crate::foundation::host::HostOs::Windows
        || unified.starts_with("//")
        || unified.as_bytes().get(1) == Some(&b':');
    let normalized = if windows {
        unified.to_lowercase()
    } else {
        unified
    };
    let prefix = if normalized.starts_with("//") {
        "//"
    } else if normalized.starts_with('/') {
        "/"
    } else if normalized.as_bytes().get(1) == Some(&b':') {
        &normalized[..2]
    } else {
        ""
    };
    let body = normalized
        .strip_prefix(prefix)
        .unwrap_or(&normalized)
        .trim_start_matches('/');
    let mut segments = Vec::new();
    for segment in body
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
    {
        if segment == ".." {
            if matches!(segments.last().map(String::as_str), Some(last) if last != "..") {
                segments.pop();
            } else if prefix.is_empty() {
                segments.push(segment.to_string());
            }
        } else {
            segments.push(segment.to_string());
        }
    }
    ComparableRoot {
        location: Location::Local(prefix.to_string()),
        segments,
    }
}

fn validate_root_relationships<'a>(
    source: &str,
    targets: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    let source = ComparableRoot::parse(Side::Source, source)?;
    let mut seen = Vec::<ComparableRoot>::new();
    for (index, raw) in targets.into_iter().enumerate() {
        let target = ComparableRoot::parse(Side::Target, raw)?;
        if source.overlaps(&target) {
            if source.segments == target.segments {
                return Err("source and target must be different directories".into());
            }
            if target.segments.len() > source.segments.len() {
                return Err("target cannot be nested inside source".into());
            }
            return Err("source cannot be nested inside target".into());
        }
        if let Location::Remote(endpoint) = &target.location {
            if is_peer_scheme(&endpoint.scheme) {
                validate_peer_source(&source, endpoint)?;
            }
        }
        // A mirror of an ancestor could trash the second destination before its turn.
        if let Some(previous) = seen.iter().position(|root| root.overlaps(&target)) {
            if seen[previous].segments == target.segments {
                return Err(format!("target {} duplicates an earlier target", index + 1));
            }
            return Err(format!(
                "targets {} and {} cannot be nested inside one another",
                previous + 1,
                index + 1,
            ));
        }
        seen.push(target);
    }
    Ok(())
}

fn validate_peer_source(source: &ComparableRoot, peer: &EndpointSpec) -> Result<(), String> {
    if !matches!(source.location, Location::Local(_)) {
        return Err("a peer:// target requires a local or mounted source directory".into());
    }
    if let Some(mount) = peer.opt("mount").filter(|value| !value.is_empty()) {
        if !matches!(parse(mount), RootSpec::Local(_)) {
            return Err("a peer pull mount must be a local or mounted directory".into());
        }
        if source.overlaps(&comparable_local_root(mount)) {
            return Err("the peer pull mount and the source cannot overlap".into());
        }
    }
    Ok(())
}

pub fn validate_root_pair(source: &str, target: &str) -> Result<(), String> {
    validate_root_relationships(source, [target])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_job() -> Job {
        Job {
            source: "/data/source".into(),
            targets: vec!["/data/target".into()],
            ..Default::default()
        }
    }

    #[test]
    fn persisted_choices_are_closed_vocabularies() {
        let cases = [
            ("mode", "unknown"),
            ("rigor", "typo"),
            ("evidence", "sometimes"),
            ("symlinks", "follow"),
            ("on_conflict", "overwrite"),
        ];
        for (field, value) in cases {
            let mut job = valid_job();
            match field {
                "mode" => job.mode = value.into(),
                "rigor" => job.rigor = value.into(),
                "evidence" => job.evidence = Some(value.into()),
                "symlinks" => job.symlinks = value.into(),
                "on_conflict" => job.on_conflict = value.into(),
                _ => unreachable!(),
            }
            let error = job.validate().unwrap_err();
            assert!(error.contains(field), "{field}: {error}");
        }
    }

    #[test]
    fn numeric_settings_refuse_non_finite_and_out_of_range_values() {
        for (field, value) in [
            ("min_free_pct", f64::NAN),
            ("min_free_pct", -0.1),
            ("min_free_pct", 1.1),
            ("max_delete_ratio", f64::INFINITY),
            ("max_delete_ratio", -0.1),
        ] {
            let mut job = valid_job();
            if field == "min_free_pct" {
                job.min_free_pct = value;
            } else {
                job.max_delete_ratio = value;
            }
            let error = job.validate().unwrap_err();
            assert!(error.contains(field), "{field}: {error}");
        }

        let mut job = valid_job();
        job.max_delete_ratio = 1.1;
        assert!(
            job.validate().is_ok(),
            "a ratio >= 1 disables the deletion gate"
        );
        let mut job = valid_job();
        job.parallel = Some(17);
        assert!(job.validate().unwrap_err().contains("parallel"));
        let mut job = valid_job();
        job.max_conflicts = -2;
        assert!(job.validate().unwrap_err().contains("max_conflicts"));
        let mut job = valid_job();
        job.autoscan_interval_secs = Some(0);
        assert!(job
            .validate()
            .unwrap_err()
            .contains("autoscan_interval_secs"));
        let mut job = valid_job();
        job.autoscan_auto_apply = true;
        assert!(job.validate().unwrap_err().contains("autoscan_auto_apply"));
    }

    #[test]
    fn roots_must_be_present_distinct_and_not_nested() {
        let mut job = valid_job();
        job.targets.clear();
        assert!(job
            .validate()
            .unwrap_err()
            .contains("at least one target root"));

        let mut job = valid_job();
        job.source.clear();
        assert!(job
            .validate()
            .unwrap_err()
            .contains("source root cannot be empty"));

        let mut job = valid_job();
        job.targets[0] = "/data/source".into();
        assert!(job
            .validate()
            .unwrap_err()
            .contains("different directories"));

        let mut job = valid_job();
        job.targets[0] = "/data/source/child".into();
        assert!(job
            .validate()
            .unwrap_err()
            .contains("target cannot be nested"));

        let mut job = valid_job();
        job.source = r"C:\Data\Source".into();
        job.targets[0] = "c:/data/source/child".into();
        assert!(job
            .validate()
            .unwrap_err()
            .contains("target cannot be nested"));

        let mut job = valid_job();
        job.targets = vec!["/data/a".into(), "/data/a".into()];
        assert!(job.validate().unwrap_err().contains("duplicates"));

        let mut job = valid_job();
        job.source = "sftp://user@host/data/source".into();
        job.targets[0] = "sftp://user@HOST:22/data/source/child".into();
        assert!(job
            .validate()
            .unwrap_err()
            .contains("target cannot be nested"));

        let mut job = valid_job();
        job.source = "sftp://user@host/data".into();
        job.targets[0] = "sftp://user@host/data/../escape".into();
        assert!(job
            .validate()
            .unwrap_err()
            .contains("cannot contain a '..'"));
    }

    #[test]
    fn overlapping_destinations_block_every_spoke_before_selection() {
        for (parent, child) in [
            ("/backups", "/backups/daily"),
            (r"\\nas\Backup", "//NAS/backup/nightly"),
            ("smb://nas/Data", "smb://NAS/data/daily"),
            (
                "sftp://user@host/archive",
                "sftp://user@HOST:22/archive/team",
            ),
            (
                "ssh://cloud/backups",
                "sftp://alice@CLOUD:2200/backups/nightly",
            ),
        ] {
            for targets in [[parent, child], [child, parent]] {
                let mut job = valid_job();
                job.targets = targets.map(String::from).into();
                for index in 0..2 {
                    let error = job.select_target(index).unwrap_err();
                    assert!(error.contains("cannot be nested"), "{targets:?}: {error}");
                }
            }
        }
    }

    #[test]
    fn ssh_overlap_accounts_for_alias_defaults_and_explicit_distinctions() {
        let source = "ssh://alice@server:2222/data";
        for target in [
            "ssh://SERVER/data/",
            "ssh://server./data",
            "ssh://alice@server/data/work",
            "sftp://alice@SERVER:2222/data",
            "sftp://alice@server:2222/data/sub",
            "peer://server/data",
        ] {
            assert!(validate_root_pair(source, target).is_err(), "{target}");
        }
        for target in [
            "ssh://alice@server:22/data",
            "sftp://alice@server/data",
            "ssh://bob@server:2222/data",
            "ssh://server/Data",
            "ssh://server/data-archive",
            "ssh://other/data",
        ] {
            validate_root_pair(source, target).unwrap();
        }
        assert!(validate_root_pair(
            "sftp://alice@[fd00:0:0:0:0:0:0:1]/data",
            "ssh://[fd00::1]/data/work"
        )
        .is_err());
    }

    #[test]
    fn archives_cannot_silently_treat_an_endpoint_as_a_local_file() {
        let mut job = valid_job();
        job.mode = "sync".into();
        for path in ["ssh://host/archive.jsonl", "sfpt://host/file", "  "] {
            job.archive = Some(path.into());
            assert!(job.validate().unwrap_err().contains("archive"));
        }
        for path in ["/archives/project.jsonl", r"\\nas\archives\project.jsonl"] {
            job.archive = Some(path.into());
            job.validate().unwrap();
        }
    }

    #[test]
    fn invalid_root_errors_omit_raw_credentials() {
        for target in [
            "ssh://alice:private@server/data",
            "sftp://alice%3Aprivate@server/data",
            "peer://server/data|password=private",
            "sfpt://alice:private@server/data",
        ] {
            let mut job = valid_job();
            job.targets[0] = target.into();
            let error = job.validate().unwrap_err();
            assert!(!error.contains("private"), "{error}");
            assert!(error.contains("target"), "{error}");
        }
    }

    #[test]
    fn peer_requires_a_local_source_and_a_separate_local_pull_mount() {
        let peer = "peer://remote/data";
        assert!(validate_root_pair(peer, "/backups").is_err());
        assert!(validate_root_pair("ssh://cloud/data", peer).is_err());
        for mount in ["/source", "/source/local", "/", "ssh://cloud/data"] {
            assert!(validate_root_pair("/source", &format!("{peer}|mount={mount}")).is_err());
        }
        validate_root_pair("/source", "peer://remote/data|mount=/mnt/backup").unwrap();
    }

    #[test]
    fn single_target_job_binds_one_validated_target_index() {
        let mut job = valid_job();
        job.mode = "mirror".into();
        job.targets.push("/data/backup".into());
        let selected = job.select_target(1).unwrap();
        assert_eq!(selected.target_index(), 1);
        assert_eq!(selected.target(), "/data/backup");
        assert_eq!(selected.configuration().targets, vec!["/data/backup"]);

        let error = job.select_target(2).unwrap_err();
        assert!(error.contains("out of range"));
    }
}
