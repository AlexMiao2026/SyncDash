//! Presets expand into editable `Job::exclude` lines shared by local filters and peer scans.
//! Deselecting a preset removes its exact lines. No implicit preset applies at match time.

pub struct JunkPreset {
    /// Stable id: what a job file, the `--junk` CLI flag and the editor checkbox all agree on
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub patterns: &'static [&'static str],
    /// Default to both Windows and macOS exclusions. Asymmetric filtering can cause mirror
    /// deletions.
    pub default_on: bool,
}

/// Presets must be disjoint so deselecting one cannot remove another's rules. Keep `windows`,
/// `macos` and `dev` identical to legacy lists for migration.
pub const JUNK_PRESETS: &[JunkPreset] = &[
    JunkPreset {
        id: "windows",
        label: "Windows",
        hint: "Recycle bin, restore points, the search index, per-folder view state",
        patterns: &[
            "*/System Volume Information/", "*/$RECYCLE.BIN/", "*/RECYCLE?/", "*/Recovery/",
            "*/Thumbs.db", "*/desktop.ini",
        ],
        default_on: true,
    },
    JunkPreset {
        id: "macos",
        label: "macOS",
        hint: "Spotlight/FSEvents stores, trashes, .DS_Store, and the ._ resource-fork twins a non-Mac disk collects",
        patterns: &[
            "*/.Spotlight-V100/", "*/.fseventsd/", "*/.Trashes/", "*/.TemporaryItems/",
            "*/.DocumentRevisions-V100/", "*/.DS_Store", "*/._*",
        ],
        default_on: true,
    },
    JunkPreset {
        id: "linux",
        label: "Linux",
        hint: "Per-volume trash, lost+found, KDE folder settings, and the hidden files NFS/FUSE leave behind",
        patterns: &["*/.Trash-*/", "*/lost+found/", "*/.directory", "*/.fuse_hidden*", "*/.nfs*"],
        default_on: false,
    },
    JunkPreset {
        id: "dev",
        label: "Developer",
        hint: "Rebuildable build output and dependency trees. Off by default — .git is a normal file tree too; turn it on when code travels by git and only the working files need syncing",
        patterns: &[
            "*/.git/", "*/node_modules/", "*/target/", "*/build/", "*/dist/", "*/__pycache__/",
            "*/.venv/", "*/venv/", "*/worktrees/", "*/sync.ffs_db", "*/sync.ffs_lock",
        ],
        default_on: false,
    },
    JunkPreset {
        id: "ide",
        label: "Editor / IDE state",
        hint: "Per-machine editor state: .idea, .vscode, .vs, vim swap files, editor backups. Separate from Developer on purpose — plenty of teams commit .vscode and want it synced",
        patterns: &["*/.idea/", "*/.vscode/", "*/.vs/", "*/.history/", "*/*.swp", "*/*.swo", "*/*~"],
        default_on: false,
    },
    JunkPreset {
        id: "office",
        label: "Office lock files",
        hint: "The owner/lock files Word, Excel, LibreOffice and Access write next to an open document — they change constantly, mean nothing on the far side, and make a document folder look permanently out of sync",
        patterns: &["*/~$*", "*/.~lock.*#", "*/*.laccdb", "*/*.wbk"],
        default_on: false,
    },
    JunkPreset {
        id: "synctool",
        label: "Other sync tools",
        hint: "Dropbox / Syncthing / Resilio / iCloud bookkeeping. Copying another sync tool's state across machines is a classic way to confuse it about which replica it is",
        patterns: &[
            "*/.dropbox", "*/.dropbox.attr", "*/.dropbox.cache/", "*/.stfolder/", "*/.stversions/",
            "*/.stignore", "*/.syncthing.*", "*/.sync/", "*/*.icloud",
        ],
        default_on: false,
    },
];

pub fn junk_preset(id: &str) -> Option<&'static JunkPreset> {
    JUNK_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(id.trim()))
}

/// The exclude list a brand-new job starts with: every `default_on` preset, materialized.
/// New jobs are born with these **visible in `exclude`**, not implied by a flag somewhere.
pub fn default_junk_patterns() -> Vec<String> {
    expand_junk_presets(JUNK_PRESETS.iter().filter(|p| p.default_on).map(|p| p.id))
}

/// Trim IDs and ignore blanks and `none`. Reject unknown IDs with a display-ready error to prevent
/// silently weakening the filter.
pub fn parse_preset_ids<I: IntoIterator<Item = S>, S: AsRef<str>>(
    ids: I,
) -> Result<Vec<String>, String> {
    let mut wanted = Vec::new();
    for id in ids {
        let id = id.as_ref().trim();
        if id.is_empty() || id.eq_ignore_ascii_case("none") {
            continue;
        }
        if junk_preset(id).is_none() {
            let known: Vec<&str> = JUNK_PRESETS.iter().map(|p| p.id).collect();
            return Err(format!(
                "unknown junk preset '{id}' (known: {}, or `none`)",
                known.join(", ")
            ));
        }
        wanted.push(id.to_string());
    }
    Ok(wanted)
}

/// Preset ids → their patterns, in table order, deduplicated. Unknown ids are the caller's problem
/// (`junk_preset` returns None) — silently dropping one would be a filter that isn't what it says it is.
pub fn expand_junk_presets<I: IntoIterator<Item = S>, S: AsRef<str>>(ids: I) -> Vec<String> {
    let wanted: Vec<&str> = ids
        .into_iter()
        .filter_map(|s| junk_preset(s.as_ref()).map(|p| p.id))
        .collect();
    let mut out = Vec::new();
    for p in JUNK_PRESETS.iter().filter(|p| wanted.contains(&p.id)) {
        for pat in p.patterns {
            if !out.iter().any(|e: &String| same_exclude_entry(e, pat)) {
                out.push((*pat).to_string());
            }
        }
    }
    out
}

/// Deduplicate preset lines by separator and `text::fold` normalization without matching
/// wildcards.
pub fn same_exclude_entry(a: &str, b: &str) -> bool {
    let norm = |s: &str| crate::foundation::text::fold(s.trim()).replace('\\', "/");
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::filter::PathFilter;

    #[test]
    fn presets_expand_into_the_exclude_list() {
        let pf = PathFilter::build(&[], &default_junk_patterns());
        assert!(
            !pf.pass_file("a/.DS_Store"),
            "macOS junk, via the default-on presets"
        );
        assert!(!pf.pass_file(".DS_Store")); // the root level is hit too, via the */x double registration
        assert!(!pf.pass_file("a/Thumbs.db"), "Windows junk, likewise");
        assert!(pf.pass_dir("proj/.git").0, "dev is not default-on");
        assert!(pf.pass_file("proj/src/main.rs"));

        let pfd = PathFilter::build(&[], &expand_junk_presets(["windows", "macos", "dev"]));
        assert!(!pfd.pass_dir("proj/.git").0);
        assert!(!pfd.pass_dir("proj/node_modules").0);
        assert!(!pfd.pass_dir("proj/node_modules").1);

        let pfw = PathFilter::build(&[], &expand_junk_presets(["windows"]));
        assert!(!pfw.pass_file("a/Thumbs.db"));
        assert!(
            pfw.pass_file("a/.DS_Store"),
            "the Windows preset leaves Mac names alone"
        );

        let pfo = PathFilter::build(
            &[],
            &expand_junk_presets(["office", "ide", "linux", "synctool"]),
        );
        assert!(!pfo.pass_file("docs/~$report.docx"), "Word owner file");
        assert!(
            !pfo.pass_file("docs/.~lock.report.odt#"),
            "LibreOffice lock file"
        );
        assert!(!pfo.pass_dir("proj/.idea").0);
        assert!(!pfo.pass_file("src/main.rs.swp"));
        assert!(!pfo.pass_dir("vol/lost+found").0);
        assert!(!pfo.pass_dir("vol/.Trash-1000").0);
        assert!(!pfo.pass_dir("share/.stfolder").0);
        assert!(
            pfo.pass_file("docs/report.docx"),
            "the real document is untouched"
        );
    }

    /// Preset removal requires disjoint patterns.
    #[test]
    fn presets_are_disjoint_and_well_formed() {
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for p in JUNK_PRESETS {
            assert!(!p.patterns.is_empty(), "preset '{}' has no patterns", p.id);
            assert!(junk_preset(p.id).is_some(), "'{}' must resolve by id", p.id);
            for pat in p.patterns {
                if let Some((owner, _)) = seen.iter().find(|(_, q)| same_exclude_entry(q, pat)) {
                    panic!("pattern '{pat}' appears in both '{owner}' and '{}'", p.id);
                }
                seen.push((p.id, pat));
            }
        }
        // Ids are what job files and the --junk flag persist: a collision would make one unreachable
        let mut ids: Vec<&str> = JUNK_PRESETS.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n, "preset ids must be unique");
        assert!(junk_preset("no-such-preset").is_none());
        assert!(expand_junk_presets(["no-such-preset"]).is_empty());
    }

    /// The gate every shell shares: `none` and blanks are an opt-out, an unknown id is a refusal.
    #[test]
    fn preset_id_parsing_drops_the_opt_out_and_refuses_the_unknown() {
        assert_eq!(
            parse_preset_ids([" windows ", "", "none", "macos"]).unwrap(),
            vec!["windows".to_string(), "macos".to_string()]
        );
        assert!(parse_preset_ids(["NONE"]).unwrap().is_empty());
        let refusal = parse_preset_ids(["windows", "no-such-preset"]).unwrap_err();
        assert!(
            refusal.starts_with("unknown junk preset 'no-such-preset' (known: windows,"),
            "the refusal names the id and lists the known ones: {refusal}"
        );
    }

    #[test]
    fn duplicate_detection_folds_case_and_separators() {
        assert!(same_exclude_entry("*/Thumbs.db", "*\\thumbs.DB"));
        assert!(same_exclude_entry("  */.git/  ", "*/.git/"));
        assert!(
            !same_exclude_entry("*/.git/", "*/.git"),
            "trailing / means directory-only — a different rule"
        );
        assert!(!same_exclude_entry("*/build/", "*/dist/"));
        let v = expand_junk_presets(["windows", "windows", "macos"]);
        for (i, a) in v.iter().enumerate() {
            assert!(
                !v[i + 1..].iter().any(|b| same_exclude_entry(a, b)),
                "duplicate line '{a}'"
            );
        }
    }
}
