//! Path filter with FFS semantics (ported from FreeFileSync 14.10 base/path_filter.cpp, a GPL
//! project — an independent rewrite of its semantics, not copied code).
//!
//! Match case-insensitively with `/` or `\`. `*` crosses directories, `?` matches one
//! non-separator. Trailing `/` or `/*` selects a subtree, `:` files only. Leading `/` anchors at
//! root. `*/abc` includes root-level `abc`. `matches_begin` keeps possible include prefixes
//! traversable.
//!
//! Use Compare's NFC-then-uppercase `foundation::text::fold`. Asymmetric exclusions can cause
//! mirror deletions.
//!
//! Syncthing extensions (`lib/ignore/ignore.go:372,380`) add `!` to override excludes. Untracked
//! `deletable` entries (`(?d)`) may be removed with their parent.

use std::collections::HashSet;

#[derive(Default, Clone)]
struct Masks {
    wild: Vec<String>,
    plain: HashSet<String>, // wildcard-free relative paths: constant-time lookup (the same trick FFS uses)
}

impl Masks {
    fn insert(&mut self, mask: &str) {
        if mask.is_empty() {
            return;
        }
        if mask.contains('?') || mask.contains('*') {
            self.wild.push(mask.to_string());
        } else {
            self.plain.insert(mask.to_string());
        }
    }

    fn matches(&self, path: &str, allow_parent: bool) -> bool {
        if self
            .wild
            .iter()
            .any(|m| matches_mask(path, m, allow_parent))
        {
            return true;
        }
        if allow_parent {
            let mut p = path;
            loop {
                if self.plain.contains(p) {
                    return true;
                }
                match p.rfind('/') {
                    Some(i) => p = &p[..i],
                    None => return false,
                }
            }
        } else {
            self.plain.contains(path)
        }
    }

    /// Does path match the start of some mask (with a sub-path still to come) — decides whether descending is worthwhile
    fn matches_begin(&self, path: &str) -> bool {
        self.wild.iter().any(|m| mask_begin_wild(path, m))
            || self.plain.iter().any(|m| {
                m.len() > path.len() + 1 && m.as_bytes()[path.len()] == b'/' && m.starts_with(path)
            })
    }
}

/// Byte-for-byte port of FFS matchesMask: `*` crosses '/', `?` does not
fn matches_mask(path: &str, mask: &str, allow_parent: bool) -> bool {
    fn go(p: &[u8], m: &[u8], allow_parent: bool) -> bool {
        let mut pi = 0usize;
        let mut mi = 0usize;
        loop {
            if mi == m.len() {
                return if allow_parent {
                    pi == p.len() || p[pi] == b'/'
                } else {
                    pi == p.len()
                };
            }
            match m[mi] {
                b'?' => {
                    if pi == p.len() || p[pi] == b'/' {
                        return false;
                    }
                    pi += 1;
                    mi += 1;
                }
                b'*' => {
                    while mi < m.len() && m[mi] == b'*' {
                        mi += 1;
                    }
                    if mi == m.len() {
                        return true;
                    }
                    let c = m[mi];
                    mi += 1;
                    if c == b'?' {
                        while pi < p.len() {
                            let ch = p[pi];
                            pi += 1;
                            if ch != b'/' && go(&p[pi..], &m[mi..], allow_parent) {
                                return true;
                            }
                        }
                    } else {
                        while pi < p.len() {
                            let ch = p[pi];
                            pi += 1;
                            if ch == c && go(&p[pi..], &m[mi..], allow_parent) {
                                return true;
                            }
                        }
                    }
                    return false;
                }
                c => {
                    if pi == p.len() || p[pi] != c {
                        return false;
                    }
                    pi += 1;
                    mi += 1;
                }
            }
        }
    }
    go(path.as_bytes(), mask.as_bytes(), allow_parent)
}

/// path matches only the beginning of mask (FFS matchesMaskBegin<true>)
fn mask_begin_wild(path: &str, mask: &str) -> bool {
    let p = path.as_bytes();
    let m = mask.as_bytes();
    let mut pi = 0usize;
    for mi in 0..m.len() {
        match m[mi] {
            b'?' => {
                if pi >= p.len() || p[pi] == b'/' {
                    return false;
                }
                pi += 1;
            }
            b'*' => return true,
            c => {
                if pi >= p.len() {
                    return c == b'/' && m.len() - mi > 1; // a strict sub-path is required
                }
                if p[pi] != c {
                    return false;
                }
                pi += 1;
            }
        }
    }
    false
}

#[derive(Default, Clone)]
struct MaskSet {
    file_masks: Masks,
    folder_masks: Masks,
}

impl MaskSet {
    fn is_empty(&self) -> bool {
        self.file_masks.wild.is_empty()
            && self.file_masks.plain.is_empty()
            && self.folder_masks.wild.is_empty()
            && self.folder_masks.plain.is_empty()
    }
}

fn parse_phrase(phrase: &str, set: &mut MaskSet) {
    let norm = crate::foundation::text::fold(phrase.trim()).replace('\\', "/");
    if norm.is_empty() {
        return;
    }
    fn process_tail(t: &str, set: &mut MaskSet) {
        if let Some(stripped) = t.strip_suffix(':') {
            set.file_masks.insert(stripped);
        } else if t.ends_with('/') {
            set.folder_masks.insert(t.trim_end_matches('/'));
        } else if let Some(stripped) = t.strip_suffix("/*") {
            set.folder_masks.insert(stripped);
        } else {
            set.file_masks.insert(t);
            set.folder_masks.insert(t);
        }
    }
    if let Some(tail) = norm.strip_prefix('/') {
        process_tail(tail, set);
    } else {
        process_tail(&norm, set);
        if let Some(tail) = norm.strip_prefix("*/") {
            process_tail(tail, set); // FFS double registration: `*/abc` also hits a root-level abc
        }
    }
}

/// Always exclude SyncDash metadata. Every other exclusion, including editable junk presets, comes
/// from `Job::exclude` and travels to peer scans. Report exclusion counts in the UI.
#[derive(Clone)]
pub struct PathFilter {
    include: MaskSet,
    exclude: MaskSet,
    /// `!`-prefixed exceptions: a hit lets it through, overriding exclude
    except: MaskSet,
    /// Synonym for syncthing's `(?d)`: not synced, but may be deleted along with its parent dir
    deletable: MaskSet,
    /// When an unanchored exception (one not starting with `/`) exists, excluded directories can no
    /// longer be pruned — the exception may be hiding inside. Anchored exceptions (`!/a/b/keep.log`) do not affect pruning.
    except_blocks_pruning: bool,
}

impl PathFilter {
    /// Empty include → defaults to `*`; exclude = the given entries (plus SELF, always). The syntax
    /// is FFS syntax (plus the `!` exception prefix).
    pub fn build(includes: &[String], excludes: &[String]) -> PathFilter {
        Self::build_full(includes, excludes, &[])
    }

    /// Full constructor. `excludes` is the **whole** exclude policy bar SELF: junk presets have already
    /// been materialized into it by the time a filter is built, so there is one list to read and one to trust.
    pub fn build_full(
        includes: &[String],
        excludes: &[String],
        deletables: &[String],
    ) -> PathFilter {
        let extra_excludes = excludes;
        let mut inc = MaskSet::default();
        if includes.is_empty() {
            parse_phrase("*", &mut inc);
        } else {
            for p in includes {
                parse_phrase(p, &mut inc);
            }
        }
        let mut exc = MaskSet::default();
        let mut exn = MaskSet::default();
        let mut blocks_pruning = false;
        for p in crate::foundation::names::self_excludes() {
            parse_phrase(&p, &mut exc);
        }
        for p in extra_excludes {
            match p.trim().strip_prefix('!') {
                Some(rest) => {
                    let rest = rest.trim();
                    if rest.is_empty() {
                        continue;
                    }
                    if !rest.starts_with('/') {
                        blocks_pruning = true;
                    }
                    parse_phrase(rest, &mut exn);
                }
                None => parse_phrase(p, &mut exc),
            }
        }
        let mut del = MaskSet::default();
        for p in deletables {
            parse_phrase(p, &mut del);
        }
        PathFilter {
            include: inc,
            exclude: exc,
            except: exn,
            deletable: del,
            except_blocks_pruning: blocks_pruning,
        }
    }

    /// Does this path hit a `!` exception
    fn is_excepted(&self, path_upper: &str, parent: Option<&str>) -> bool {
        self.except.file_masks.matches(path_upper, false)
            || parent.is_some_and(|pp| self.except.folder_masks.matches(pp, true))
    }

    /// rel is '/'-separated with no leading separator
    pub fn pass_file(&self, rel: &str) -> bool {
        // Atomic-write temp files: never enter the table under any circumstances (not driven by mask matching, so editing exclude can't let them in by accident)
        if crate::fs::staged::is_temp_rel(rel) {
            return false;
        }
        let path = crate::foundation::text::fold(rel);
        let parent = path.rfind('/').map(|i| &path[..i]);
        if !self.is_excepted(&path, parent)
            && (self.exclude.file_masks.matches(&path, false)
                || parent.is_some_and(|pp| self.exclude.folder_masks.matches(pp, true)))
        {
            return false;
        }
        self.include.file_masks.matches(&path, false)
            || parent.is_some_and(|pp| self.include.folder_masks.matches(pp, true))
    }

    /// Returns (does the dir itself enter the table, might a child match — decides whether to descend)
    pub fn pass_dir(&self, rel: &str) -> (bool, bool) {
        let path = crate::foundation::text::fold(rel);
        let excepted = self.except.folder_masks.matches(&path, true);
        if !excepted && self.exclude.folder_masks.matches(&path, true) {
            // Directory excluded. With an unanchored exception we still descend — the exception may be hiding inside.
            let child = self.except_blocks_pruning
                && (self.except.file_masks.matches_begin(&path)
                    || self.except.folder_masks.matches_begin(&path));
            return (false, child);
        }
        if self.include.folder_masks.matches(&path, true) {
            return (true, true);
        }
        let child = self.include.file_masks.matches_begin(&path)
            || self.include.folder_masks.matches_begin(&path);
        (false, child)
    }

    /// syncthing `(?d)`: this item may be removed along with its parent dir; it does not count as a "dir not empty" blocker.
    /// Temp files are inherently deletable (they are the debris of the last interrupted run).
    pub fn is_deletable(&self, rel: &str) -> bool {
        if crate::fs::staged::is_temp_rel(rel) {
            return true;
        }
        let path = crate::foundation::text::fold(rel);
        let parent = path.rfind('/').map(|i| &path[..i]);
        self.deletable.file_masks.matches(&path, false)
            || parent.is_some_and(|pp| self.deletable.folder_masks.matches(pp, true))
    }
}

/// Advanced Filters preview only the supplied masks with the same matcher as job excludes. Ignore
/// SELF, job filters and allowlists.
pub fn mask_hits(masks: &[String], rels: &[String]) -> Vec<bool> {
    let mut set = MaskSet::default();
    for m in masks {
        if !m.trim().is_empty() {
            parse_phrase(m, &mut set);
        }
    }
    if set.is_empty() {
        return vec![false; rels.len()];
    }
    rels.iter()
        .map(|rel| {
            let path = crate::foundation::text::fold(&rel.trim().replace('\\', "/"));
            let parent = path.rfind('/').map(|i| path[..i].to_string());
            set.file_masks.matches(&path, false)
                || parent
                    .as_deref()
                    .is_some_and(|pp| set.folder_masks.matches(pp, true))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(inc: &[&str], exc: &[&str]) -> PathFilter {
        PathFilter::build(
            &inc.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            &exc.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        )
    }

    #[test]
    fn nothing_is_excluded_behind_the_excludes_back() {
        let pf = f(&[], &[]);
        assert!(
            pf.pass_file("a/.DS_Store"),
            "an empty exclude list excludes nothing but SELF"
        );
        assert!(pf.pass_file("a/Thumbs.db"));
        assert!(pf.pass_dir("proj/.git").0, ".git is a normal tree");
        assert!(pf.pass_file("proj/node_modules/x/y.js"));
        assert!(
            !pf.pass_file("x/.syncdash-root"),
            "SELF metadata always excluded"
        );
        assert!(
            !pf.pass_file("x/.syncdash.lock"),
            "…and no exclude list can let it back in"
        );
    }

    #[test]
    fn include_whitelist_traversal() {
        let pf = f(&["/Research/proj/models/"], &[]);
        assert!(pf.pass_file("Research/proj/models/a.mph"));
        assert!(!pf.pass_file("Research/proj/src/a.java"));
        // Intermediate dirs don't enter the table but must be descended into
        let (pass, child) = pf.pass_dir("Research");
        assert!(!pass && child);
        let (pass, child) = pf.pass_dir("Research/proj");
        assert!(!pass && child);
        assert!(pf.pass_dir("Research/proj/models").0);
        assert!(!pf.pass_dir("Financial").1);
    }

    #[test]
    fn wildcards_and_case() {
        let pf = f(&[], &["*/*.tmp", "*/CacheDir/"]);
        assert!(!pf.pass_file("a/b/x.TMP"));
        assert!(!pf.pass_file("z/cachedir/deep/file.bin"));
        assert!(pf.pass_file("z/cachedir2/file.bin"));
    }

    /// A normalization mismatch can hide a path on only one root and cause a mirror deletion.
    #[test]
    fn masks_match_across_nfc_and_nfd_spellings() {
        const NFC: &str = "Caf\u{00e9}";
        const NFD: &str = "Cafe\u{0301}";
        assert_ne!(NFC, NFD, "premise: the two spellings differ byte-wise");
        assert_ne!(
            NFC.to_uppercase(),
            NFD.to_uppercase(),
            "premise: uppercasing alone does not reconcile them"
        );

        let pf = PathFilter::build(&[], &[format!("*/{NFC}/")]);
        assert!(
            !pf.pass_file(&format!("photos/{NFC}/a.jpg")),
            "the NFC spelling must be excluded"
        );
        assert!(
            !pf.pass_file(&format!("photos/{NFD}/a.jpg")),
            "the NFD spelling macOS hands out must be excluded by the very same mask"
        );
        assert!(
            !pf.pass_dir(&format!("photos/{NFD}")).0,
            "and the directory itself"
        );

        let pf2 = PathFilter::build(&[], &[format!("*/{NFD}/")]);
        assert!(!pf2.pass_file(&format!("photos/{NFC}/a.jpg")));
    }

    #[test]
    fn question_mark_no_sep() {
        let pf = f(&[], &["*/v?/"]);
        assert!(!pf.pass_file("a/v1/x"));
        assert!(pf.pass_file("a/v12/x"));
    }

    #[test]
    fn bang_prefix_is_an_exception() {
        let pf = f(&[], &["*/*.log", "!*/important.log"]);
        assert!(!pf.pass_file("app/debug.log"));
        assert!(
            pf.pass_file("app/important.log"),
            "! must override the exclude"
        );
    }

    #[test]
    fn anchored_exception_keeps_directory_pruning() {
        // Anchored exceptions (leading /) don't affect pruning: excluded dirs are still not descended into
        let pf = f(&[], &["*/node_modules/", "!/keep/this.txt"]);
        assert!(
            !pf.pass_dir("proj/node_modules").1,
            "anchored ! must not disable pruning"
        );
        // An unanchored exception makes excluded dirs descendable again (cost traded for capability — the same trade-off gitignore makes)
        let pf2 = f(&[], &["*/node_modules/", "!*/keep.txt"]);
        assert!(
            pf2.pass_dir("proj/node_modules").1,
            "unanchored ! must allow descending"
        );
    }

    #[test]
    fn exception_survives_an_excluded_parent_dir() {
        let pf = f(&[], &["*/logs/", "!*/logs/audit.txt"]);
        assert!(!pf.pass_file("srv/logs/debug.txt"));
        assert!(
            pf.pass_file("srv/logs/audit.txt"),
            "! must beat an excluded parent dir"
        );
        assert!(
            pf.pass_dir("srv/logs").1,
            "must descend to reach the exception"
        );
    }

    #[test]
    fn deletable_list_and_temp_files() {
        let pf = PathFilter::build_full(&[], &[], &["*/node_modules/".to_string()]);
        assert!(pf.is_deletable("proj/node_modules/x/y.js"));
        assert!(!pf.is_deletable("proj/src/main.rs"));
        assert!(pf.is_deletable("proj/.syncdash.tmp.a.123"));
    }

    #[test]
    fn mount_marker_is_never_synced() {
        // If the marker gets synced across = an unmounted empty dir grows a marker too = the gate is defeated
        let pf = f(&[], &[]);
        assert!(!pf.pass_file(".syncdash-root"));
        assert!(!pf.pass_file("nested/.syncdash-root"));
    }

    #[test]
    fn mask_hits_matches_only_the_given_masks() {
        let m = |v: &[&str], p: &[&str]| {
            mask_hits(
                &v.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                &p.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(m(&[], &["a/b.txt"]), vec![false]);
        assert_eq!(
            m(&["*/*.log"], &["a/x.log", "x.log", "a/x.txt"]),
            vec![true, true, false]
        );
        assert_eq!(
            m(
                &["/a/logs/"],
                &["a/logs/x", "a/logs/deep/y", "b/logs/x", "a/log/x"]
            ),
            vec![true, true, false, false]
        );
        // The SELF tier must **not** be mixed in: the funnel only answers "did it hit the mask you typed"
        assert_eq!(
            m(&["*/*.log"], &["proj/.syncdash-root", "proj/.git/index"]),
            vec![false, false]
        );
        assert_eq!(
            m(&["*/CacheDir/"], &["z\\cachedir\\deep\\f.bin"]),
            vec![true]
        );
    }

    #[test]
    fn temp_files_never_enter_the_table() {
        let pf = f(&[], &[]);
        assert!(!pf.pass_file(".syncdash.tmp.report.pdf.4242"));
        assert!(!pf.pass_file("deep/dir/.syncdash.tmp.x.1"));
        assert!(pf.pass_file("deep/dir/x"));
    }
}
