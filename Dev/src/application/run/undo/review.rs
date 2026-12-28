//! A single protected row blocks the selected scope. A smaller scope needs
//! a new approval. Include a recreated move source with its inverse rename.

use super::{catalog, content, fingerprint, invalid, Pair, Side, UndoPreview, UndoRow, PAGE};
use crate::foundation::{path::RootRelativePath, text::norm_key};
use crate::fs::vfs::{Vfs, VfsEntryKind};
use crate::model::undo::{Change, Image, Inverse};
use crate::pipeline::guard;
use std::{collections::HashSet, io};

pub(super) struct Plan {
    pub preview: UndoPreview,
    pub changes: Vec<Change>,
}

fn includes(path: &str, scope: &str) -> bool {
    path == scope || path.strip_prefix(scope).is_some_and(|s| s.starts_with('/'))
}

fn select(changes: Vec<Change>, scope: Option<&str>) -> io::Result<Vec<Change>> {
    let Some(scope) = scope else {
        return Ok(changes);
    };
    let scope = RootRelativePath::try_from(scope).map_err(io::Error::other)?;
    let matches = |path: &RootRelativePath| includes(path.as_str(), scope.as_str());
    let mut linked = HashSet::new();
    for c in &changes {
        if let Inverse::Rename {
            from, peer_copy, ..
        } = &c.inverse
        {
            if matches(&c.path) || matches(from) || peer_copy.as_ref().is_some_and(matches) {
                let side = c.side == Side::Source;
                linked.insert((side, c.path.clone()));
                linked.insert((side, from.clone()));
                if let Some(peer) = peer_copy {
                    linked.insert((!side, peer.clone()));
                }
            }
        }
    }
    let selected: Vec<_> = changes
        .into_iter()
        .filter(|c| matches(&c.path) || linked.contains(&(c.side == Side::Source, c.path.clone())))
        .collect();
    if selected.is_empty() {
        return Err(invalid("This run did not change that file or folder"));
    }
    Ok(selected)
}

fn label(change: &Change) -> String {
    match &change.inverse {
        Inverse::Retire { .. } => "Move new file to recovery".into(),
        Inverse::Replace { .. } => "Restore previous version".into(),
        Inverse::Recover { .. } => "Restore deleted file".into(),
        Inverse::Rename { from, .. } => format!("Move back to {}", from.as_str()),
        Inverse::Mode { .. } => "Restore permissions".into(),
        Inverse::Directory => "Recreate directory".into(),
    }
}

fn check_image(vfs: &dyn Vfs, path: &str, expected: &Image) -> io::Result<()> {
    if !content::matches(vfs, path, expected)? {
        return Err(invalid(
            "The current file differs from the one this run published",
        ));
    }
    Ok(())
}

fn validate_images(pair: Pair<'_>, change: &Change) -> io::Result<()> {
    let vfs = content::root(pair, &change.side);
    let caps = vfs.caps();
    let validate = |image: &Image, restore: bool| -> io::Result<()> {
        match image {
            Image::Link { target } => {
                if target.is_empty()
                    || target.contains('\0')
                    || pair.job.symlinks != "direct"
                    || !caps.symlink.yes()
                    || (restore && !caps.exclusive_symlink_publish.yes())
                {
                    return Err(invalid(
                        "Cannot safely restore this link with the current job or server",
                    ));
                }
            }
            Image::File { mode, .. } => {
                if mode.is_some_and(|value| value > 0o7777) {
                    return Err(invalid("Invalid permission bits in undo record"));
                }
                if restore && pair.job.fsync && caps.protocol == "sftp" && !caps.fsync.yes() {
                    return Err(invalid("Restoring this file requires fsync@openssh.com"));
                }
            }
        }
        Ok(())
    };
    match &change.inverse {
        Inverse::Replace {
            published,
            original,
            ..
        } => {
            validate(published, false)?;
            validate(original, true)?;
        }
        Inverse::Recover { original, .. } => validate(original, true)?,
        Inverse::Retire { published }
        | Inverse::Rename { published, .. }
        | Inverse::Mode { published, .. } => validate(published, false)?,
        Inverse::Directory => {}
    }
    if matches!(
        &change.inverse,
        Inverse::Retire { .. } | Inverse::Replace { .. } | Inverse::Mode { .. }
    ) {
        let held = content::recovery_path(&"0".repeat(32), change.path.as_str());
        vfs.validate_absent_path(&held)?;
    }
    Ok(())
}

/// True means the inverse already holds. A completed prefix from an
/// interrupted undo can therefore be reviewed again without replay.
pub(super) fn inspect(pair: Pair<'_>, change: &Change, freeing: bool) -> io::Result<bool> {
    let vfs = content::root(pair, &change.side);
    let path = change.path.as_str();
    content::validate_path(vfs, &change.path)?;
    validate_images(pair, change)?;
    let present = content::inspect(vfs, path)?;
    match &change.inverse {
        Inverse::Retire { published } => {
            if present.is_none() {
                return Ok(true);
            }
            check_image(vfs, path, published)?;
        }
        Inverse::Replace {
            published,
            original,
            store,
        } => {
            if content::matches(vfs, path, original)? {
                return Ok(true);
            }
            check_image(vfs, path, published)?;
            content::original(pair, change, original, store, |_| Ok(()))?;
        }
        Inverse::Recover { original, store } => {
            if present.is_some() {
                if content::matches(vfs, path, original)? {
                    return Ok(true);
                }
                return Err(invalid("A new item now occupies the deleted name"));
            }
            content::original(pair, change, original, store, |_| Ok(()))?;
        }
        Inverse::Rename {
            published, from, ..
        } => {
            content::validate_path(vfs, from)?;
            if present.is_none() && content::matches(vfs, from.as_str(), published)? {
                return Ok(true);
            }
            check_image(vfs, path, published)?;
            if !freeing && content::inspect(vfs, from.as_str())?.is_some() {
                return Err(invalid("The previous name is occupied"));
            }
        }
        Inverse::Mode {
            published,
            previous,
        } => {
            if *previous > 0o7777 || !vfs.caps().unix_mode.yes() {
                return Err(invalid("Cannot restore these permissions"));
            }
            let mut original = published.clone();
            let Image::File { mode, .. } = &mut original else {
                return Err(invalid("Invalid mode record"));
            };
            *mode = Some(*previous);
            if content::matches(vfs, path, &original)? {
                return Ok(true);
            }
            check_image(vfs, path, published)?;
        }
        Inverse::Directory => {
            if let Some(meta) = present {
                if meta.kind == VfsEntryKind::Directory {
                    return Ok(true);
                }
                return Err(invalid("The directory name is occupied"));
            }
        }
    }
    Ok(false)
}

fn binding(pair: Pair<'_>, run: &str, path: Option<&str>) -> io::Result<String> {
    let revision = pair
        .job
        .shared_history
        .then(|| pair.observe().map(|view| view.revision))
        .transpose()?;
    if revision.as_ref().is_some_and(|r| r.repair.is_some()) {
        return Err(invalid(
            "Repair shared history in Storage before undoing a run",
        ));
    }
    fingerprint(&(
        "undo-v1",
        pair.job,
        pair.source.identity(),
        pair.target.identity(),
        revision,
        run,
        path,
    ))
}

fn token(binding: &str, decision: &str) -> io::Result<String> {
    Ok(format!(
        "{}.{}",
        fingerprint(&(binding, decision))?,
        decision
    ))
}

/// Confirm the exact selection and receipt before creating lease records.
/// Read file contents once under the leases for the authoritative decision.
pub(super) fn authenticate(
    pair: Pair<'_>,
    run: &str,
    path: Option<&str>,
    approval: &str,
) -> io::Result<()> {
    let decision = approval
        .split_once('.')
        .map(|(_, id)| id)
        .filter(|id| crate::foundation::token::is_lower_hex(id, 64))
        .ok_or_else(|| invalid("Missing or invalid undo approval"))?;
    if token(&binding(pair, run, path)?, decision)? != approval {
        return Err(invalid("Undo job, run or path changed. Review again"));
    }
    select(catalog::load(pair, run)?, path)?;
    Ok(())
}

pub(super) fn prepare(
    pair: Pair<'_>,
    run: &str,
    path: Option<&str>,
    offset: usize,
) -> io::Result<Plan> {
    let binding = binding(pair, run, path)?;
    let selected = select(catalog::load(pair, run)?, path)?;
    let mut planned = Vec::new();
    let mut rows = Vec::new();
    let mut freed = HashSet::new();
    let mut touched = HashSet::new();
    let mut protected = 0;
    let mut unchanged = 0;
    let mut bytes = [0u64; 2];
    let key = |side: &Side, p: &RootRelativePath| {
        (
            side == &Side::Target,
            norm_key(p.as_str(), !pair.job.case_sensitive),
        )
    };
    // Once a Keep Both rename has been reversed, the old name holds the
    // restored original. It must never be retired as a newly copied file.
    let mut restored = HashSet::new();
    for change in &selected {
        if let Inverse::Rename {
            from,
            peer_copy: Some(_),
            ..
        } = &change.inverse
        {
            if matches!(inspect(pair, change, true), Ok(true)) {
                restored.insert(key(&change.side, from));
            }
        }
    }
    for (i, change) in selected.into_iter().enumerate() {
        if !touched.insert(key(&change.side, &change.path)) {
            return Err(invalid("Undo has overlapping file names"));
        }
        let freeing = matches!(&change.inverse, Inverse::Rename { from, .. } if freed.contains(&key(&change.side, from)));
        let status = if matches!(&change.inverse, Inverse::Retire { .. })
            && restored.contains(&key(&change.side, &change.path))
        {
            Ok(true)
        } else {
            inspect(pair, &change, freeing)
        };
        if i >= offset && rows.len() < PAGE {
            rows.push(UndoRow {
                side: change.side.clone(),
                path: change.path.as_str().into(),
                action: label(&change),
                protected: status.as_ref().err().map(ToString::to_string),
                unchanged: matches!(status, Ok(true)),
            });
        }
        match status {
            Ok(true) => unchanged += 1,
            Err(_) => protected += 1,
            Ok(false) => {
                match &change.inverse {
                    Inverse::Retire { .. } => {
                        freed.insert(key(&change.side, &change.path));
                    }
                    Inverse::Replace {
                        original: Image::File { size, .. },
                        ..
                    }
                    | Inverse::Recover {
                        original: Image::File { size, .. },
                        ..
                    } => {
                        let total = &mut bytes[usize::from(change.side == Side::Target)];
                        *total = total
                            .checked_add(*size)
                            .ok_or_else(|| invalid("Recovery size overflow"))?;
                    }
                    _ => {}
                }
                planned.push(change);
            }
        }
    }
    let mut verdict = guard::Verdict::default();
    for (index, (side, root)) in [(Side::Source, pair.source), (Side::Target, pair.target)]
        .into_iter()
        .enumerate()
    {
        if let Some(reason) = guard::roots::write_blocker(
            side.clone(),
            root.as_ref(),
            &[],
            pair.job.fsync,
            pair.job.shared_history,
        ) {
            return Err(io::Error::other(reason));
        }
        guard::space::check_space(
            side.as_str(),
            root,
            bytes[index],
            pair.job.min_free_pct,
            &mut verdict,
        );
    }
    if !verdict.ok() {
        return Err(io::Error::other(verdict.blockers.join(". ")));
    }
    let bytes = bytes[0]
        .checked_add(bytes[1])
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or_else(|| invalid("Recovery size exceeds display limits"))?;
    let approval = if protected == 0 && !planned.is_empty() {
        let decision = fingerprint(&(&planned, &verdict.warnings))?;
        Some(token(&binding, &decision)?)
    } else {
        None
    };
    let preview = UndoPreview {
        run: run.to_owned(),
        path: path.map(str::to_owned),
        approval,
        ready: planned.len(),
        protected,
        unchanged,
        bytes,
        warnings: verdict.warnings,
        rows,
    };
    Ok(Plan {
        preview,
        changes: planned,
    })
}
