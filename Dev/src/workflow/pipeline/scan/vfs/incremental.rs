//! Refresh the same leaves on both roots. A journal path is a hint only.
//! Re-list its parent for exact spelling and re-read affected bytes even
//! when the cached size and timestamp still match. Any ambiguous shape
//! falls back to the normal walker without saving a partial snapshot.

use super::super::{model::PendingFile, state, vfs_note, ScanMetrics, ScanOptions, ScanStage};
use super::hashing;
use crate::foundation::{
    names,
    path::{split_parent, RootRelativeDir, RootRelativePath},
    time::now_ms,
};
use crate::fs::vfs::{Vfs, VfsEntryKind};
use crate::model::{
    chunk::directory::Listing,
    event::LogLevel,
    table::{FileIdentityObservation, ObservedEntry, TableArtifact},
};
use crate::obs::progress::{PhaseProgress, RunCtx};
use crate::store::{hashcache, localid::LocalScanStateIdentity, mtimefix};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::sync::Arc;

fn lookup<'a>(table: &'a TableArtifact, path: &str) -> Option<&'a ObservedEntry> {
    let index = table
        .entries
        .binary_search_by(|e| e.path().as_str().cmp(path))
        .ok()?;
    table.entries.get(index)
}

pub(crate) fn complete(table: &TableArtifact) -> bool {
    let h = &table.header;
    h.unread_paths.is_empty()
        && h.walk_errors == 0
        && h.icloud_stubs == 0
        && h.dataless_files == 0
        && !table
            .entries
            .iter()
            .filter_map(ObservedEntry::as_file)
            .any(|f| f.identity.is_unreadable())
}

pub(crate) fn refresh(
    root: &Arc<dyn Vfs>,
    opt: &ScanOptions,
    ctx: &RunCtx,
    stage: ScanStage,
    mut table: TableArtifact,
    dirty: &BTreeSet<String>,
    pinned_history: bool,
) -> io::Result<Option<TableArtifact>> {
    let start = std::time::Instant::now();
    let note = vfs_note(root.as_ref());
    let Some(old_note) = table.header.vfs.as_mut() else {
        return Ok(None);
    };
    old_note.degraded.clear();
    if *old_note != note
        || !complete(&table)
        || table.header.evidence != super::super::evidence_tier(opt.hash, opt.sampled)
        || (opt.hash && !opt.use_cache && !pinned_history)
        || (pinned_history
            && (!opt.hash
                || opt.sampled
                || opt.use_cache
                || table
                    .entries
                    .iter()
                    .filter_map(ObservedEntry::as_file)
                    .any(|f| !matches!(f.identity, FileIdentityObservation::FullBlake3 { .. }))))
    {
        return Ok(None);
    }
    let mut groups = BTreeMap::<&str, BTreeSet<&str>>::new();
    for path in dirty {
        if !RootRelativePath::try_from(path.as_str())
            .is_ok_and(|p| !names::is_internal_artifact_path(&p))
            || !opt.filter.pass_file(path)
            || lookup(&table, path).is_some_and(|e| e.as_file().is_none())
        {
            return Ok(None);
        }
        let (parent, name) = split_parent(path);
        let parent = parent.trim_end_matches('/');
        if !parent.is_empty()
            && !matches!(lookup(&table, parent), Some(ObservedEntry::Directory(_)))
        {
            return Ok(None);
        }
        groups.entry(parent).or_default().insert(name);
    }
    // Track the unchanged children of touched parents only. A lost event
    // must never hide a new sibling or a disappearance from shared history.
    let mut siblings = HashSet::new();
    if pinned_history {
        for entry in &table.entries {
            let path = entry.path().as_str();
            let (parent, _) = split_parent(path);
            if !dirty.contains(path) && groups.contains_key(parent.trim_end_matches('/')) {
                siblings.insert(path);
            }
        }
    }
    let local = root
        .local_root()
        .map(|r| LocalScanStateIdentity::for_root(r.display_path()));
    let fixes = local
        .as_ref()
        .map(mtimefix::load_local)
        .unwrap_or_else(|| mtimefix::load_by_key(&root.identity()));
    let mut matched = HashSet::new();
    let mut pending = Vec::new();
    let mut listings = Vec::new();
    let mut parent_times = BTreeMap::new();
    let mut removed = Vec::new();
    let mut identities = HashSet::new();
    let scanned = now_ms();
    for (parent, mut wanted) in groups {
        if ctx.ctl.cancelled() {
            return Ok(None);
        }
        let mut prefix = String::new();
        for segment in parent.split('/').filter(|s| !s.is_empty()) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(segment);
            let Some(meta) = root.stat(&prefix)? else {
                return Ok(None);
            };
            if meta.kind != VfsEntryKind::Directory {
                return Ok(None);
            }
            parent_times.insert(prefix.clone(), meta.mtime_ms);
        }
        let entries = root.read_dir(parent)?;
        let mut names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        names.sort_unstable();
        if names.windows(2).any(|w| w[0] == w[1]) {
            return Ok(None);
        }
        if root.caps().block_proofs {
            listings.push(Listing {
                path: RootRelativeDir::try_from(parent).map_err(io::Error::other)?,
                count: names.len() as u64,
                names: Listing::fingerprint(&names),
                stamps: Vec::new(),
            });
        }
        let path_of = |name: &str| {
            if parent.is_empty() {
                name.to_owned()
            } else {
                format!("{parent}/{name}")
            }
        };
        for e in entries {
            if !wanted.remove(e.name.as_str()) {
                if pinned_history {
                    let path = path_of(e.name.as_str());
                    let relative =
                        RootRelativePath::try_from(path.as_str()).map_err(io::Error::other)?;
                    if names::is_internal_artifact_path(&relative) {
                        continue;
                    }
                    if siblings.remove(path.as_str()) {
                        let consistent = match lookup(&table, &path) {
                            Some(ObservedEntry::File(file)) => {
                                e.meta.kind == VfsEntryKind::File
                                    && e.meta.size == file.size
                                    && e.meta.mtime_ms == file.mtime_ms
                                    && e.meta.mode == file.mode
                                    && file
                                        .file_system_id
                                        .as_ref()
                                        .is_none_or(|id| Some(id) == e.meta.file_id.as_ref())
                            }
                            Some(ObservedEntry::Directory(_)) => {
                                e.meta.kind == VfsEntryKind::Directory
                            }
                            Some(ObservedEntry::Symlink(link)) => {
                                e.meta.kind == VfsEntryKind::Symlink
                                    && e.meta.mtime_ms == link.mtime_ms
                            }
                            None => false,
                        };
                        if !consistent {
                            return Ok(None);
                        }
                    } else if match e.meta.kind {
                        VfsEntryKind::Directory => opt.filter.pass_dir(&path).0,
                        _ => opt.filter.pass_file(&path),
                    } {
                        return Ok(None);
                    }
                }
                continue;
            }
            let path = path_of(e.name.as_str());
            if e.meta.kind != VfsEntryKind::File {
                return Ok(None);
            }
            let observed_file_id = e.meta.file_id;
            if let Some(id) = &observed_file_id {
                identities.insert(id.clone());
            }
            pending.push(PendingFile {
                mtime_ms: state::resolve_mtime(&fixes, &mut matched, &path, e.meta.mtime_ms),
                relative: RootRelativePath::new(path).map_err(io::Error::other)?,
                raw_mtime_ms: e.meta.mtime_ms,
                size: e.meta.size,
                mode: e.meta.mode,
                hash: None,
                hash_failed: false,
                file_id: observed_file_id.clone().filter(|_| {
                    local
                        .as_ref()
                        .is_none_or(LocalScanStateIdentity::file_ids_stable)
                }),
                observed_file_id,
            });
        }
        for name in wanted {
            let path = path_of(name);
            // Case aliases and SFTP omissions cannot authorize a deletion.
            root.validate_absent_path(&path)?;
            if root.stat(&path)?.is_some() {
                return Ok(None);
            }
            removed.push(path);
        }
    }
    if !siblings.is_empty() {
        return Ok(None);
    }
    if !identities.is_empty()
        && table
            .entries
            .iter()
            .filter_map(ObservedEntry::as_file)
            .any(|file| {
                !dirty.contains(file.path.as_str())
                    && file
                        .file_system_id
                        .as_ref()
                        .is_some_and(|id| identities.contains(id))
            })
    {
        return Ok(None);
    }
    let phase = PhaseProgress::begin(ctx, stage.phase(), Some(root.display()), 0, 0);
    let errors = hashing::collect(
        root,
        &mut pending,
        opt,
        opt.sampled,
        hashing::ScanReporting {
            phase: &phase,
            side: stage.side(),
            cache: &Default::default(),
            listings,
        },
        root.caps().max_parallel_streams,
        &mut ScanMetrics::default(),
    )?;
    phase.finish()?;
    if errors != 0 {
        return Ok(None);
    }
    for file in &pending {
        let Some(meta) = root.stat(file.relative.as_str())? else {
            return Ok(None);
        };
        if meta.kind != VfsEntryKind::File
            || meta.size != file.size
            || meta.mtime_ms != file.raw_mtime_ms
            || meta.file_id != file.observed_file_id
            || meta.mode != file.mode
        {
            return Ok(None);
        }
    }
    let changes: Vec<_> = pending
        .into_iter()
        .map(|f| f.into_entry(opt.sampled))
        .collect();
    if opt.hash && opt.use_cache {
        // Only invalidate contradicted cache lines. The next full walk owns
        // reconciliation, including excluded and offline files.
        let stale: Vec<_> = removed
            .iter()
            .map(String::as_str)
            .chain(changes.iter().filter_map(|e| {
                let file = e.as_file()?;
                let old = lookup(&table, file.path.as_str())?.as_file()?;
                (old.identity != file.identity).then_some(file.path.as_str())
            }))
            .filter_map(|path| Some((path, lookup(&table, path)?.as_file()?.identity.plan_hash()?)))
            .collect();
        if !stale.is_empty() {
            hashcache::discard_batch(root.as_ref(), &stale);
        }
    }
    table.entries.retain(|e| !dirty.contains(e.path().as_str()));
    for entry in &mut table.entries {
        if let ObservedEntry::Directory(dir) = entry {
            if let Some(time) = parent_times.get(dir.path.as_str()) {
                dir.mtime_ms = *time;
            }
        }
    }
    table.entries.extend(changes);
    table
        .entries
        .sort_unstable_by(|a, b| a.path().cmp(b.path()));
    table.header.scanned_at_ms = scanned;
    table.header.duration_ms = start.elapsed().as_millis() as u64;
    table.header.entry_count = table.entries.len() as u64;
    table.validate()?;
    ctx.log(
        LogLevel::Info,
        "scan",
        format!(
            "Incremental {} scan refreshed {} path(s) in {} ms",
            stage.side(),
            dirty.len(),
            table.header.duration_ms
        ),
    );
    Ok(Some(table))
}
