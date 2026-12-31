//! Excluded and newly arrived entries can legitimately keep a directory alive. Report the reason.

/// Classified outcome of a directory deletion attempt.
pub(super) enum DirOutcome {
    Removed,
    /// It was never there in the first place
    Absent,
    /// Sample retained entries for diagnostics. Directories containing only deletable leftovers
    /// already report `Removed`.
    NotEmpty {
        sample: Vec<String>,
    },
    Failed(std::io::Error),
}

pub(super) fn try_delete_dir_vfs(
    exec: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    rel: &str,
    filter: Option<&crate::pipeline::filter::PathFilter>,
    mut checkpoint: impl FnMut() -> std::io::Result<()>,
) -> DirOutcome {
    use crate::fs::vfs::error::VfsErrorKind;
    use crate::fs::vfs::VfsEntryKind;
    if let Err(error) = checkpoint() {
        return DirOutcome::Failed(error);
    }
    match exec.remove_dir(rel) {
        Ok(_) => return DirOutcome::Removed,
        Err(e) if e.kind == VfsErrorKind::NotFound => return DirOutcome::Absent,
        Err(e) if e.kind != VfsErrorKind::NotEmpty => return DirOutcome::Failed(e.into()),
        Err(_) => {}
    }
    // Count symlinks as content. An excluded link may appear in neither snapshot and unlinking it
    // would lose the only record of its target.
    let mut sample = Vec::new();
    let mut all_deletable = true;
    let mut count = 0usize;
    let mut files: Vec<String> = Vec::new();
    let mut dirs: Vec<String> = Vec::new();
    let mut stack = vec![rel.to_string()];
    while let Some(d) = stack.pop() {
        let list = match exec.read_dir(&d) {
            Ok(l) => l,
            Err(e) if e.kind == VfsErrorKind::NotFound => continue,
            Err(e) => return DirOutcome::Failed(e.into()),
        };
        for e in list {
            let child_rel = format!("{}/{}", d.trim_end_matches('/'), e.name);
            match e.meta.kind {
                VfsEntryKind::Directory => {
                    dirs.push(child_rel.clone());
                    stack.push(child_rel);
                }
                VfsEntryKind::File | VfsEntryKind::Symlink => {
                    count += 1;
                    let deletable = filter.map(|f| f.is_deletable(&child_rel)).unwrap_or(false);
                    if !deletable {
                        all_deletable = false;
                    }
                    if sample.len() < 5 {
                        sample.push(child_rel.clone());
                    }
                    files.push(child_rel);
                }
            }
        }
    }
    if count > 0 && !all_deletable {
        return DirOutcome::NotEmpty { sample };
    }
    for f in &files {
        if let Err(error) = checkpoint() {
            return DirOutcome::Failed(error);
        }
        if let Err(e) = exec.remove_file(f) {
            if e.kind != VfsErrorKind::NotFound {
                return DirOutcome::Failed(e.into());
            }
        }
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.matches('/').count()));
    for d in &dirs {
        if let Err(error) = checkpoint() {
            return DirOutcome::Failed(error);
        }
        if let Err(e) = exec.remove_dir(d) {
            if e.kind != VfsErrorKind::NotFound {
                return DirOutcome::Failed(e.into());
            }
        }
    }
    if let Err(error) = checkpoint() {
        return DirOutcome::Failed(error);
    }
    match exec.remove_dir(rel) {
        Ok(_) => DirOutcome::Removed,
        Err(e) if e.kind == VfsErrorKind::NotFound => DirOutcome::Removed,
        Err(e) => DirOutcome::Failed(e.into()),
    }
}
