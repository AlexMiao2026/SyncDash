//! Explicit, read-only SSH folder checks. No raw error, remote banner,
//! login name, path, or identity file crosses this reporting boundary.

use crate::fs::vfs::{
    self,
    spec::{self, RootSpec},
    VfsEntryKind,
};
use crate::job::SingleTargetJob;
use crate::model::{event::SshIssue, plan::Side};
use std::time::Instant;

/// Advertised extensions usable by this connection. No write probe is performed.
#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct SftpFeatures {
    pub hardlink: bool,
    pub fsync: bool,
    pub space_query: bool,
}

#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct ConnectionCheck {
    pub side: Side,
    pub host: String,
    pub protocol: String,
    #[ts(type = "number")]
    pub connect_ms: u64,
    #[ts(type = "number | null")]
    pub folder_ms: Option<u64>,
    pub features: Option<SftpFeatures>,
    pub issue: Option<SshIssue>,
}

fn ssh(phrase: &str) -> Option<spec::EndpointSpec> {
    let RootSpec::Endpoint(endpoint) = spec::parse(phrase) else {
        return None;
    };
    matches!(endpoint.scheme.as_str(), "ssh" | "sftp").then_some(endpoint)
}

/// Eligibility is derived here so the desktop never tries to parse a root.
pub fn supported_targets(job: &crate::job::Job) -> Vec<bool> {
    let source = ssh(&job.source).is_some();
    job.targets
        .iter()
        .map(|target| !spec::is_peer(target) && (source || ssh(target).is_some()))
        .collect()
}

pub fn supports(job: &SingleTargetJob) -> bool {
    !super::is_peer_target(job)
        && (ssh(&job.configuration().source).is_some() || ssh(job.target()).is_some())
}

pub fn check(job: &SingleTargetJob) -> Result<Vec<ConnectionCheck>, String> {
    if super::is_peer_target(job) {
        return Err("Select a job with an SSH or SFTP folder.".into());
    }
    let checks: Vec<_> = [
        (Side::Source, job.configuration().source.as_str()),
        (Side::Target, job.target()),
    ]
    .into_iter()
    .filter_map(|(side, phrase)| {
        let endpoint = ssh(phrase)?;
        let start = Instant::now();
        let root = vfs::open(phrase).and_then(|v| {
            v.connect()?;
            Ok(v)
        });
        let mut result = ConnectionCheck {
            side,
            host: endpoint.host,
            protocol: endpoint.scheme,
            connect_ms: start.elapsed().as_millis() as u64,
            folder_ms: None,
            features: None,
            issue: None,
        };
        result.issue = match root {
            Err(error) => Some(error.connection_issue()),
            Ok(v) => {
                let caps = v.caps();
                result.features = Some(SftpFeatures {
                    hardlink: caps.exclusive_staged_file_publish.yes(),
                    fsync: caps.fsync.yes(),
                    space_query: caps.free_space.yes(),
                });
                let start = Instant::now();
                let stat = v.stat("");
                result.folder_ms = Some(start.elapsed().as_millis() as u64);
                match stat {
                    Err(error) => Some(error.connection_issue()),
                    Ok(None) => Some(SshIssue::FolderMissing),
                    Ok(Some(meta)) if meta.kind != VfsEntryKind::Directory => {
                        Some(SshIssue::NotDirectory)
                    }
                    Ok(Some(_)) => None,
                }
            }
        };
        Some(result)
    })
    .collect();
    if checks.is_empty() {
        return Err("Select a job with an SSH or SFTP folder.".into());
    }
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::Job;

    #[test]
    fn local_checks_do_not_open_or_create_a_folder() {
        let job = Job {
            source: "/one".into(),
            targets: vec!["/two".into()],
            ..Default::default()
        };
        assert!(check(&job.select_target(0).unwrap()).is_err());
    }
}
