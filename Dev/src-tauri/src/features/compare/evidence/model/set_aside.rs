//! Retained Compare results that startup could not validate and moved out of the repository.

use std::path::PathBuf;

/// One stored result this build could not validate when the repository opened.
///
/// Startup removes it from the index before anything is loaded, so it is never restored, shown,
/// or offered for Apply. Its bytes are moved rather than deleted, so they stay available to a
/// person who wants to inspect them.
#[derive(Debug)]
pub(crate) struct SetAsideCompareResult {
    pub(crate) result_id: String,
    /// The display name the index held; `None` for an artifact no index entry named.
    pub(crate) job_name: Option<String>,
    pub(crate) reason: String,
    /// Where the artifact now lives; `None` when the indexed artifact was already missing.
    pub(crate) moved_to: Option<PathBuf>,
}

impl std::fmt::Display for SetAsideCompareResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Compare result {}", self.result_id)?;
        if let Some(job_name) = &self.job_name {
            write!(formatter, " of job '{job_name}'")?;
        }
        write!(
            formatter,
            " was set aside because this build cannot validate it: {}. It is no longer shown or offered for Apply",
            self.reason
        )?;
        match &self.moved_to {
            Some(path) => write!(formatter, "; its file was moved to {}", path.display())?,
            None => formatter.write_str("; its file was already missing")?,
        }
        formatter.write_str(". Run Compare again for a current result.")
    }
}
