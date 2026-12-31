//! `evidence()` and `identical_page()` only describe plans. Rust reconstructs `reverse_op` from
//! authenticated rows in Run Scope order. TypeScript mirrors reversal for preview, `side_paths`
//! for display and `row_meta` for decoding (see `tests/rule_vectors.rs`). Use the published mtime
//! window or `IdenticalRow::mtime_outside_window` for paged results.

use serde::{Deserialize, Serialize};

use crate::model::plan::{Action, Op, Plan, PriorEntry, Side};
use crate::model::table::{ObservedEntry, ObservedEntryKind, ObservedFile, TableArtifact};

use super::matching::{files_equal, mtime_outside_window, ComparisonIndex, EntryIndex, PathScope};
use super::CompareOptions;
use crate::foundation::text::append_norm_key;

/// One side's measured state at compare time. Display and sorting read it, and so does `reverse_op`:
/// a reversed content Update writes the bytes its new origin side was observed to hold, and this is
/// the only measurement that still exists once the row's own `size` describes the losing side.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct SideMeta {
    #[ts(type = "number")]
    pub size: u64,
    #[ts(type = "number")]
    pub mtime_ms: i64,
}

/// Measured state of both sides, one-to-one with `plan.ops[i]` (the absent side is None)
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq, Eq, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct RowMeta {
    pub src: Option<SideMeta>,
    pub dst: Option<SideMeta>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Evidence {
    /// Length is always exactly plan.ops.len()
    pub metas: Vec<RowMeta>,
    /// Files present on both sides and judged identical by this comparison.
    pub identical_count: u64,
    pub identical_bytes: u64,
}

/// Use the plan's snapshots and effective options. Keep measurements parallel to `Plan.ops` to
/// preserve JSONL and CLI compatibility. Reversal promotes the new origin's size to executable
/// evidence.
pub fn evidence(
    source: &TableArtifact,
    target: &TableArtifact,
    plan: &Plan,
    copts: &CompareOptions,
) -> Evidence {
    evidence_for_operations(source, target, &plan.ops, copts)
}

pub fn evidence_for_operations(
    source: &TableArtifact,
    target: &TableArtifact,
    operations: &[Op],
    copts: &CompareOptions,
) -> Evidence {
    collect_evidence(source, target, operations, copts, |_, _| {})
}

/// A retained result needs its identical rows after both immutable snapshots leave memory.
/// Project them while measuring the operation evidence so neither index has to be rebuilt.
pub fn evidence_with_identical_rows(
    source: &TableArtifact,
    target: &TableArtifact,
    operations: &[Op],
    copts: &CompareOptions,
) -> (Evidence, IdenticalIndex) {
    let mut rows = IdenticalIndex {
        window_ms: copts.mtime_window_ms,
        ..Default::default()
    };
    let facts = collect_evidence(source, target, operations, copts, |left, right| {
        rows.paths.push_str(left.path.as_str());
        rows.entries
            .push((rows.paths.len(), IdenticalMeasurement::of(left, right)));
    });
    (facts, rows)
}

fn collect_evidence(
    source: &TableArtifact,
    target: &TableArtifact,
    operations: &[Op],
    copts: &CompareOptions,
    mut on_identical: impl FnMut(&ObservedFile, &ObservedFile),
) -> Evidence {
    let ci = copts.case_insensitive;
    let index = ComparisonIndex::new(source, target, &PathScope::unread(source, target, ci));
    let s_files = index.source.entries(ObservedEntryKind::File);
    let t_files = index.target.entries(ObservedEntryKind::File);

    let meta = |entry: &ObservedEntry| SideMeta {
        size: entry.size(),
        mtime_ms: entry.mtime_ms(),
    };
    // Conflict rows can show the exact observed spelling, never another member of the group.
    let exact = |entries: &[&ObservedEntry]| {
        entries
            .iter()
            .map(|entry| (entry.path().as_str().to_owned(), meta(entry)))
            .collect::<std::collections::HashMap<_, _>>()
    };
    let source_twins = exact(&index.source.twins);
    let target_twins = exact(&index.target.twins);
    let mut path = String::new();
    let mut from = String::new();
    let metas = operations
        .iter()
        .map(|op| {
            // A move still has its old name on the executing side. All other lookups share one key.
            path.clear();
            append_norm_key(&mut path, &op.path, ci);
            let (s_key, t_key) = if let (Action::Move, Some(old)) = (&op.action, &op.from) {
                from.clear();
                append_norm_key(&mut from, old, ci);
                match op.side {
                    Side::Target => (&path, &from),
                    Side::Source => (&from, &path),
                }
            } else {
                (&path, &path)
            };
            RowMeta {
                src: index
                    .source
                    .get(s_key)
                    .filter(|entry| entry.kind() != ObservedEntryKind::Symlink)
                    .map(meta)
                    .or_else(|| source_twins.get(&op.path).copied()),
                dst: index
                    .target
                    .get(t_key)
                    .filter(|entry| entry.kind() != ObservedEntryKind::Symlink)
                    .map(meta)
                    .or_else(|| target_twins.get(&op.path).copied()),
            }
        })
        .collect();
    let mut identical_count = 0u64;
    let mut identical_bytes = 0u64;
    for (left, right) in identical_files(&s_files, &t_files, copts.mtime_window_ms) {
        identical_count += 1;
        identical_bytes += left.size;
        on_identical(left, right);
    }
    Evidence {
        metas,
        identical_count,
        identical_bytes,
    }
}

fn identical_files<'a>(
    source: &'a EntryIndex<'a>,
    target: &'a EntryIndex<'a>,
    window_ms: i64,
) -> impl Iterator<Item = (&'a ObservedFile, &'a ObservedFile)> {
    source.paired(target).filter_map(move |(left, right)| {
        let right = right?;
        files_equal(left, right, window_ms).then(|| {
            (
                super::entries::observed_file(left),
                super::entries::observed_file(right),
            )
        })
    })
}

/// One "identical on both sides" record. It is not in the plan — it is not an action, it is evidence.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub struct IdenticalRow {
    pub path: String,
    #[ts(type = "number")]
    pub size: u64,
    #[ts(type = "number")]
    pub source_mtime_ms: i64,
    #[ts(type = "number")]
    pub target_mtime_ms: i64,
    /// Whether the two timestamps are further apart than the window *this* comparison used.
    ///
    /// Content evidence can rule a pair identical whatever their timestamps say, so a drift cue is
    /// worth showing — but only against the window the comparison actually applied. That window is
    /// `CompareOptions::mtime_window_ms` after `run` has widened it for coarse backends, and it is
    /// not knowable from the row. Deciding here is what stops a reader from re-deriving the
    /// question against the policy floor and flagging a pair the engine called the same instant.
    pub mtime_outside_window: bool,
}

struct IdenticalMeasurement {
    size: u64,
    source_mtime_ms: i64,
    target_mtime_ms: i64,
}

impl IdenticalMeasurement {
    fn of(source: &ObservedFile, target: &ObservedFile) -> Self {
        Self {
            size: source.size,
            source_mtime_ms: source.mtime_ms,
            target_mtime_ms: target.mtime_ms,
        }
    }

    fn row(&self, path: &str, window_ms: i64) -> IdenticalRow {
        IdenticalRow {
            path: path.to_owned(),
            size: self.size,
            source_mtime_ms: self.source_mtime_ms,
            target_mtime_ms: self.target_mtime_ms,
            mtime_outside_window: mtime_outside_window(
                self.source_mtime_ms,
                self.target_mtime_ms,
                window_ms,
            ),
        }
    }
}

/// End offsets into one UTF-8 buffer keep paths in comparison order without a heap
/// allocation per file. Only the requested page needs owned wire rows.
#[derive(Default)]
pub struct IdenticalIndex {
    paths: String,
    entries: Vec<(usize, IdenticalMeasurement)>,
    window_ms: i64,
}

impl IdenticalIndex {
    fn path(&self, index: usize) -> &str {
        let start = if index == 0 {
            0
        } else {
            self.entries[index - 1].0
        };
        &self.paths[start..self.entries[index].0]
    }

    pub fn page(&self, query: &str, offset: usize, limit: usize) -> (u64, Vec<IdenticalRow>) {
        let total = self.entries.len();
        let row = |i: usize| self.entries[i].1.row(self.path(i), self.window_ms);
        if query.trim().is_empty() {
            let start = offset.min(total);
            let end = start.saturating_add(limit).min(total);
            return (total as u64, (start..end).map(row).collect());
        }
        select_identical_page(
            (0..total).map(|i| (i, self.path(i))),
            query,
            offset,
            limit,
            |(_, path)| path,
            |(i, _)| row(i),
        )
    }
}

/// Files judged identical on both sides, in normalized-key order with source-side spelling.
pub fn identical_page(
    source: &TableArtifact,
    target: &TableArtifact,
    compare_options: &CompareOptions,
    query: &str,
    offset: usize,
    limit: usize,
) -> (u64, Vec<IdenticalRow>) {
    let ci = compare_options.case_insensitive;
    let window_ms = compare_options.mtime_window_ms;
    let index = ComparisonIndex::new(source, target, &PathScope::unread(source, target, ci));
    let source_files = index.source.entries(ObservedEntryKind::File);
    let target_files = index.target.entries(ObservedEntryKind::File);
    select_identical_page(
        identical_files(&source_files, &target_files, window_ms),
        query,
        offset,
        limit,
        |(source, _)| source.path.as_str(),
        |(source, target)| {
            IdenticalMeasurement::of(source, target).row(source.path.as_str(), window_ms)
        },
    )
}

fn select_identical_page<T>(
    matches: impl Iterator<Item = T>,
    query: &str,
    offset: usize,
    limit: usize,
    path: impl Fn(&T) -> &str,
    project: impl Fn(T) -> IdenticalRow,
) -> (u64, Vec<IdenticalRow>) {
    let query = query.trim().to_lowercase();
    let mut total = 0usize;
    let mut rows = Vec::new();
    let mut folded = String::new();
    for item in matches {
        if !query.is_empty() {
            let name = path(&item);
            if name.is_ascii() {
                folded.clear();
                folded.push_str(name);
                folded.make_ascii_lowercase();
            } else {
                folded = name.to_lowercase();
            }
            if !folded.contains(&query) {
                continue;
            }
        }
        if total >= offset && rows.len() < limit {
            rows.push(project(item));
        }
        total += 1;
    }
    (total as u64, rows)
}

/// Reconstruct authenticated Copy, Update or Delete reversals by cloning to preserve unrelated
/// fields. Refuse content Updates without a measured new origin because missing size would bypass
/// the free-space check.
pub fn reverse_op(operation: &Op, metadata: &RowMeta) -> Option<Op> {
    let opposite_side = match operation.side {
        Side::Source => Side::Target,
        Side::Target => Side::Source,
    };
    let reason = format!("reversed({})", operation.reason);
    let swap_paths = || {
        let mut reversed = operation.clone();
        if let Some(other) = &mut reversed.from {
            std::mem::swap(&mut reversed.path, other);
        }
        reversed
    };
    match operation.action {
        // Copy and Delete reverse around the same existing entry. Its digest or link
        // target must still guard the delete or supply the copied content.
        Action::Copy => Some(Op {
            prior: Some(Box::new(PriorEntry::absent_peer(operation.path.clone()))),
            side: opposite_side,
            action: Action::Delete,
            reason,
            ..swap_paths()
        }),
        // The retained origin becomes the entry that must survive until
        // publication. Swap both content proofs, including link targets.
        Action::Update => {
            let mut reversed = Op {
                side: opposite_side,
                mtime_ms: None,
                hash: None,
                reason,
                ..swap_paths()
            };
            if let Some(link) = &operation.link {
                reversed.size = None;
                if let Some(prior) = operation.prior.as_deref() {
                    let PriorEntry::Symlink { link: old } = prior else {
                        return None;
                    };
                    reversed.link = Some(old.clone());
                    reversed.prior = Some(Box::new(PriorEntry::Symlink { link: link.clone() }));
                }
            } else {
                let origin = match operation.side {
                    Side::Source => metadata.src,
                    Side::Target => metadata.dst,
                }?;
                reversed.size = Some(origin.size);
                if let Some(prior) = operation.prior.as_deref() {
                    let PriorEntry::File {
                        size,
                        mtime_ms,
                        hash,
                        mode,
                        ..
                    } = prior
                    else {
                        return None;
                    };
                    if *size != origin.size || *mtime_ms != origin.mtime_ms {
                        return None;
                    }
                    reversed.prior = Some(Box::new(PriorEntry::File {
                        size: operation.size?,
                        mtime_ms: operation.mtime_ms?,
                        hash: operation.hash.clone(),
                        mode: operation.mode,
                        file_id: None,
                    }));
                    reversed.hash = hash.clone();
                    reversed.mtime_ms = Some(*mtime_ms);
                    reversed.mode = operation.mode.and(*mode);
                }
            }
            Some(reversed)
        }
        Action::Delete => Some(Op {
            prior: None,
            side: opposite_side,
            action: Action::Copy,
            mtime_ms: None,
            reason,
            ..swap_paths()
        }),
        _ => None,
    }
}

/// Only `Copy` can reconstruct its sole measured side from `size` and `mtime_ms`. Publication and
/// validation allow elision only for an exact match, saving WebKit memory without losing evidence.
pub fn implied_row_meta(operation: &Op) -> Option<RowMeta> {
    if operation.action != Action::Copy {
        return None;
    }
    let (Some(size), Some(mtime_ms)) = (operation.size, operation.mtime_ms) else {
        return None;
    };
    let existing = Some(SideMeta { size, mtime_ms });
    Some(if operation.side == Side::Target {
        RowMeta {
            src: existing,
            dst: None,
        }
    } else {
        RowMeta {
            src: None,
            dst: existing,
        }
    })
}

/// Prefer retained measurements, then reconstruct elided ones. Leave unknown sides unmeasured.
pub fn row_meta(operation: &Op, retained: Option<&RowMeta>) -> RowMeta {
    retained
        .cloned()
        .or_else(|| implied_row_meta(operation))
        .unwrap_or_default()
}

/// Return Compare-time paths for CSV, reveal and display. Copy and Delete have one present side.
/// Move retains `from` on the executing side. Only the window shortens displayed paths.
pub fn side_paths(operation: &Op) -> (Option<&str>, Option<&str>) {
    let executes_on_target = operation.side == Side::Target;
    match operation.action {
        Action::Copy => {
            if executes_on_target {
                (Some(operation.other_path()), None)
            } else {
                (None, Some(operation.other_path()))
            }
        }
        Action::Update if executes_on_target => {
            (Some(operation.other_path()), Some(&operation.path))
        }
        Action::Update => (Some(&operation.path), Some(operation.other_path())),
        Action::Move => {
            let current = operation.from.as_deref().unwrap_or(&operation.path);
            if executes_on_target {
                (Some(&operation.path), Some(current))
            } else {
                (Some(current), Some(&operation.path))
            }
        }
        Action::Delete | Action::DeleteDir => {
            if executes_on_target {
                (None, Some(&operation.path))
            } else {
                (Some(&operation.path), None)
            }
        }
        _ => (Some(&operation.path), Some(&operation.path)),
    }
}
