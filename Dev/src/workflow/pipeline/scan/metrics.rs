//! Measurements shared by the local and VFS walkers.

#[derive(Default)]
pub(crate) struct ScanMetrics {
    pub cache_load_ms: u64,
    pub mtime_load_ms: u64,
    pub walk_ms: u64,
    pub hash_ms: u64,
    pub finalize_ms: u64,
    pub state_write_ms: u64,
    pub state_failures: u64,
    pub files: u64,
    pub cache_hits: u64,
    pub directory_pages: u64,
    pub matched_pages: u64,
    pub checked_directories: u64,
    pub reused_directories: u64,
    pub read_bytes: u64,
    pub workers: usize,
}

impl ScanMetrics {
    pub fn emit(&self, ctx: &crate::obs::progress::RunCtx, side: &str, lane: &str) {
        ctx.log(
            crate::model::event::LogLevel::Info,
            "scan",
            format!(
                "scan metrics: side={side} lane={lane} files={} cache_hits={} read_bytes={} workers={} cache_load_ms={} mtime_load_ms={} walk_ms={} hash_ms={} finalize_ms={} state_write_ms={} state_failures={} directory_pages={} matched_pages={} checked_directories={} reused_directories={}",
                self.files,
                self.cache_hits,
                self.read_bytes,
                self.workers,
                self.cache_load_ms,
                self.mtime_load_ms,
                self.walk_ms,
                self.hash_ms,
                self.finalize_ms,
                self.state_write_ms,
                self.state_failures,
                self.directory_pages,
                self.matched_pages,
                self.checked_directories,
                self.reused_directories,
            ),
        );
    }
}
