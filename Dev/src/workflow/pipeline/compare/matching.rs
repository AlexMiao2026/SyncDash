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

pub(super) fn files_equal(a: &ObservedEntry, b: &ObservedEntry, win_ms: i64) -> bool {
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

/// Which generation of archive entry `r` the content of `e` corresponds to:
/// `Some(0)` = matches what the archive currently records, `Some(n)` = the n-th historic generation, `None` = the archive has never seen it.
/// Lower generation numbers are newer, distinguishing a lagging side from a concurrent edit.
pub(super) fn generation_of(e: &ObservedEntry, r: &ObservedEntry, win_ms: i64) -> Option<usize> {
    if files_equal(e, r, win_ms) {
        return Some(0);
    }
    let identity = &e.as_file()?.identity;
    r.as_file()?
        .previous_identities
        .iter()
        .position(|previous| previous == identity)
        .map(|index| index + 1)
}

/// The subtrees neither side may be judged inside, folded to comparison keys.
///
/// A scan that could not read a directory records it rather than aborting, which leaves that
/// directory in the table with zero children. Zero children is indistinguishable from "children
/// deleted", so every decision site has to be blind to those paths — on *both* sides, not just the
/// side that could not read them, because the whole risk is the other side's copies being planned
/// away against evidence nobody gathered.
///
/// Suppressing at the key layer rather than at each decision site is deliberate: `map_of` is the
/// one door every comparison walks through, so a new decision site cannot forget to ask.
pub(super) struct UnreadScope {
    prefixes: Vec<String>,
    case_insensitive: bool,
}

impl UnreadScope {
    pub(super) fn of(source: &TableArtifact, target: &TableArtifact, ci: bool) -> Self {
        let mut prefixes: Vec<String> = source
            .header
            .unread_paths
            .iter()
            .chain(target.header.unread_paths.iter())
            .map(|path| norm_key(path.as_str(), ci))
            .collect();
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

    /// Deleting an ancestor would delete an unread subtree, even if the subtree itself
    /// never entered the comparison. Include the slash to skip neighbors like "docs-old".
    pub(super) fn encloses_unread(&self, path: &str) -> bool {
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

    pub(super) fn covers(&self, path: &str) -> bool {
        self.covers_key(&norm_key(path, self.case_insensitive))
    }

    fn covers_key(&self, mut key: &str) -> bool {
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
        kind: ObservedEntryKind,
        uppercase: bool,
    },
    Packed {
        keys: String,
        order: Vec<IndexedEntry<'a>>,
    },
}

pub(super) struct EntryIndex<'a>(IndexRows<'a>);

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

impl<'a> EntryIndex<'a> {
    pub(super) fn get(&self, key: &str) -> Option<&'a ObservedEntry> {
        match &self.0 {
            IndexRows::Ordered {
                entries,
                kind,
                uppercase,
            } => {
                let mut scratch = String::new();
                let position = entries
                    .binary_search_by(|entry| {
                        ascii_key(entry.path().as_str(), *uppercase, &mut scratch).cmp(key)
                    })
                    .ok()?;
                let entry = &entries[position];
                (entry.kind() == *kind).then_some(entry)
            }
            IndexRows::Packed { keys, order } => {
                let position = order
                    .binary_search_by(|item| keys[item.key.clone()].cmp(key))
                    .ok()?;
                Some(order[position].entry)
            }
        }
    }

    fn iter(&self) -> impl Iterator<Item = (&str, &'a ObservedEntry)> {
        let len = match &self.0 {
            IndexRows::Ordered { entries, .. } => entries.len(),
            IndexRows::Packed { order, .. } => order.len(),
        };
        (0..len).filter_map(move |i| match &self.0 {
            IndexRows::Ordered { entries, kind, .. } => {
                let entry = &entries[i];
                (entry.kind() == *kind).then(|| (entry.path().as_str(), entry))
            }
            IndexRows::Packed { keys, order } => {
                let item = &order[i];
                Some((&keys[item.key.clone()], item.entry))
            }
        })
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.iter().map(|(_, entry)| entry.path().as_str())
    }

    fn needs_uppercase(&self) -> bool {
        matches!(
            self.0,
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

pub(super) fn map_of<'a>(
    snap: &'a TableArtifact,
    kind: ObservedEntryKind,
    unread: &UnreadScope,
) -> (EntryIndex<'a>, Vec<String>) {
    let entries = snap.entries.iter().filter(|entry| entry.kind() == kind);
    let (count, bytes) = entries.clone().fold((0, 0), |(n, bytes), entry| {
        (n + 1, bytes + entry.path().as_str().len())
    });
    if count != 0 && unread.is_empty() && ordered_ascii(&snap.entries, unread.case_insensitive) {
        return (
            EntryIndex(IndexRows::Ordered {
                entries: &snap.entries,
                kind,
                uppercase: unread.case_insensitive,
            }),
            Vec::new(),
        );
    }
    let mut order = Vec::with_capacity(count);
    let mut keys = String::with_capacity(bytes);
    for entry in entries {
        let start = keys.len();
        append_norm_key(&mut keys, entry.path().as_str(), unread.case_insensitive);
        if unread.covers_key(&keys[start..]) {
            keys.truncate(start);
            continue;
        }
        order.push(IndexedEntry {
            key: start..keys.len(),
            entry,
        });
    }

    // Equal keys must retain the first observation, including for unsorted input. The
    // offset is also its original position, which keeps duplicate diagnostics in scan order.
    order.sort_unstable_by(|a, b| {
        keys[a.key.clone()]
            .cmp(&keys[b.key.clone()])
            .then(a.key.start.cmp(&b.key.start))
    });
    let mut duplicates = Vec::new();
    order.dedup_by(|later, earlier| {
        if keys[later.key.clone()] != keys[earlier.key.clone()] {
            return false;
        }
        duplicates.push((later.key.start, later.entry.path().as_str()));
        true
    });
    duplicates.sort_unstable_by_key(|&(position, _)| position);
    let paths = duplicates
        .into_iter()
        .map(|(_, path)| path.to_owned())
        .collect();
    (EntryIndex(IndexRows::Packed { keys, order }), paths)
}
