//! Job list projection, target selection and mutation consequences.

pub(crate) mod editor;
pub(crate) mod mutation;
pub(crate) mod target;

use crate::contracts::jobs::JobDto;
use syncdash::{job, run};

pub(crate) fn list_entry(name: String, job: job::Job) -> Result<JobDto, String> {
    let config_revision = job::config_revision(&job).map_err(|e| format!("Job '{name}': {e}"))?;
    Ok(JobDto {
        name,
        config_revision,
        rigor_resolved: job.rigor_resolved().into(),
        is_peer_job: run::is_peer_job(&job),
        ssh_checks: run::diagnostics::supported_targets(&job),
        job_id: job.job_id,
        mode: job.mode,
        rigor: job.rigor,
        source: job.source,
        shared_history: job.shared_history,
        versioning: job.versioning,
        delta: job.delta,
        parallel: job.parallel,
        include: job.include,
        exclude: job.exclude,
        autoscan_interval_secs: job.autoscan_interval_secs,
        autoscan_auto_apply: job.autoscan_auto_apply,
        max_delete_ratio: job.max_delete_ratio,
        targets: job.targets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_rigor_matches_local_scan_and_apply_after_overrides() {
        let local = job::Job {
            source: "/data/source".into(),
            targets: vec!["/data/target".into()],
            ..Default::default()
        };
        let mut cases = job::rigor::RIGOR_CHOICES
            .iter()
            .map(|name| job::Job {
                rigor: name.to_string(),
                ..local.clone()
            })
            .collect::<Vec<_>>();
        cases.push(job::Job {
            rigor: "paranoid".into(),
            evidence: Some("none".into()),
            verify_writes: Some(false),
            ..local
        });
        for job in cases {
            job.validate().unwrap();
            let entry = list_entry("Local".into(), job.clone()).unwrap();
            assert_eq!(entry.rigor, job.rigor);
            assert_eq!(entry.config_revision, job::config_revision(&job).unwrap());
            let listed = entry.rigor_resolved;
            let scan = run::scan_opts(&job);
            assert_eq!(listed.evidence, run::evidence_label(&scan));
            assert_eq!(listed.use_cache, scan.use_cache);
            assert_eq!(
                listed.escalate,
                job.read_caps_query(2000, true, true).escalate
            );
            assert_eq!(listed.verify_writes, job.apply_opts(None, false).verify);
        }
    }
}
