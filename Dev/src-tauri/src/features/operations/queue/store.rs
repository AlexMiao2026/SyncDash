//! This process must own the OS lock for the lifetime of the queue. The lock
//! is released by the OS on exit, even if an entry still says "running".

use super::model;
use crate::contracts::queue::QueueEntry;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::PathBuf,
};
use syncdash::foundation::{path::RootRelativePath, time::now_ms};
use syncdash::fs::local_root::LocalRoot;

const LIMIT: u64 = 4 * 1024 * 1024;

pub(super) struct Store {
    root: LocalRoot,
    path: RootRelativePath,
    _owner: File,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    schema: u8,
    digest: String,
    entries: Vec<QueueEntry>,
}

fn fingerprint(entries: &[QueueEntry]) -> io::Result<String> {
    Ok(
        blake3::hash(&serde_json::to_vec(&("desktop-queue-v1", entries))?)
            .to_hex()
            .to_string(),
    )
}

impl Store {
    pub(super) fn open(dir: PathBuf) -> io::Result<(Self, Vec<QueueEntry>)> {
        let root = LocalRoot::create(dir)?;
        let path = |name: &str| RootRelativePath::try_from(name).map_err(io::Error::other);
        let owner = root.open_lock_file(&path("owner")?)?;
        owner.try_lock().map_err(|e| {
            io::Error::other(format!(
                "Cannot lock the background queue. Close other SyncDash windows. {e}"
            ))
        })?;
        let store = Self {
            root,
            path: path("schedule.json")?,
            _owner: owner,
        };
        let mut entries = match store.root.open_read(&store.path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(LIMIT + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > LIMIT {
                    return Err(io::Error::other("Queue file is too large."));
                }
                let saved: Envelope = serde_json::from_slice(&bytes)?;
                if saved.schema != 1 || fingerprint(&saved.entries)? != saved.digest {
                    return Err(io::Error::other(
                        "Saved schedules changed or are incomplete. No jobs were launched.",
                    ));
                }
                saved.entries
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        if model::recover(&mut entries, now_ms()).map_err(io::Error::other)? {
            store.save(&entries)?;
        }
        Ok((store, entries))
    }

    pub(super) fn save(&self, entries: &[QueueEntry]) -> io::Result<()> {
        model::validate(entries).map_err(io::Error::other)?;
        let bytes = serde_json::to_vec(&Envelope {
            schema: 1,
            digest: fingerprint(entries)?,
            entries: entries.to_vec(),
        })?;
        if bytes.len() as u64 > LIMIT {
            return Err(io::Error::other(
                "The queue is too large. Remove completed schedules.",
            ));
        }
        let mut stage = self.root.create_staged(&self.path)?;
        stage.write_all(&bytes)?;
        stage.seal(true)?;
        stage.commit()?;
        self.root.sync_parent(&self.path)
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Options {
    pub(super) resident: bool,
    pub(super) paused: bool,
}

impl Store {
    pub(super) fn options(&self) -> io::Result<Options> {
        let path = RootRelativePath::try_from("options.json").map_err(io::Error::other)?;
        match self.root.open_read(&path) {
            Ok(file) if file.metadata()?.len() <= 256 => {
                Ok(serde_json::from_reader(file.take(257))?)
            }
            Ok(_) => Err(io::Error::other("Invalid queue options.")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Options::default()),
            Err(e) => Err(e),
        }
    }

    pub(super) fn save_options(&self, options: Options) -> io::Result<()> {
        let path = RootRelativePath::try_from("options.json").map_err(io::Error::other)?;
        let mut stage = self.root.create_staged(&path)?;
        stage.write_all(&serde_json::to_vec(&options)?)?;
        stage.seal(true)?;
        stage.commit()?;
        self.root.sync_parent(&path)
    }
}
