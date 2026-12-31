//! Retained results outlive their job configuration. Recheck job existence, revision and target
//! to distinguish executable workspaces from view-only or missing ones.

use syncdash::job;

use crate::contracts::compare::CompareIdentity;
use crate::features::compare::evidence::repository::CompareWorkspaceJobState;
use crate::features::jobs::target::resolve_target;

pub(crate) fn job_state_for(
    compare_identity: &CompareIdentity,
) -> Result<CompareWorkspaceJobState, String> {
    match job::load_by_id(&compare_identity.job_id) {
        Ok((job_name, full_job)) => {
            let config_revision = job::config_revision(&full_job)
                .map_err(|error| format!("Job '{job_name}': {error}"))?;
            if config_revision != compare_identity.config_revision {
                return Ok(CompareWorkspaceJobState::ConfigurationChanged);
            }
            // A matching revision cannot make a missing target usable.
            resolve_target(&full_job, Some(compare_identity.target_index))?;
            Ok(CompareWorkspaceJobState::Current { job_name })
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(CompareWorkspaceJobState::Deleted)
        }
        Err(error) => Err(error.to_string()),
    }
}

/// Require the revision the user saw at selection time, even if the job changed in flight.
pub(crate) fn require_expected_config_revision(
    job_name: &str,
    expected_config_revision: &str,
    current_config_revision: &str,
) -> Result<(), String> {
    if current_config_revision != expected_config_revision {
        return Err(format!("Job '{job_name}' changed before its Compare workspace could be restored — refresh the job and try again"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_revision_rejects_a_delayed_selection_request() {
        assert!(require_expected_config_revision("Archive", "revision-a", "revision-a").is_ok());
        let error =
            require_expected_config_revision("Archive", "revision-a", "revision-b").unwrap_err();
        assert!(error.contains("changed before its Compare workspace could be restored"));
    }
}
