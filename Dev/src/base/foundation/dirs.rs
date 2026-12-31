//! Derive state directories from `config_dir` directly. Never recover it from a child path.

use std::path::PathBuf;

/// Config root: `%APPDATA%\syncdash` on Windows, `$HOME/.config/syncdash` elsewhere.
/// Falls back to a relative directory when neither variable is set, so a stripped
/// environment still runs instead of panicking.
pub fn config_dir() -> PathBuf {
    if let Ok(a) = std::env::var("APPDATA") {
        PathBuf::from(a).join("syncdash")
    } else if let Ok(h) = std::env::var("HOME") {
        PathBuf::from(h).join(".config").join("syncdash")
    } else {
        PathBuf::from("syncdash")
    }
}

/// One TOML per job lives here.
pub fn jobs_dir() -> PathBuf {
    config_dir().join("jobs")
}

/// Archives for sync-mode jobs.
pub fn archive_dir() -> PathBuf {
    config_dir().join("archive")
}

/// Default run-log root. `settings.log_dir` overrides it.
pub fn default_log_dir() -> PathBuf {
    config_dir().join("logs")
}

/// Keep path-bound caches and trash in `%LOCALAPPDATA%\syncdash` or `$HOME/.cache/syncdash`,
/// outside roaming configuration.
pub fn data_dir() -> PathBuf {
    if let Ok(l) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(l).join("syncdash")
    } else if let Ok(h) = std::env::var("HOME") {
        PathBuf::from(h).join(".cache").join("syncdash")
    } else {
        PathBuf::from(".syncdash")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_hangs_off_one_root() {
        let root = config_dir();
        // The suffix must not be load-bearing: each of these is derived from the root, never
        // recovered from a sibling by walking back up with parent().
        assert_eq!(jobs_dir().parent().unwrap(), root);
        assert_eq!(archive_dir().parent().unwrap(), root);
        assert_eq!(default_log_dir().parent().unwrap(), root);
    }
}
