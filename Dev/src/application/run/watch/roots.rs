//! An AutoScan generation subscribes to both roots before the first Compare.
//! Only this layer decides which root phrase may launch an SSH helper.

use super::{ChangeBatch, ChangedPath, Invalidation};
use crate::fs::vfs::spec::{parse, RootSpec};
use crate::fs::watch::{
    journal::Subscription, RootCursor, WatchPosition, SOURCE_STREAM, TARGET_STREAM,
};
use crate::job::SingleTargetJob;
use std::io;
use std::time::Duration;

pub struct Watches {
    feeds: [Subscription; 2],
    position: WatchPosition,
    pub remote: bool,
    pub detail: String,
}

enum Feed<'a> {
    Local(std::path::PathBuf),
    Remote(&'a str),
}

fn feed(phrase: &str) -> io::Result<Feed<'_>> {
    match parse(phrase) {
        RootSpec::Local(path) => Ok(Feed::Local(path)),
        RootSpec::Endpoint(spec) if spec.scheme == "ssh" && spec.has_flag("blocks") => {
            Ok(Feed::Remote(phrase))
        }
        _ => Err(io::Error::other(
            "This root has no change journal. For OpenSSH, enable |blocks with a matching CLI",
        )),
    }
}

impl Feed<'_> {
    fn subscribe(self, cursor: Option<&RootCursor>) -> io::Result<Subscription> {
        match self {
            Self::Local(path) => Subscription::local(path, cursor.cloned()),
            Self::Remote(phrase) => crate::run::resolve_root(phrase)?.change_journal(),
        }
    }
}

impl Watches {
    pub fn uses_remote_journal(job: &SingleTargetJob) -> bool {
        matches!(
            (feed(&job.configuration().source), feed(job.target())),
            (Ok(Feed::Remote(_)), Ok(_)) | (Ok(_), Ok(Feed::Remote(_)))
        )
    }

    pub fn arm(job: &SingleTargetJob, resume: Option<&WatchPosition>) -> io::Result<Self> {
        let cursor = |name: &str| resume.and_then(|p| p.streams.get(name));
        // Check both phrases before allocating any recursive native watches.
        let source = feed(&job.configuration().source)?;
        let target = feed(job.target())?;
        let remote = matches!(&source, Feed::Remote(_)) || matches!(&target, Feed::Remote(_));
        let source = source.subscribe(cursor(SOURCE_STREAM))?;
        let target = target.subscribe(cursor(TARGET_STREAM))?;
        let position = WatchPosition {
            streams: [
                (SOURCE_STREAM.to_owned(), source.initial.clone()),
                (TARGET_STREAM.to_owned(), target.initial.clone()),
            ]
            .into(),
        };
        let mechanisms: std::collections::BTreeSet<_> = position
            .streams
            .values()
            .map(|c| match c.epoch.split(':').next() {
                Some("inotify") => "inotify",
                Some("usn") => "USN + ReadDirectoryChangesW",
                Some("rdcw") => "ReadDirectoryChangesW",
                _ => "FSEvents",
            })
            .collect();
        let detail = format!(
            "Watching both folders with {}{}. Periodic full verification is on.",
            mechanisms.into_iter().collect::<Vec<_>>().join(" and "),
            if remote { " over SSH" } else { "" }
        );
        Ok(Self {
            feeds: [source, target],
            position,
            remote,
            detail,
        })
    }

    pub fn position(&self) -> WatchPosition {
        self.position.clone()
    }

    pub fn wait<T>(&self, commands: &crossbeam_channel::Receiver<T>, timeout: Duration) {
        let mut select = crossbeam_channel::Select::new();
        select.recv(commands);
        for feed in &self.feeds {
            select.recv(&feed.signal);
        }
        let _ = select.ready_timeout(timeout);
    }

    pub fn changes(&mut self) -> io::Result<Option<ChangeBatch>> {
        let mut changed_paths = Vec::new();
        let mut invalidation = None;
        for (feed, stream) in self.feeds.iter().zip([SOURCE_STREAM, TARGET_STREAM]) {
            match feed.signal.try_recv() {
                Ok(()) => {}
                Err(crossbeam_channel::TryRecvError::Empty) => continue,
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    return Err(io::Error::other("Change journal disconnected"))
                }
            }
            let change = feed.take()?;
            self.position
                .streams
                .insert(stream.to_owned(), change.cursor);
            if change.reset {
                invalidation = Some(Invalidation::CursorDiscontinuity);
            }
            changed_paths.extend(change.paths.into_iter().map(|path| ChangedPath {
                stream: stream.to_owned(),
                path,
            }));
        }
        if changed_paths.is_empty() && invalidation.is_none() {
            return Ok(None);
        }
        Ok(Some(ChangeBatch {
            through: self.position(),
            changed_paths,
            invalidation,
        }))
    }
}
