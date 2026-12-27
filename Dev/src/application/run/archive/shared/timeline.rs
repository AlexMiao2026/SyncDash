//! Explicit, read-only history browsing. Each page checks both copies,
//! including the complete table and its binding to the prior generation.

use super::{invalid, Pair};
use crate::job::SingleTargetJob;
use std::io;

// Bound the work of a single request. One large, otherwise valid version
// must still be navigable even if it alone exceeds the soft page budget.
const MAX_VERSIONS: usize = 5;
const PAGE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, serde::Deserialize, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
#[serde(rename_all = "snake_case")]
pub enum WriterPlatform {
    Macos,
    Windows,
    Linux,
    Other,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Origin {
    pub schema: u8,
    platform: WriterPlatform,
    conflicts: u64,
}

impl Origin {
    pub(super) fn here(conflicts: u64) -> Self {
        let platform = match std::env::consts::OS {
            "macos" => WriterPlatform::Macos,
            "windows" => WriterPlatform::Windows,
            "linux" => WriterPlatform::Linux,
            _ => WriterPlatform::Other,
        };
        Self {
            schema: 1,
            platform,
            conflicts,
        }
    }
}

#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct SharedVersion {
    #[ts(type = "number")]
    pub generation: usize,
    pub platform: WriterPlatform,
    #[ts(type = "number")]
    pub recorded_ms: u64,
    #[ts(type = "number")]
    pub files: u64,
    #[ts(type = "number")]
    pub bytes: u64,
    #[ts(type = "number")]
    pub conflicts: u64,
}

#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct SharedPage {
    #[ts(type = "number")]
    pub total: usize,
    pub head: Option<String>,
    pub versions: Vec<SharedVersion>,
}

pub fn shared_history(
    job: &SingleTargetJob,
    offset: usize,
    head: Option<&str>,
) -> io::Result<SharedPage> {
    if !job.configuration().shared_history || crate::run::is_peer_target(job) {
        return Err(invalid("Select a sync job with shared history enabled"));
    }
    let source = crate::run::resolve_root(&job.configuration().source)?;
    let target = crate::run::resolve_root(job.target())?;
    crate::run::roots::check_resolved_pair(source.as_ref(), target.as_ref())?;
    let pair = Pair {
        job: job.configuration(),
        source: &source,
        target: &target,
    };
    page(pair, offset, head)
}

pub(super) fn page(pair: Pair<'_>, offset: usize, head: Option<&str>) -> io::Result<SharedPage> {
    let view = pair.capture()?;
    if head.is_some() && head != view.revision.head.as_deref() {
        return Err(invalid(
            "History changed during browsing. Refresh to see the latest version",
        ));
    }
    let mut versions = Vec::new();
    let mut total = 0;
    if let Some(dir) = &view.directory {
        total = dir.names.len();
        let mut remaining = PAGE_BYTES;
        for index in (0..total.saturating_sub(offset)).rev().take(MAX_VERSIONS) {
            let budget = if versions.is_empty() {
                u64::MAX
            } else {
                remaining
            };
            let Some(version) = pair.read_version(&view, dir, index, budget)? else {
                break;
            };
            remaining = remaining.saturating_sub(version.encoded_bytes);
            let mut files = 0;
            let mut bytes = 0u64;
            for file in version
                .table
                .entries
                .iter()
                .filter_map(|entry| entry.as_file())
            {
                files += 1;
                bytes = bytes
                    .checked_add(file.size)
                    .ok_or_else(|| invalid("Invalid shared history byte count"))?;
            }
            versions.push(SharedVersion {
                generation: index + 1,
                platform: version.origin.platform,
                recorded_ms: version.table.header.scanned_at_ms,
                files,
                bytes,
                conflicts: version.origin.conflicts,
            });
        }
    }
    pair.unchanged(&view.revision)?;
    Ok(SharedPage {
        total,
        head: view.revision.head,
        versions,
    })
}
