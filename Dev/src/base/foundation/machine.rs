//! Persist machine identity consistently across artifacts. Sanitize hostnames before placing them
//! in conflict-copy filenames.

/// The operating system this build is running on, as recorded in snapshot headers.
pub fn os_name() -> String {
    std::env::consts::OS.to_string()
}

/// Use `"unknown"` for unavailable hostnames so missing provenance cannot abort a run.
pub fn host_name() -> String {
    hostname::get()
        .map(|host| host.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "unknown".into())
}

/// Hostname → a form safe inside a filename (anything that is not alphanumeric or `-` becomes `-`).
pub fn safe_host(host: &str) -> String {
    host.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hostname_becomes_filename_safe_without_becoming_empty() {
        assert_eq!(safe_host("build-01"), "build-01");
        assert_eq!(safe_host("mac.local"), "mac-local");
        assert_eq!(safe_host("dept/nas:2"), "dept-nas-2");
        assert_eq!(
            safe_host("WIN01"),
            "WIN01",
            "an already-safe host maps to itself"
        );
        assert_eq!(safe_host("my.host:2222"), "my-host-2222");
        assert_eq!(safe_host("主机"), "--");
    }

    #[test]
    fn machine_identity_always_answers() {
        assert!(
            !host_name().is_empty(),
            "an unreadable hostname degrades to a value, never a failure"
        );
        assert!(!os_name().is_empty());
    }
}
