//! Bounded, read-only projection of persisted SSH incidents, including
//! interrupted runs. The UI never supplies a filename or parses server text.

use super::codec::{invalid_data, validate_hex_identity};
use super::migration::with_index_lock;
use super::paths::{artifact_relative_path, run_identifier};
use super::repository::{open_existing_log_root, record_by_id_at};
use super::LogArtifactKind;
use crate::model::{
    event::{ReconnectState, SshDiagnostic},
    plan::Side,
};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read};

const MAX_LINE: u64 = 256 * 1024;
const PAGE: usize = 50;

#[derive(Debug, Serialize, Deserialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct ConnectionEntry {
    #[ts(type = "number")]
    pub ts_ms: u64,
    pub side: Side,
    #[ts(type = "number")]
    pub attempt: u64,
    #[ts(type = "number | null")]
    pub delay_ms: Option<u64>,
    pub diagnostic: Option<SshDiagnostic>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Entry {
    SshReconnect(ConnectionEntry),
    #[serde(other)]
    Other,
}

#[derive(Debug, Default, Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct ConnectionPage {
    #[ts(type = "number")]
    pub total: usize,
    #[ts(type = "number")]
    pub interruptions: usize,
    #[ts(type = "number")]
    pub restored: usize,
    #[ts(type = "number")]
    pub unreadable_lines: usize,
    pub entries: Vec<ConnectionEntry>,
}

pub fn timeline(record_id: &str, offset: usize) -> io::Result<ConnectionPage> {
    validate_hex_identity(record_id, "record_id")?;
    let root = open_existing_log_root()?.ok_or_else(|| invalid_data("Run logs unavailable"))?;
    let file = with_index_lock(&root, |root| {
        let record = record_by_id_at(root, record_id)?;
        let dir = record
            .artifacts
            .run_id()
            .ok_or_else(|| invalid_data("No SSH event stream for this run"))?;
        let id = run_identifier(dir).map_err(invalid_data)?;
        root.open_read(&artifact_relative_path(&id, LogArtifactKind::Run))
    })?;
    // Snapshot the current length before reading an active run. Long-running
    // retries cannot extend this query, and the index lock is already free.
    let length = file.metadata()?.len();
    project(io::BufReader::new(file.take(length)), offset)
}

fn project(mut input: impl BufRead, offset: usize) -> io::Result<ConnectionPage> {
    let mut page = ConnectionPage::default();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if input.by_ref().take(MAX_LINE).read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        if !buf.ends_with(b"\n") {
            page.unreadable_lines += 1;
            input.skip_until(b'\n')?;
            continue;
        }
        let entry = match serde_json::from_slice::<Entry>(&buf) {
            Ok(Entry::Other) => continue,
            Ok(Entry::SshReconnect(row))
                if row.attempt > 0
                    && row.diagnostic.is_none_or(|d| {
                        (d.state == ReconnectState::Retrying) == row.delay_ms.is_some()
                    }) =>
            {
                row
            }
            _ => {
                page.unreadable_lines += 1;
                continue;
            }
        };
        if entry.attempt == 1 && entry.delay_ms.is_some() {
            page.interruptions += 1
        }
        if entry.delay_ms.is_none()
            && entry
                .diagnostic
                .is_none_or(|d| d.state == ReconnectState::Restored)
        {
            page.restored += 1;
        }
        if page.total >= offset && page.entries.len() < PAGE {
            page.entries.push(entry);
        }
        page.total += 1;
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_retries_blocked_attempts_and_incomplete_lines_remain_distinct() {
        let data=concat!(
            "{\"kind\":\"phase_start\"}\n",
            "{\"kind\":\"ssh_reconnect\",\"ts_ms\":1,\"attempt\":1,\"side\":\"source\",\"delay_ms\":250}\n",
            "{\"kind\":\"ssh_reconnect\",\"ts_ms\":2,\"attempt\":1,\"side\":\"source\",\"delay_ms\":null}\n",
            "{\"kind\":\"ssh_reconnect\",\"ts_ms\":3,\"attempt\":1,\"side\":\"target\",\"delay_ms\":250}\n",
            "{\"kind\":\"ssh_reconnect\",\"ts_ms\":4,\"attempt\":1,\"side\":\"target\",\"delay_ms\":null,\"diagnostic\":{\"state\":\"blocked\",\"issue\":\"host_key\",\"elapsed_ms\":520}}\n",
            "{\"kind\":\"ssh_re"
        );
        let page = project(data.as_bytes(), 2).unwrap();
        assert_eq!(
            (
                page.total,
                page.interruptions,
                page.restored,
                page.unreadable_lines
            ),
            (4, 2, 1, 1)
        );
        assert_eq!(page.entries.len(), 2);
        assert_eq!(
            page.entries[1].diagnostic.unwrap().state,
            ReconnectState::Blocked
        );
    }

    #[test]
    fn projection_reads_beyond_raw_log_preview_and_bounds_its_result() {
        let mut input = vec![b'x'; MAX_LINE as usize + 1];
        input.push(10);
        input.extend_from_slice(b"{\"kind\":\"log\"}\n".repeat(6000).as_slice());
        input.extend_from_slice(b"{\"kind\":\"ssh_reconnect\",\"ts_ms\":1,\"side\":\"source\",\"delay_ms\":250,\"attempt\":1}\n".repeat(79).as_slice());
        let page = project(&input[..], 0).unwrap();
        assert_eq!(
            (page.total, page.entries.len(), page.unreadable_lines),
            (79, PAGE, 1)
        );
        assert_eq!(project(&input[..], PAGE).unwrap().entries.len(), 29);
    }
}
