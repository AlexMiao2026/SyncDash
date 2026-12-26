//! A schema-2 archive describes a pair. Its root field identifies the ordered pair of
//! observations, while a snapshot's root remains the path or endpoint actually scanned.

use crate::fs::vfs::spec::{parse, RootSpec};
use crate::job::Job;
use crate::model::table::TableHeader;
use std::io;

const PREFIX: &str = "syncdash-pair:v1:";

fn pair_root(
    source: &TableHeader,
    target: &TableHeader,
    case_sensitive: bool,
    peer: Option<&str>,
) -> io::Result<String> {
    // Relative local names can denote different roots when the same job is run from another
    // working directory. Do not resolve aliases or follow links while identifying a snapshot.
    let root = |header: &TableHeader| -> io::Result<String> {
        let name = &header.root;
        if name.contains("://") || std::path::Path::new(name).is_absolute() {
            Ok(name.clone())
        } else {
            Ok(std::path::absolute(name)?.to_string_lossy().into_owned())
        }
    };
    let observed = (
        &source.host,
        root(source)?,
        &target.host,
        if peer.is_some() {
            target.root.clone()
        } else {
            root(target)?
        },
        case_sensitive,
        peer,
    );
    let bytes = serde_json::to_vec(&observed).map_err(io::Error::other)?;
    Ok(format!("{PREFIX}{}", blake3::hash(&bytes).to_hex()))
}

pub(in crate::run) fn job_binding(
    job: &Job,
    source: &TableHeader,
    target: &TableHeader,
) -> io::Result<String> {
    let peer = if crate::run::is_peer_job(job) {
        let RootSpec::Endpoint(spec) = parse(&job.targets[0]) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid peer endpoint",
            ));
        };
        Some(spec.identity())
    } else {
        None
    };
    pair_root(source, target, job.case_sensitive, peer.as_deref())
}

/// An unbound legacy archive cannot authorize deletion. A different bound pair must not
/// overwrite another job's archive, even if the jobs happen to share one root.
pub(in crate::run) fn check(archive: &TableHeader, expected: &str) -> io::Result<bool> {
    if !archive.root.starts_with("syncdash-pair:") {
        return Ok(false);
    }
    if archive.root != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive belongs to a different root pair or case policy — choose a separate archive for this pair",
        ));
    }
    Ok(true)
}

/// Offline comparisons have only the two snapshots, without a live peer endpoint.
pub fn matches_snapshots(
    archive: &TableHeader,
    source: &TableHeader,
    target: &TableHeader,
    case_sensitive: bool,
) -> io::Result<bool> {
    let expected = pair_root(source, target, case_sensitive, None)?;
    Ok(archive.root == expected
        && source.evidence == target.evidence
        && source.evidence == archive.evidence)
}
