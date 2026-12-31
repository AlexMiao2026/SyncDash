//! Only local roots may reach the shell. A remote phrase could otherwise name an unrelated local file.
//! RootRelativePath prevents traversal outside the compared root.

use syncdash::pipeline::compare::evidence::side_paths;

use crate::contracts::compare::{CompareFileSideDto, CompareIdentity};
use crate::features::compare::evidence::repository::CompareResultRepository;
use crate::features::compare::export::presentation::presented_operation;

/// Resolve the reviewed direction from retained evidence so callers cannot supply arbitrary paths.
pub(crate) fn compare_row_path(
    results: &CompareResultRepository,
    compare_identity: &CompareIdentity,
    index: usize,
    side: CompareFileSideDto,
    direction_reversed: bool,
) -> Result<std::path::PathBuf, String> {
    let retained = results
        .require_exact(compare_identity)
        .map_err(|error| error.to_string())?;
    let operation = presented_operation(
        retained.plan_operations(),
        retained.plan_metadata(),
        index,
        direction_reversed,
    )?;
    let (source_relative, target_relative) = side_paths(&operation);
    let (root, relative, side_name) = match side {
        CompareFileSideDto::Source => (
            retained.plan_header().source_root.as_str(),
            source_relative,
            "source",
        ),
        CompareFileSideDto::Target => (
            retained.plan_header().target_root.as_str(),
            target_relative,
            "target",
        ),
    };
    let relative = relative
        .ok_or_else(|| format!("Compare row {} has no {side_name}-side path", index + 1))?;
    local_compare_path(root, relative)
}

fn local_compare_path(root: &str, relative: &str) -> Result<std::path::PathBuf, String> {
    let relative = syncdash::foundation::path::RootRelativePath::new(relative)
        .map_err(|error| error.to_string())?;
    let syncdash::fs::vfs::spec::RootSpec::Local(root) = syncdash::fs::vfs::spec::parse(root)
    else {
        return Err("File Manager reveal is only available for roots on this computer".into());
    };
    Ok(syncdash::foundation::path::join_native(
        &root,
        relative.as_str(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_paths_accept_only_safe_entries_under_local_roots() {
        let path = local_compare_path("/root", "folder/file.txt").unwrap();
        assert_eq!(
            path,
            syncdash::foundation::path::join_native(
                std::path::Path::new("/root"),
                "folder/file.txt"
            )
        );
        assert!(local_compare_path("/root", "../outside").is_err());
        assert!(local_compare_path("sftp://host/root", "file.txt").is_err());
    }
}
