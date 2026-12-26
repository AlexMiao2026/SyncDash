//! How two entries are judged the same file, and how a path becomes a comparison key.
//!
//! The key folding is the cross-platform part: macOS writes NFD, Windows NFC, and the same file
//! typed on either machine has to land in the same bucket or every path looks like a rename.

pub(super) mod moves;
pub(super) mod name_rules;

use std::cmp::Ordering;
use std::ops::Range;

use crate::foundation::text::{append_norm_key, norm_key};
use crate::model::table::{
    FileIdentityObservation, ObservedEntry, ObservedEntryKind, TableArtifact,
};

// A snapshot stores signed timestamps whose difference can exceed i64::MAX.
pub(crate) fn mtime_outside_window(left: i64, right: i64, window_ms: i64) -> bool {
    window_ms < 0 || left.abs_diff(right) > window_ms as u64
}

pub(crate) fn files_equal(a: &ObservedEntry, b: &ObservedEntry, win_ms: i64) -> bool {
    let (Some(a), Some(b)) = (a.as_file(), b.as_file()) else {
        return false;
    };
    // Evidence that was asked for and not obtained must never resolve to "equal". The size+mtime
    // line below is the *intended* judgment when hashing was not requested; reaching it because a
    // read failed is a silent downgrade, and it is the one direction that loses data — a file whose
    // content changed under a preserved size and mtime would be declared identical forever.
    // Answering "not equal" here is the safe half; the decision sites turn it into a Conflict so it
    // is not merely re-copied every run.
    if a.identity.is_unreadable() || b.identity.is_unreadable() {
        return false;
    }
    match (&a.identity, &b.identity) {
        (FileIdentityObservation::SizeAndMtime, FileIdentityObservation::SizeAndMtime) => {
            a.size == b.size && !mtime_outside_window(a.mtime_ms, b.mtime_ms, win_ms)
        }
        (left, right) if left.digest().is_some() && right.digest().is_some() => left == right,
        _ => false,
    }
}

/// Whether this pair cannot be judged on content because one side's content could not be read.
pub(super) fn evidence_missing(a: &ObservedEntry, b: &ObservedEntry) -> bool {
    a.as_file()
        .is_some_and(|file| file.identity.is_unreadable())
        || b.as_file()
            .is_some_and(|file| file.identity.is_unreadable())
}

/// A disputed sample can be re-read for two live files, but an archive has no bytes to
/// re-read. It cannot authorize deleting or replacing a survivor whose timestamp changed.
pub(crate) fn matches_archive(live: &ObservedEntry, archived: &ObservedEntry, win_ms: i64) -> bool {
    let (Some(current), Some(old)) = (live.as_file(), archived.as_file()) else {
        return false;
    };
    files_equal(live, archived, win_ms)
        && !(matches!(
            current.identity,
            FileIdentityObservation::SampledBlake3 { .. }
        ) && mtime_outside_window(current.mtime_ms, old.mtime_ms, win_ms))
}

/// Generation zero is current. A sample without a corroborating timestamp cannot safely
/// identify either a lagging side or a new edit to replay over the current generation.
pub(super) enum Generation {
    Known(usize),
    New,
    Disputed,
}

pub(super) fn generation_of(
    e: &ObservedEntry,
    r: Option<&ObservedEntry>,
    win_ms: i64,
) -> Generation {
    let Some(r) = r else {
        return Generation::New;
    };
    if matches_archive(e, r, win_ms) {
        return Generation::Known(0);
    }
    let (Some(live), Some(old)) = (e.as_file(), r.as_file()) else {
        return Generation::Disputed;
    };
    let previous = old
        .previous_identities
        .iter()
        .position(|previous| previous == &live.identity);
    if matches!(live.identity, FileIdentityObservation::SampledBlake3 { .. })
        && (old.identity == live.identity || previous.is_some())
    {
        return Generation::Disputed;
    }
    previous.map_or(Generation::New, |index| Generation::Known(index + 1))
}

/// The subtrees excluded on both sides, folded to comparison keys.
///
/// A scan that could not read a directory records it rather than aborting, which leaves that
/// directory in the table with zero children. Zero children is indistinguishable from "children
/// deleted", so every decision site has to be blind to those paths — on *both* sides, not just the
/// side that could not read them, because the whole risk is the other side's copies being planned
/// away against evidence nobody gathered.
///
/// A separate scope for colliding spellings keeps those subtrees out of planning and identical
/// pages without counting them as scan errors.
pub(crate) struct PathScope {
    prefixes: Vec<String>,
    case_insensitive: bool,
}

impl PathScope {
    pub(super) fn unread(source: &TableArtifact, target: &TableArtifact, ci: bool) -> Self {
        let paths = source
            .header
            .unread_paths
            .iter()
            .chain(target.header.unread_paths.iter())
            .map(|path| path.as_str());
        Self::from_paths(paths, ci)
    }

    pub(crate) fn from_paths<'a>(paths: impl Iterator<Item = &'a str>, ci: bool) -> Self {
        let mut prefixes: Vec<String> = paths.map(|path| norm_key(path, ci)).collect();
        prefixes.sort();
        prefixes.dedup();
        Self {
            prefixes,
            case_insensitive: ci,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.prefixes.is_empty()
    }

    /// Deleting an ancestor would delete an excluded subtree, even if the subtree itself
    /// never entered the comparison. Include the slash to skip neighbors like "docs-old".
    pub(super) fn encloses(&self, path: &str) -> bool {
        if self.is_empty() {
            return false;
        }
        let mut start = norm_key(path, self.case_insensitive);
        start.push('/');
        let first = self.prefixes.partition_point(|prefix| prefix < &start);
        self.prefixes
            .get(first)
            .is_some_and(|path| path.starts_with(&start))
    }

    pub(crate) fn covers(&self, path: &str) -> bool {
        !self.is_empty() && self.covers_key(&norm_key(path, self.case_insensitive))
    }

    pub(crate) fn covers_key(&self, mut key: &str) -> bool {
        if self.is_empty() {
            return false;
        }
        loop {
            if self
                .prefixes
                .binary_search_by(|p| p.as_str().cmp(key))
                .is_ok()
            {
                return true;
            }
            let Some((parent, _)) = key.rsplit_once('/') else {
                return false;
            };
            key = parent;
        }
    }
}

struct IndexedEntry<'a> {
    key: Range<usize>,
    entry: &'a ObservedEntry,
}

/// ASCII paths can stay in the snapshot when they are already strictly ordered under
/// the current policy. Any duplicate, out-of-order key or unread scope uses the packed
/// index so neither collision reporting nor suppression depends on the fast path.
enum IndexRows<'a> {
    Ordered {
        entries: &'a [ObservedEntry],
        uppercase: bool,
    },
    Packed {
        keys: String,
        order: Vec<IndexedEntry<'a>>,
    },
}

/// Files, directories and symlinks share a namespace. Discover ambiguous keys
/// before splitting by kind so neither a sibling nor a descendant can win by scan order.
pub(super) struct SnapshotIndex<'a> {
    rows: IndexRows<'a>,
    pub twins: Vec<&'a ObservedEntry>,
}

pub(super) struct EntryIndex<'a> {
    snapshot: &'a SnapshotIndex<'a>,
    kind: ObservedEntryKind,
}

pub(super) struct ComparisonIndex<'a> {
    pub source: SnapshotIndex<'a>,
    pub target: SnapshotIndex<'a>,
    pub ambiguous: PathScope,
}

fn ascii_key<'a>(path: &'a str, uppercase: bool, scratch: &'a mut String) -> &'a str {
    if !uppercase {
        return path;
    }
    scratch.clear();
    scratch.push_str(path);
    scratch.make_ascii_uppercase();
    scratch
}

fn ordered_ascii(entries: &[ObservedEntry], uppercase: bool) -> bool {
    let mut previous = String::new();
    let mut current = String::new();
    for entry in entries {
        let path = entry.path().as_str();
        if !path.is_ascii() {
            return false;
        }
        current.clear();
        append_norm_key(&mut current, path, uppercase);
        if current <= previous {
            return false;
        }
        std::mem::swap(&mut previous, &mut current);
    }
    true
}

impl<'a> SnapshotIndex<'a> {
    pub(super) fn get(&self, key: &str) -> Option<&'a ObservedEntry> {
        match &self.rows {
            IndexRows::Ordered { entries, uppercase } => {
                let mut scratch = String::new();
                let position = entries
                    .binary_search_by(|entry| {
                        ascii_key(entry.path().as_str(), *uppercase, &mut scratch).cmp(key)
                    })
                    .ok()?;
                Some(&entries[position])
            }
            IndexRows::Packed { keys, order } => {
                let position = order
                    .binary_search_by(|item| keys[item.key.clone()].cmp(key))
                    .ok()?;
                Some(order[position].entry)
            }
        }
    }
}

impl<'a> EntryIndex<'a> {
    pub(super) fn get(&self, key: &str) -> Option<&'a ObservedEntry> {
        self.snapshot
            .get(key)
            .filter(|entry| entry.kind() == self.kind)
    }

    fn iter(&self) -> impl Iterator<Item = (&str, &'a ObservedEntry)> {
        let rows = &self.snapshot.rows;
        let len = match rows {
            IndexRows::Ordered { entries, .. } => entries.len(),
            IndexRows::Packed { order, .. } => order.len(),
        };
        (0..len).filter_map(move |i| match rows {
            IndexRows::Ordered { entries, .. } => {
                let entry = &entries[i];
                (entry.kind() == self.kind).then(|| (entry.path().as_str(), entry))
            }
            IndexRows::Packed { keys, order } => {
                let item = &order[i];
                (item.entry.kind() == self.kind).then(|| (&keys[item.key.clone()], item.entry))
            }
        })
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.iter().map(|(_, entry)| entry.path().as_str())
    }

    fn needs_uppercase(&self) -> bool {
        matches!(
            &self.snapshot.rows,
            IndexRows::Ordered {
                uppercase: true,
                ..
            }
        )
    }

    /// A left join in one ordered walk. Each side advances at most once per entry.
    pub(super) fn paired<'i>(
        &'i self,
        other: &'i Self,
    ) -> impl Iterator<Item = (&'a ObservedEntry, Option<&'a ObservedEntry>)> + 'i {
        let mut right = other.iter().peekable();
        let (mut lhs, mut rhs) = (String::new(), String::new());
        let (fold_left, fold_right) = (self.needs_uppercase(), other.needs_uppercase());
        self.iter().map(move |(key, left)| {
            while let Some(&(candidate, _)) = right.peek() {
                // Exact byte equality implies equality only when both keys have had
                // the same transformation. A Unicode peer may use the packed index.
                let ordering = if fold_left == fold_right && key == candidate {
                    Ordering::Equal
                } else {
                    ascii_key(key, fold_left, &mut lhs)
                        .cmp(ascii_key(candidate, fold_right, &mut rhs))
                };
                match ordering {
                    Ordering::Less => break,
                    Ordering::Equal => return (left, right.next().map(|(_, entry)| entry)),
                    Ordering::Greater => {
                        right.next();
                    }
                }
            }
            (left, None)
        })
    }
}

impl<'a> SnapshotIndex<'a> {
    fn new(entries: &'a [ObservedEntry], excluded: &PathScope) -> Self {
        if excluded.is_empty() && ordered_ascii(entries, excluded.case_insensitive) {
            return Self {
                rows: IndexRows::Ordered {
                    entries,
                    uppercase: excluded.case_insensitive,
                },
                twins: Vec::new(),
            };
        }
        let mut order = Vec::with_capacity(entries.len());
        let mut keys = String::with_capacity(
            entries
                .iter()
                .map(|entry| entry.path().as_str().len())
                .sum(),
        );
        for entry in entries {
            let start = keys.len();
            append_norm_key(&mut keys, entry.path().as_str(), excluded.case_insensitive);
            if excluded.covers_key(&keys[start..]) {
                keys.truncate(start);
                continue;
            }
            order.push(IndexedEntry {
                key: start..keys.len(),
                entry,
            });
        }
        order.sort_unstable_by(|a, b| keys[a.key.clone()].cmp(&keys[b.key.clone()]));
        let mut twins = Vec::new();
        for group in order.chunk_by(|a, b| keys[a.key.clone()] == keys[b.key.clone()]) {
            if group.len() > 1 {
                twins.extend(group.iter().map(|row| row.entry));
            }
        }
        Self {
            rows: IndexRows::Packed { keys, order },
            twins,
        }
    }

    fn exclude(&mut self, scope: &PathScope) {
        if scope.is_empty() {
            return;
        }
        match &mut self.rows {
            IndexRows::Packed { keys, order } => {
                order.retain(|row| !scope.covers_key(&keys[row.key.clone()]))
            }
            // Only an ordered snapshot without any unread paths uses this representation.
            IndexRows::Ordered { entries, .. } => *self = Self::new(entries, scope),
        }
    }

    pub(super) fn entries(&self, kind: ObservedEntryKind) -> EntryIndex<'_> {
        EntryIndex {
            snapshot: self,
            kind,
        }
    }

    pub(super) fn archive(table: &'a TableArtifact, unread: &PathScope) -> Self {
        let mut index = Self::new(&table.entries, unread);
        let ambiguous = PathScope::from_paths(
            index.twins.iter().map(|e| e.path().as_str()),
            unread.case_insensitive,
        );
        index.exclude(&ambiguous);
        index
    }
}

impl<'a> ComparisonIndex<'a> {
    pub(super) fn new(
        source: &'a TableArtifact,
        target: &'a TableArtifact,
        unread: &PathScope,
    ) -> Self {
        let mut source = SnapshotIndex::new(&source.entries, unread);
        let mut target = SnapshotIndex::new(&target.entries, unread);
        let ambiguous = PathScope::from_paths(
            source
                .twins
                .iter()
                .chain(&target.twins)
                .map(|e| e.path().as_str()),
            unread.case_insensitive,
        );
        source.exclude(&ambiguous);
        target.exclude(&ambiguous);
        Self {
            source,
            target,
            ambiguous,
        }
    }
}
