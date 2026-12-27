//! Opening the panel reads local receipts only. An explicit size check
//! resolves a saved job through the ordinary router and uses only stat calls.
use super::roots::{check_resolved_pair, resolve_root};
use crate::job::SingleTargetJob;
use crate::pipeline::apply::recovery::{inventory, Probe, RecoveryPage};

pub fn transfers(offset: usize, check: Option<&SingleTargetJob>) -> std::io::Result<RecoveryPage> {
    let Some(job) = check else {
        return inventory(offset, None);
    };
    if !super::diagnostics::supports(job) {
        return Err(std::io::Error::other(
            "Choose a job with an SSH or SFTP folder",
        ));
    }
    let source = resolve_root(&job.configuration().source)?;
    let target = resolve_root(job.target())?;
    check_resolved_pair(source.as_ref(), target.as_ref())?;
    let id = |v| {
        crate::fs::lock::ledger_id(v)?.ok_or_else(|| {
            std::io::Error::other(
                "This folder has no SyncDash lease history. Verify the job before retrying",
            )
        })
    };
    let probe = Probe {
        left: id(&source)?,
        right: id(&target)?,
        source: source.as_ref(),
        target: target.as_ref(),
    };
    inventory(offset, Some(&probe))
}
