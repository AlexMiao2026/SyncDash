//! The job's case policy controls matching and collision protection. Only a known insensitive
//! volume can contradict a case-sensitive declaration. Warn because filesystem-name heuristics can
//! be wrong. Compare rejects actual collisions, and unattended AutoScan refuses warnings.

use super::Verdict;
use crate::fs::vfs::CaseSense;

pub(super) fn check_case_declaration(
    label: &str,
    root: &std::sync::Arc<dyn crate::fs::vfs::Vfs>,
    declared_case_sensitive: bool,
    out: &mut Verdict,
) {
    if !declared_case_sensitive {
        return;
    }
    if root.caps().case_sensitivity != CaseSense::Insensitive {
        return;
    }
    out.warnings.push(format!(
        "{label}: this job declares case_sensitive = true, but {} measures as a case-insensitive \
         filesystem — names there that differ only in case are one entry, so a pair this job \
         compares as two separate files cannot both exist on this root. Planning refuses every \
         write that would fold onto another rather than picking a winner, so those pairs arrive as \
         conflicts. Set case_sensitive = false to match this volume, or rename one of each pair.",
        root.display()
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::vfs::memory::MemVfs;
    use crate::fs::vfs::Vfs;

    fn root(case: CaseSense) -> std::sync::Arc<dyn Vfs> {
        std::sync::Arc::new(MemVfs::new("mem").without(|caps| caps.case_sensitivity = case))
    }

    #[test]
    fn a_declaration_the_measured_volume_contradicts_is_reported() {
        let mut verdict = Verdict::default();
        check_case_declaration("target", &root(CaseSense::Insensitive), true, &mut verdict);
        assert!(
            verdict.ok(),
            "a declaration mismatch must never refuse the run"
        );
        assert_eq!(verdict.warnings.len(), 1, "{verdict:?}");
        assert!(
            verdict.warnings[0].starts_with("target:"),
            "the message has to name the side it measured: {}",
            verdict.warnings[0]
        );
        assert!(
            verdict.warnings[0].contains("case_sensitive"),
            "the message has to name the setting the user would change: {}",
            verdict.warnings[0]
        );
    }

    #[test]
    fn an_unprobed_volume_says_nothing() {
        let mut verdict = Verdict::default();
        check_case_declaration("target", &root(CaseSense::Unknown), true, &mut verdict);
        assert_eq!(
            verdict,
            Verdict::default(),
            "Unknown is the honest not-probed answer, not evidence of a contradiction"
        );
    }

    #[test]
    fn a_case_insensitive_job_says_nothing() {
        let mut verdict = Verdict::default();
        check_case_declaration("target", &root(CaseSense::Insensitive), false, &mut verdict);
        assert_eq!(
            verdict,
            Verdict::default(),
            "the default job agrees with the volume, so there is nothing to report"
        );
    }

    #[test]
    fn a_measured_case_sensitive_volume_says_nothing() {
        let mut verdict = Verdict::default();
        check_case_declaration("source", &root(CaseSense::Sensitive), true, &mut verdict);
        assert_eq!(
            verdict,
            Verdict::default(),
            "the measurement confirms the declaration"
        );
    }
}
