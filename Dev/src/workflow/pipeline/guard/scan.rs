//! Walk errors can look like deletions. Compare suppresses unread subtrees on both sides, so those
//! indicate missing coverage instead.

use super::Verdict;

/// Warn when skipped entries could be mistaken for deletions.
pub fn check_scan_complete(label: &str, walk_errors: u64, samples: &[String], v: &mut Verdict) {
    if walk_errors == 0 {
        return;
    }
    let named = if samples.is_empty() {
        String::new()
    } else {
        format!(" Could not read: {}.", samples.join(" | "))
    };
    let msg = format!(
        "{label}: the scan skipped {walk_errors} entr(ies) it could not read, so they are absent \
         from this side's table — which compare reads as deleted, not as unseen.{named}"
    );
    v.warnings.push(format!(
        "{msg} Re-scan if those entries are not really gone."
    ));
}

/// List every unread subtree so the operator can address all missing permissions at once.
pub fn check_scan_coverage(label: &str, unread_paths: &[String], v: &mut Verdict) {
    if unread_paths.is_empty() {
        return;
    }
    v.warnings.push(format!(
        "{label}: {} subtree(s) could not be read, so this comparison left them out on both sides \
         — nothing under them will be copied or deleted, and nothing there has been compared: {}. \
         Grant access and compare again to include them.",
        unread_paths.len(),
        unread_paths.join(" | ")
    ));
}

/// Warn about `.<name>.icloud` placeholders. Mirror can copy the stub and delete the real file
/// because its name is missing. Excluding only the stub leaves the deletion in place.
pub fn check_materialized(label: &str, stubs: u64, samples: &[String], v: &mut Verdict) {
    if stubs == 0 {
        return;
    }
    let named = if samples.is_empty() {
        String::new()
    } else {
        format!(" For example: {}.", samples.join(" | "))
    };
    let msg = format!(
        "{label}: {stubs} file(s) are iCloud placeholders — their contents are not on this disk, \
         and their real names are absent from this side's table.{named} Synchronizing would copy \
         the placeholder over the real file on the other side and delete the original. Excluding \
         them does not help: the delete comes from the missing name, not from the placeholder."
    );
    v.warnings.push(format!(
        "{msg} Download them first (Finder, or `brctl download <path>`), or exclude the whole tree."
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_reported_and_say_why_excluding_them_will_not_help() {
        let mut v = Verdict::default();
        let s = ["Docs/.Report.pdf.icloud".to_string()];
        check_materialized("source", 1, &s, &mut v);
        assert!(v.ok(), "placeholders are reported, not refused");
        assert_eq!(v.warnings.len(), 1);
        assert!(v.warnings[0].contains("Docs/.Report.pdf.icloud"));
        assert!(v.warnings[0].contains("Excluding them does not help"));
    }

    #[test]
    fn a_materialized_tree_says_nothing() {
        let mut v = Verdict::default();
        check_materialized("source", 0, &[], &mut v);
        assert!(v.ok() && v.warnings.is_empty());
    }

    #[test]
    fn a_complete_scan_says_nothing() {
        let mut v = Verdict::default();
        check_scan_complete("source", 0, &[], &mut v);
        assert!(v.ok());
        assert!(v.warnings.is_empty(), "a clean scan must not produce noise");
    }

    #[test]
    fn one_skipped_entry_blocks_and_names_it() {
        let mut v = Verdict::default();
        let samples = ["/Users/x/Desktop: Operation not permitted (os error 1)".to_string()];
        check_scan_complete("source", 1, &samples, &mut v);
        assert!(v.ok(), "unread entries are reported, not refused");
        assert_eq!(
            v.warnings.len(),
            1,
            "a single skipped entry is enough to report"
        );
        assert!(v.warnings[0].contains("/Users/x/Desktop"));
    }
}
