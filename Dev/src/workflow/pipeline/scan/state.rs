//! Both scan lanes share timestamp correction, digest reuse and out-of-filter retention rules.
//! `store` owns persistence and reconciliation. Local scans bind by `LocalScanStateIdentity`,
//! generic scans by key.

use std::collections::HashSet;

use crate::foundation::path::RootRelativePath;
use crate::model::digest::Blake3Digest;
use crate::model::table::FileIdentityObservation;
use crate::store::hashcache::HashCache;
use crate::store::mtimefix::MtimeCorrections;

use super::digest::SAMPLE_MIN;
use super::ScanOptions;

/// Apply a correction only while the raw mtime matches. Track matches to disallow digest reuse and
/// retire stale corrections on observed paths.
pub(super) fn resolve_mtime(
    corrections: &MtimeCorrections,
    matched: &mut HashSet<String>,
    relative: &str,
    raw_mtime_ms: i64,
) -> i64 {
    match corrections.get(relative) {
        Some(correction) if correction.ondisk_ms == raw_mtime_ms => {
            matched.insert(relative.to_owned());
            correction.intended_ms
        }
        _ => raw_mtime_ms,
    }
}

/// A replacement can preserve the raw timestamp and reproduce a corrected cache key, so reject
/// corrected paths. Match the actual tier after range negotiation or three 256 KiB samples could
/// be labeled a full digest.
pub(super) fn reusable_cached_digest(
    cache: &HashCache,
    matched_mtime_fixes: &HashSet<String>,
    options: &ScanOptions,
    sampled: bool,
    relative: &str,
    size: u64,
    mtime_ms: i64,
) -> Option<Blake3Digest> {
    if !options.hash || !options.use_cache || matched_mtime_fixes.contains(relative) {
        return None;
    }
    let cached = cache.get(relative)?;
    let wants_sampled = sampled && size >= SAMPLE_MIN;
    let cached_is_sampled = matches!(
        cached.identity,
        FileIdentityObservation::SampledBlake3 { .. }
    );
    (cached.size == size && cached.mtime_ms == mtime_ms && cached_is_sampled == wants_sampled)
        .then(|| cached.identity.digest().cloned())
        .flatten()
}

/// Complete scans retain excluded rows so wider filters can reuse them. Partial scans cannot
/// distinguish deletions from omissions, so storage already keeps unseen rows.
pub(super) fn retain_absent(
    cache: &HashCache,
    corrections: &MtimeCorrections,
    coverage: crate::store::ScanCoverage,
    filter: &crate::pipeline::filter::PathFilter,
) -> HashSet<String> {
    if coverage != crate::store::ScanCoverage::Complete {
        return HashSet::new();
    }
    cache
        .keys()
        .map(RootRelativePath::as_str)
        .chain(corrections.keys().map(String::as_str))
        .filter(|path| !filter.pass_file(path))
        .map(str::to_owned)
        .collect()
}
