//! A pairing code carries folder names, a witnessed agreement and explicit
//! sync rules. The receiving client supplies its own SSH alias. Decode is
//! offline. Only an approved import can contact it or create a registry entry.

pub mod baseline;

use super::{fingerprint, invalid, ArchiveTarget, Pair};
use crate::foundation::{dirs, token::is_lower_hex};
use crate::fs::vfs::spec::{parse, RootSpec};
use crate::job::{self, Job, SavedJob, SingleTargetJob};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

pub const CODE_LIMIT: usize = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invitation {
    schema: u8,
    local_folder: String,
    return_folder: String,
    local_ledger: String,
    return_ledger: String,
    head: String,
    blocks: bool,
    include: Vec<String>,
    exclude: Vec<String>,
    deletable: Vec<String>,
    case_sensitive: bool,
    symlinks: String,
    sync_mode: bool,
    require_marker: bool,
    min_free_pct: f64,
    max_delete_ratio: f64,
    versioning: bool,
    fsync: bool,
    delta: bool,
    verify_writes: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    pair: Invitation,
    checksum: String,
}

#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct PairPreview {
    pub job: Job,
    pub name: String,
    pub approval: String,
    pub head: String,
    pub helper: bool,
}

fn valid_folder(path: &str) -> bool {
    let drive =
        path.as_bytes().get(1..3) == Some(b":/") && path.as_bytes()[0].is_ascii_alphabetic();
    (drive || path.starts_with('/'))
        && !path.starts_with("//")
        && !path.contains(['|', '\\'])
        && !path.chars().any(char::is_control)
        && !path
            .trim_start_matches('/')
            .split('/')
            .any(|p| matches!(p, "" | "." | ".."))
}

fn valid_head(name: &str) -> bool {
    let Some((generation, digest)) = name.strip_suffix(".jsonl").and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    is_lower_hex(generation, 16)
        && usize::from_str_radix(generation, 16)
            .is_ok_and(|n| (1..super::store::MAX_GENERATIONS).contains(&n))
        && is_lower_hex(digest, 64)
}

fn native_folder(path: &Path) -> io::Result<String> {
    let raw = path
        .to_str()
        .ok_or_else(|| invalid("Pairing requires Unicode folder names"))?;
    let path = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    if path.starts_with('/') {
        Ok(path.to_owned())
    } else {
        Ok(path.replace('\\', "/"))
    }
}

impl Invitation {
    fn validate(&self) -> io::Result<()> {
        if self.schema != 1
            || !valid_folder(&self.local_folder)
            || !valid_folder(&self.return_folder)
            || self.local_ledger == self.return_ledger
            || !is_lower_hex(&self.local_ledger, 32)
            || !is_lower_hex(&self.return_ledger, 32)
            || !valid_head(&self.head)
        {
            return Err(invalid("Invalid or unsupported pairing code"));
        }
        Ok(())
    }

    fn encode(self) -> io::Result<String> {
        self.validate()?;
        let code = serde_json::to_string(&Envelope {
            checksum: fingerprint(&self)?,
            pair: self,
        })?;
        if code.len() > CODE_LIMIT {
            return Err(invalid("Pairing rules exceed 64 KiB"));
        }
        Ok(code)
    }
}

pub fn export(job: &SingleTargetJob) -> io::Result<String> {
    if !job.configuration().shared_history {
        return Err(invalid("Select a two-way job with shared history"));
    }
    crate::run::roots::with_pair(job, |pair| {
        let j = pair.job;
        let (local, endpoint, reversed) = match (pair.source.local_root(), pair.target.local_root())
        {
            (Some(root), None) => (root, job.target(), false),
            (None, Some(root)) => (root, j.source.as_str(), true),
            _ => {
                return Err(invalid(
                    "Pairing needs one local folder and one OpenSSH folder",
                ))
            }
        };
        let RootSpec::Endpoint(spec) = parse(endpoint) else {
            return Err(invalid("Missing SSH endpoint"));
        };
        if spec.scheme != "ssh" {
            return Err(invalid("Pairing requires OpenSSH"));
        }
        pair.source.check_helper()?;
        pair.target.check_helper()?;
        let state = pair.observe()?.revision;
        let (Some(a), Some(b), Some(head), None) = (
            state.source_ledger,
            state.target_ledger,
            state.head,
            state.repair,
        ) else {
            return Err(invalid(
                "Establish or repair shared history before pairing another device",
            ));
        };
        let (local_ledger, return_ledger) = if reversed { (a, b) } else { (b, a) };
        let local_folder = if spec.root.as_bytes().get(1..3) == Some(b":/") {
            spec.root.clone()
        } else {
            format!("/{}", spec.root)
        };
        Invitation {
            schema: 1,
            local_folder,
            return_folder: native_folder(&local.display_path().canonicalize()?)?,
            local_ledger,
            return_ledger,
            head,
            blocks: spec.has_flag("blocks"),
            include: j.include.clone(),
            exclude: j.exclude.clone(),
            deletable: j.deletable.clone(),
            case_sensitive: j.case_sensitive,
            symlinks: j.symlinks.clone(),
            sync_mode: j.sync_mode,
            require_marker: j.require_marker,
            min_free_pct: j.min_free_pct,
            max_delete_ratio: j.max_delete_ratio,
            versioning: j.versioning,
            fsync: j.fsync,
            delta: j.delta,
            verify_writes: j.rigor_resolved().verify_writes,
        }
        .encode()
    })
}

fn decode(code: &str, name: &str, host: &str) -> io::Result<(PairPreview, Invitation)> {
    if code.len() > CODE_LIMIT
        || name.len() > 160
        || name.chars().any(char::is_control)
        || host.len() > 512
        || host.contains('|')
    {
        return Err(invalid("Check the pairing code, job name and SSH host"));
    }
    job::check_new_job_name(name)?;
    let envelope: Envelope =
        serde_json::from_str(code).map_err(|_| invalid("Invalid pairing code"))?;
    let invite = envelope.pair;
    invite.validate()?;
    if fingerprint(&invite)? != envelope.checksum || !Path::new(&invite.local_folder).is_absolute()
    {
        return Err(invalid(
            "This code is damaged or belongs to a different operating system",
        ));
    }
    let RootSpec::Endpoint(spec) = parse(host) else {
        return Err(invalid("Enter the return host as ssh://alias"));
    };
    if spec.scheme != "ssh" || !spec.root.is_empty() || !spec.options.is_empty() {
        return Err(invalid(
            "Supply only the SSH host. Configure credentials in OpenSSH on this device",
        ));
    }
    spec.validate_account().map_err(io::Error::other)?;
    let target = format!(
        "{}/{}{}",
        host.trim_end_matches('/'),
        invite.return_folder.trim_start_matches('/'),
        if invite.blocks { "|blocks" } else { "" }
    );
    let archive = dirs::archive_dir().join(format!(
        "pair-{}.jsonl",
        fingerprint(&(&envelope.checksum, name, &target))?
    ));
    let job = Job {
        mode: "sync".into(),
        source: invite.local_folder.clone(),
        targets: vec![target],
        archive: Some(archive),
        shared_history: true,
        on_conflict: "report".into(),
        verify_writes: Some(invite.verify_writes),
        include: invite.include.clone(),
        exclude: invite.exclude.clone(),
        deletable: invite.deletable.clone(),
        case_sensitive: invite.case_sensitive,
        symlinks: invite.symlinks.clone(),
        sync_mode: invite.sync_mode,
        require_marker: invite.require_marker,
        min_free_pct: invite.min_free_pct,
        max_delete_ratio: invite.max_delete_ratio,
        versioning: invite.versioning,
        fsync: invite.fsync,
        delta: invite.delta,
        ..Default::default()
    };
    job.validate().map_err(io::Error::other)?;
    let approval = fingerprint(&("pair-import-v1", name, &job, &envelope.checksum))?;
    Ok((
        PairPreview {
            job,
            approval,
            name: name.into(),
            head: invite.head.clone(),
            helper: invite.blocks,
        },
        invite,
    ))
}

pub fn preview(code: &str, name: &str, host: &str) -> io::Result<PairPreview> {
    Ok(decode(code, name, host)?.0)
}

fn pin(pair: Pair<'_>, invite: &Invitation) -> io::Result<()> {
    pair.target.check_helper()?;
    let view = pair.observe()?;
    let revision = &view.revision;
    if revision.source_ledger.as_ref() != Some(&invite.local_ledger)
        || revision.target_ledger.as_ref() != Some(&invite.return_ledger)
        || revision.head.as_ref() != Some(&invite.head)
        || revision.repair.is_some()
    {
        return Err(invalid(
            "The folders or shared version changed. Export a new pairing code",
        ));
    }
    let prefix = view.pin_prefix()?;
    let mut table = view
        .table
        .ok_or_else(|| invalid("Missing paired snapshot"))?;
    table.header.root = format!("{prefix}{}", invite.head);
    let path = pair.local_archive()?;
    let local = ArchiveTarget::open_for_write(path)?;
    let _lock = local.acquire_lock()?;
    pair.unchanged(revision)?;
    if let Some(old) = local.load_current()? {
        if old.header.root == table.header.root && old.entries == table.entries {
            return Ok(());
        }
        return Err(invalid(
            "A different local archive already exists. Choose a new job name",
        ));
    }
    let mut stage = local.parent.create_staged(&local.relative)?;
    table.write_to(&mut stage)?;
    stage.seal(true)?;
    pair.unchanged(revision)?;
    stage.commit_noreplace()
}

pub fn import(code: &str, name: &str, host: &str, approval: &str) -> io::Result<SavedJob> {
    let (preview, invite) = decode(code, name, host)?;
    if approval != preview.approval {
        return Err(invalid("The pairing preview changed. Review the job again"));
    }
    let selected = preview.job.select_target(0).map_err(io::Error::other)?;
    crate::run::roots::with_pair(&selected, |pair| pin(pair, &invite))?;
    job::save_job(name, &preview.job, None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_paths_and_heads_must_be_unambiguous() {
        for name in ["D:/Data/Photos", "/srv/Photos", "/Users/a/My Photos"] {
            assert!(valid_folder(name));
        }
        for name in [
            "",
            ".",
            "../Photos",
            "D:Photos",
            "//host/share",
            "/data/../photos",
            "/srv/x|key=secret",
        ] {
            assert!(!valid_folder(name));
        }
        let digest = "a".repeat(64);
        assert!(valid_head(&format!("0000000000000001-{digest}.jsonl")));
        assert!(!valid_head(&format!("0000000000000000-{digest}.jsonl")));
        assert!(!valid_head("0000000000000001-bad.jsonl"));
    }
}
