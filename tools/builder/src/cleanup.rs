use crate::legacy::adopt_legacy_artifacts;
use crate::processes::{
    release_cleanup_desktop, require_cleanup_blockers_stopped, require_cleanup_process_safety,
};
use crate::project::{release_dir, PROJECT_ID};
use builder_core::{
    confirm_cleanup, execute_cleanup, load_cleanup_manifest, plan_cleanup, print_cleanup_plan,
    verify_cleanup_plan_authorization, BuildError, BuildResult, CleanLevel, CleanTargetSelection,
    CleanupManifest, Host, Runtime,
};

pub(crate) fn cleanup_manifest(runtime: &Runtime) -> BuildResult<CleanupManifest> {
    let manifest = load_cleanup_manifest(runtime.root())?;
    if manifest.project() != PROJECT_ID {
        return Err(BuildError::new(format!(
            "cleanup manifest project {:?} does not match {PROJECT_ID:?}",
            manifest.project()
        )));
    }
    Ok(manifest)
}

pub(crate) fn clean(runtime: &Runtime, level: CleanLevel) -> BuildResult<()> {
    let manifest = cleanup_manifest(runtime)?;
    let plan = plan_cleanup(runtime, &manifest, level, CleanTargetSelection::Project)?;
    print_cleanup_plan(&plan);
    verify_cleanup_plan_authorization(&plan)?;
    if !plan.has_ready_targets() {
        execute_cleanup(runtime, &plan)?.require_success()?;
        return runtime.mark_cleanup_succeeded();
    }
    require_cleanup_preconditions(runtime, level)?;
    require_cleanup_process_safety(runtime, &plan, true)?;
    if !confirm_cleanup(runtime, &plan)? {
        println!("  Clean cancelled; no outputs were removed.");
        return Ok(());
    }

    require_cleanup_preconditions(runtime, level)?;
    require_cleanup_process_safety(runtime, &plan, true)?;
    release_cleanup_desktop(runtime, level)?;
    if level != CleanLevel::Purge {
        adopt_legacy_artifacts(runtime)?;
    }
    require_cleanup_preconditions(runtime, level)?;
    release_cleanup_desktop(runtime, level)?;
    require_cleanup_process_safety(runtime, &plan, false)?;
    execute_cleanup(runtime, &plan)?.require_success()?;
    if runtime.dry_run() {
        println!("  Cleanup dry run complete; committed dist/ would be preserved.");
    } else {
        println!("  Clean complete; committed dist/ was preserved.");
    }
    runtime.mark_cleanup_succeeded()
}

fn require_cleanup_preconditions(runtime: &Runtime, level: CleanLevel) -> BuildResult<()> {
    require_cleanup_blockers_stopped(runtime, level == CleanLevel::Purge)?;
    if runtime.host() == Host::Macos {
        let mut disk_image_roots = vec![release_dir(runtime)?.join("bundle")];
        if level == CleanLevel::Purge {
            disk_image_roots.push(runtime.project_artifact_root(PROJECT_ID)?);
        }
        runtime.require_disk_images_unmounted(&disk_image_roots)?;
    }
    Ok(())
}
