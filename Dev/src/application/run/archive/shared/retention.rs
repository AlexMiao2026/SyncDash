//! Storage maintenance targets only obsolete shared metadata. Each root keeps
//! a compact content-ID index so an offline client's exact pin still works.
//! Interrupted compaction can leave an extra full copy, never a hole.
use super::{fingerprint, invalid, segments, Pair, View};
use crate::model::plan::Side;
use std::io;

#[derive(Debug, Default, serde::Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct HistoryStorage {
    #[ts(type = "number")]
    pub versions: usize,
    #[ts(type = "number")]
    pub compacted: usize,
    #[ts(type = "number")]
    pub eligible: usize,
    #[ts(type = "number")]
    pub reclaimable_bytes: u64,
    pub repair_side: Option<Side>,
    pub approval: Option<String>,
}

impl Pair<'_> {
    pub(in crate::run) fn storage(&self, keep: usize) -> io::Result<HistoryStorage> {
        if !self.job.shared_history {
            return Ok(HistoryStorage::default());
        }
        let view = self.observe()?;
        self.summary(&view, keep)
    }

    fn summary(&self, view: &View, keep: usize) -> io::Result<HistoryStorage> {
        if keep < 2 {
            return Err(invalid("Keep at least two full history snapshots"));
        }
        let Some(dir) = &view.directory else {
            return Ok(HistoryStorage::default());
        };
        let mut report = HistoryStorage {
            versions: dir.names.len(),
            compacted: dir.compacted,
            repair_side: dir.pending.as_ref().map(|p| p.missing.clone()),
            ..Default::default()
        };
        if dir.pending.is_none() {
            let end = dir.names.len().saturating_sub(keep);
            if end > dir.compacted && dir.segment(dir.compacted, end).end > end {
                return Err(invalid("This selection would split a pending history index. Choose a smaller number of versions to keep"));
            }
            for pair in dir.slots.iter().take(end) {
                let bytes: u64 = pair.iter().filter_map(|slot| slot.size).sum();
                if bytes > 0 {
                    report.eligible += 1;
                    let cost = pair.iter().filter(|slot| slot.index.is_none()).count() as u64
                        * segments::ENTRY_BYTES;
                    report.reclaimable_bytes += bytes
                        .checked_sub(cost)
                        .ok_or_else(|| invalid("History snapshot is too small"))?;
                }
            }
        }
        if report.eligible > 0 || report.repair_side.is_some() {
            report.approval = Some(fingerprint(&(
                "storage-v1",
                self.job,
                &view.revision,
                &dir.names,
                &dir.slots,
                keep,
            ))?);
        }
        Ok(report)
    }

    pub(in crate::run) fn maintain(&self, keep: usize, approved: &str) -> io::Result<()> {
        let authorized = |view: &View| {
            if self.summary(view, keep)?.approval.as_deref() != Some(approved) {
                return Err(invalid(
                    "The storage preview changed or expired. Inspect both folders again",
                ));
            }
            Ok(())
        };
        if !self.job.shared_history {
            return Err(invalid("Shared history is disabled"));
        }
        authorized(&self.observe()?)?;
        crate::pipeline::apply::with_history_leases(self.source, self.target, |_, verify| {
            let view = self.observe()?;
            authorized(&view)?;
            if view.revision.repair.is_some() {
                self.repair(&view, verify)?;
            } else {
                self.compact(&view, keep, verify)?;
            }
            Ok(())
        })
    }

    fn compact(
        &self,
        view: &View,
        keep: usize,
        verify: &dyn Fn() -> io::Result<()>,
    ) -> io::Result<()> {
        let dir = view
            .directory
            .as_ref()
            .ok_or_else(|| invalid("Missing shared history"))?;
        let end = dir.names.len().saturating_sub(keep);
        let roots = [self.source.as_ref(), self.target.as_ref()];
        // Verify every selected version and the first retained version before
        // creating the first index. Never conceal corruption by compacting it.
        for i in 0..=end {
            if i < dir.compacted {
                for (side, slot) in dir.slots[i].iter().enumerate() {
                    if let Some(size) = slot.size {
                        dir.verify_file(roots[side], i, size)?;
                    }
                }
            } else {
                self.read_version(view, dir, i, u64::MAX)?
                    .ok_or_else(|| invalid("History snapshot is too large"))?;
            }
        }
        self.unchanged(&view.revision)?;
        dir.publish_indexes(self, end, verify)?;
        // Read both indexes back through the normal listings. In particular a
        // server may accept a long path yet omit it from subsequent listings.
        let indexed = self
            .observe()?
            .directory
            .ok_or_else(|| invalid("Missing history after indexing"))?;
        if indexed.names != dir.names
            || indexed.compacted != end.max(dir.compacted)
            || indexed.pending.is_some()
        {
            return Err(invalid(
                "Could not verify both history indexes before cleanup",
            ));
        }
        let mut i = 0;
        while i < end {
            let segment = indexed.segment(i, end);
            let record = indexed.index_record(segment)?;
            while i < end.min(segment.end) {
                for (slot, root) in dir.slots[i].iter().zip(roots) {
                    let Some(size) = slot.size else {
                        continue;
                    };
                    dir.verify_file(root, i, size)?;
                    // A same-length change after the preview must not authorize
                    // losing the last full snapshot on either device.
                    for witness in roots {
                        record.check(witness)?;
                    }
                    verify()?;
                    root.remove_file(&format!("{}/{}", dir.path, dir.names[i]))?;
                }
                i += 1;
            }
        }
        let current = self.observe()?;
        let after = current
            .directory
            .ok_or_else(|| invalid("Missing shared history after cleanup"))?;
        if after.names != dir.names
            || after.pending.is_some()
            || after.compacted != dir.compacted.max(end)
            || after
                .slots
                .iter()
                .take(end)
                .flatten()
                .any(|s| s.size.is_some())
        {
            return Err(invalid(
                "History cleanup was incomplete. Refresh the storage preview",
            ));
        }
        Ok(())
    }
}
