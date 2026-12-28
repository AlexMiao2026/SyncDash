//! Shared agreement is opt-in. The two immutable lock anchors name a pair
//! regardless of which client starts the run. Each client also pins its own
//! ordered endpoints and last witnessed generation in its local archive.
//!
//! Compare never creates anchors or metadata. Only the dual-lease Apply
//! transaction may advance the two copies, then the local high-water mark.

mod catalog;
pub mod pairing;
mod publication;
pub(crate) mod retention;
mod segments;
pub(in crate::run) mod store;
#[cfg(test)]
mod tests;
pub(crate) mod timeline;

use super::target::ArchiveTarget;
use crate::fs::vfs::Vfs;
use crate::job::Job;
use crate::model::event::LogLevel;
use crate::model::plan::{HistoryRevision, Plan, Side};
use crate::model::table::{FileIdentityObservation, TableArtifact, TableEvidence};
use crate::obs::progress::RunCtx;
use crate::pipeline::{apply, scan};
use std::io;
use std::sync::Arc;
use store::Directory;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(in crate::run) fn fingerprint(data: &(impl serde::Serialize + ?Sized)) -> io::Result<String> {
    let bytes = serde_json::to_vec(data).map_err(io::Error::other)?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

#[derive(Clone, Copy)]
pub(in crate::run) struct Pair<'a> {
    pub job: &'a Job,
    pub source: &'a Arc<dyn Vfs>,
    pub target: &'a Arc<dyn Vfs>,
}

pub(in crate::run) struct View {
    pub revision: HistoryRevision,
    pub table: Option<TableArtifact>,
    directory: Option<Directory>,
}

impl Pair<'_> {
    fn local_first(&self) -> (&dyn Vfs, &dyn Vfs) {
        if self.target.local_root().is_some() {
            (self.target.as_ref(), self.source.as_ref())
        } else {
            (self.source.as_ref(), self.target.as_ref())
        }
    }

    pub(in crate::run) fn policy(&self) -> io::Result<String> {
        let job = self.job;
        fingerprint(&(
            "agreement-v1",
            job.case_sensitive,
            &job.include,
            &job.exclude,
            &job.deletable,
            &job.symlinks,
            job.sync_mode,
        ))
    }

    fn local_archive(&self) -> io::Result<&std::path::Path> {
        let path = self
            .job
            .archive
            .as_deref()
            .ok_or_else(|| invalid("Shared history needs a local archive"))?;
        let (parent, _) = super::paths::archive_location(path)?;
        let absolute = std::path::absolute(parent)?;
        let mut ancestor = absolute.as_path();
        while !ancestor.try_exists()? {
            // Creating a missing directory can make a following ".." traverse
            // into a sync root that was unreachable during Compare.
            if ancestor.file_name().is_none() {
                return Err(invalid(
                    "Cannot resolve the shared history archive location",
                ));
            }
            ancestor = ancestor
                .parent()
                .ok_or_else(|| invalid("Missing archive parent"))?;
        }
        let existing = ancestor.canonicalize()?;
        if !existing.is_dir() {
            return Err(invalid("Shared history archive parent is not a folder"));
        }
        for root in [self.source, self.target]
            .iter()
            .filter_map(|r| r.local_root())
        {
            if existing.starts_with(root.display_path().canonicalize()?) {
                return Err(invalid(
                    "Keep the local history archive outside both synchronized folders",
                ));
            }
        }
        Ok(path)
    }

    fn capture(&self) -> io::Result<View> {
        let source_ledger = crate::fs::lock::ledger_id(self.source)?;
        let target_ledger = crate::fs::lock::ledger_id(self.target)?;
        let scope = fingerprint(&(
            &self.source.identity(),
            &self.target.identity(),
            self.policy()?,
        ))?;
        let directory = match (&source_ledger, &target_ledger) {
            (Some(a), Some(b)) if a == b => {
                return Err(invalid(
                    "Shared history requires two distinct folder identities",
                ))
            }
            (Some(a), Some(b)) => {
                let id = fingerprint(&(a.min(b), a.max(b)))?;
                Some(Directory::open(self, &id)?)
            }
            _ => {
                if source_ledger.is_none() {
                    store::check_unidentified_root(self.source.as_ref())?;
                }
                if target_ledger.is_none() {
                    store::check_unidentified_root(self.target.as_ref())?;
                }
                None
            }
        };
        let head = directory.as_ref().and_then(|d| d.head()).cloned();
        let revision = HistoryRevision {
            source_ledger,
            target_ledger,
            head,
            scope,
            repair: directory
                .as_ref()
                .and_then(|dir| dir.pending.as_ref())
                .map(|p| p.token.clone()),
            retention: directory
                .as_ref()
                .filter(|dir| dir.compacted > 0)
                .map(|dir| fingerprint(&dir.names[..dir.compacted]))
                .transpose()?,
        };
        let view = View {
            revision,
            directory,
            table: None,
        };
        if let Some(local) = ArchiveTarget::open_for_read(self.local_archive()?)? {
            view.check_pin(&local)?;
        }
        Ok(view)
    }

    pub fn observe(&self) -> io::Result<View> {
        let mut view = self.capture()?;
        if let Some(dir) = &view.directory {
            if let Some(index) = dir.names.len().checked_sub(1) {
                let version = self
                    .read_version(&view, dir, index, u64::MAX)?
                    .ok_or_else(|| invalid("Shared history exceeds the supported size"))?;
                view.table = Some(version.table);
            }
        }
        Ok(view)
    }

    fn read_version(
        &self,
        view: &View,
        dir: &Directory,
        index: usize,
        budget: u64,
    ) -> io::Result<Option<store::Version>> {
        let Some(version) = dir.read(self, index, budget)? else {
            return Ok(None);
        };
        let previous = index.checked_sub(1).and_then(|n| dir.names.get(n));
        let expected = view.binding(self, previous)?;
        let table = &version.table;
        if table.header.root != expected
            || table.header.evidence != TableEvidence::Full
            || table.header.walk_errors != 0
            || !table.header.unread_paths.is_empty()
            || table.entries.iter().any(|e| {
                crate::foundation::names::is_internal_artifact_path(e.path())
                    || e.as_file().is_some_and(|file| {
                        !matches!(file.identity, FileIdentityObservation::FullBlake3 { .. })
                    })
            })
        {
            return Err(invalid("Shared history belongs to another pair, policy or generation, or lacks full evidence"));
        }
        Ok(Some(version))
    }

    pub fn unchanged(&self, expected: &HistoryRevision) -> io::Result<()> {
        if self.capture()?.revision != *expected {
            return Err(invalid(
                "Shared history or a folder changed. Run Compare again",
            ));
        }
        Ok(())
    }
}

impl View {
    fn binding(&self, pair: &Pair<'_>, parent: Option<&String>) -> io::Result<String> {
        let a = &self.revision.source_ledger;
        let b = &self.revision.target_ledger;
        Ok(format!(
            "syncdash-shared:v1:{}",
            fingerprint(&(a.min(b), a.max(b), pair.policy()?, parent))?
        ))
    }

    fn pin_prefix(&self) -> io::Result<String> {
        let r = &self.revision;
        Ok(format!(
            "syncdash-pair:shared-v1:{}:",
            fingerprint(&(&r.scope, &r.source_ledger, &r.target_ledger))?
        ))
    }

    fn check_pin(&self, local: &ArchiveTarget) -> io::Result<()> {
        let Some(table) = local.load_current()? else {
            return Ok(());
        };
        let prefix = self.pin_prefix()?;
        let name = table.header.root.strip_prefix(&prefix)
            .ok_or_else(|| invalid("Archive belongs to another pair or policy. Choose a separate local file for shared history"))?;
        if !self
            .directory
            .as_ref()
            .is_some_and(|dir| dir.names.iter().any(|n| n == name))
        {
            return Err(invalid(
                "Shared history is missing a generation previously verified on this client",
            ));
        }
        Ok(())
    }
}

pub(in crate::run) struct Transaction<'a> {
    pair: Pair<'a>,
    plan: &'a Plan,
    ctx: &'a RunCtx,
    view: Option<View>,
    baseline: Option<String>,
}

impl<'a> Transaction<'a> {
    pub fn new(pair: Pair<'a>, plan: &'a Plan, ctx: &'a RunCtx) -> Self {
        Self {
            pair,
            plan,
            ctx,
            view: None,
            baseline: None,
        }
    }
}

impl apply::LeasedHistory for Transaction<'_> {
    fn before(
        &mut self,
        generations: [u64; 2],
        verify: &dyn Fn() -> io::Result<()>,
    ) -> io::Result<()> {
        let mut expected = self
            .plan
            .header
            .shared_history
            .clone()
            .ok_or_else(|| invalid("Missing shared history evidence. Run Compare again"))?;
        let current = self.pair.observe()?;
        // Only our own first-ever lease may introduce a previously absent ID.
        if generations[0] == 0 && expected.source_ledger.is_none() {
            expected
                .source_ledger
                .clone_from(&current.revision.source_ledger);
        }
        if generations[1] == 0 && expected.target_ledger.is_none() {
            expected
                .target_ledger
                .clone_from(&current.revision.target_ledger);
        }
        if current.revision != expected || current.directory.is_none() {
            return Err(invalid(
                "A folder or shared history changed after Compare. Review a fresh Compare",
            ));
        }
        self.view = Some(if current.revision.repair.is_some() {
            let recovered = self.pair.repair(&current, verify)?;
            self.ctx.log(
                LogLevel::Info,
                "archive",
                "Recovered interrupted shared history under both folder leases",
            );
            recovered
        } else {
            current
        });
        Ok(())
    }

    fn publish(
        &mut self,
        copies: &apply::PublishedCopies,
        verify: &dyn Fn() -> io::Result<()>,
    ) -> io::Result<()> {
        let view = self
            .view
            .as_ref()
            .ok_or_else(|| invalid("Missing shared history preflight"))?;
        let dir = view
            .directory
            .as_ref()
            .ok_or_else(|| invalid("Missing shared history directory"))?;
        let pair = self.pair;
        let opt = crate::run::effective_scan_opts(pair.job, pair.source, pair.target);
        let mut left = scan::scan_root(
            pair.source,
            &opt,
            self.ctx,
            scan::ScanStage::Refresh(Side::Source),
        )?;
        let mut right = scan::scan_root(
            pair.target,
            &opt,
            self.ctx,
            scan::ScanStage::Refresh(Side::Target),
        )?;
        super::refresh::check_observations(self.plan, &left, &right)?;
        if [&left, &right].iter().any(|t| {
            t.header.evidence != TableEvidence::Full
                || t.header.walk_errors != 0
                || !t.header.unread_paths.is_empty()
                || t.entries
                    .iter()
                    .any(|e| e.as_file().is_some_and(|f| f.identity.is_unreadable()))
        }) {
            return Err(invalid("Incomplete scan. Shared history was not advanced"));
        }
        if let Some(expected) = &self.baseline {
            if &pairing::baseline::signature(&left, &right)? != expected {
                return Err(invalid(
                    "Folder contents changed after the baseline preview. Review again",
                ));
            }
        }
        // Keep one spelling and generation order across reversed initiators.
        if view.revision.source_ledger > view.revision.target_ledger {
            std::mem::swap(&mut left, &mut right);
        }
        super::agreement::reconcile(
            pair.job,
            self.plan,
            &mut left,
            &right,
            view.table.as_ref(),
            copies,
        );
        let local = ArchiveTarget::open_for_write(pair.local_archive()?)?;
        let lock = local.acquire_lock()?;
        pair.unchanged(&view.revision)?;
        // A large Apply may have taken hours. Unchanged directory entries
        // alone cannot prove the previous agreement still exists intact.
        dir.recheck_head(&pair)?;
        let header = &mut left.header;
        header.root = view.binding(&pair, dir.head())?;
        header.host = "shared".into();
        header.os = "shared".into();
        header.vfs = None;
        header.walk_err_samples.clear();
        header.icloud_stub_samples.clear();
        for entry in &mut left.entries {
            if let Some(file) = entry.as_file_mut() {
                file.file_system_id = None;
            }
        }
        left.validate()?;
        let name = match (&view.table, dir.head()) {
            (Some(old), Some(head)) if old.entries == left.entries => head.clone(),
            _ => dir.publish(
                &pair,
                &left,
                timeline::Origin::here(self.plan.header.conflict_count),
                verify,
            )?,
        };
        left.header.root = format!("{}{name}", view.pin_prefix()?);
        super::publish::write_archive_to(&local, &lock, |writer| left.write_to(writer), verify)?;
        self.ctx.log(
            LogLevel::Info,
            "archive",
            format!("Shared history verified on both roots: {name}"),
        );
        Ok(())
    }
}
