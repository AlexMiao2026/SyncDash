//! Both shells size the pool, load settings and install a progress sink before using the core.
//! Keep its guard alive for the process lifetime. `let _ = install(...)` drops it immediately.

use std::sync::Arc;

use crate::obs::progress::{ProgressSink, SinkGuard};
use crate::store::settings::AppSettings;

/// What `init` hands back. **Hold it for the life of the process**: dropping it uninstalls the
/// progress sink, after which the library's diagnostics go nowhere.
pub struct Session {
    pub settings: AppSettings,
    _sink: Option<SinkGuard>,
}

/// Choose the sink after loading settings. The CLI honors `mirror_stderr` and the desktop uses the
/// resolved log directory.
pub fn init(sink_for: impl FnOnce(&AppSettings) -> Option<Arc<dyn ProgressSink>>) -> Session {
    init_worker_pool();
    let (settings, diagnostic) = crate::store::settings::load_with_diagnostic();
    let guard = sink_for(&settings).map(crate::obs::progress::install);
    if let Some(message) = diagnostic {
        crate::obs::logging::emit(crate::model::event::LogLevel::Warn, "settings", message);
    }
    Session {
        settings,
        _sink: guard,
    }
}

/// Initialize the global Rayon pool once. Lower worker priority lets foreground programs preempt
/// hashing. `SYNCDASH_SCAN_THREADS=N` caps the worker count.
pub fn init_worker_pool() {
    let mut b = rayon::ThreadPoolBuilder::new().thread_name(|i| format!("sd-hash-{i}"));
    if let Some(threads) = crate::foundation::thread::configured_worker_limit() {
        b = b.num_threads(threads);
    }
    // Repeated startup can find the process-wide pool already installed.
    let _ = b
        .start_handler(|_| crate::foundation::thread::lower_priority())
        .build_global();
}
