//! Persistent configuration, recovery stores and scanner tables outlive individual runs. Scan and
//! Apply share hash and timestamp corrections.

pub(crate) mod atomic;
pub mod hashcache;
pub(crate) mod localid;
pub mod mtimefix;
pub(crate) mod scan_state;
pub mod settings;
pub mod trash;
pub mod version;
pub mod watch;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanCoverage {
    /// The walker completed without errors. State for absent paths in the scanner-provided domain
    /// may be removed; deliberately filtered paths can still be retained individually.
    Complete,
    /// The walker skipped entries because of errors, so absence proves nothing for this scan.
    /// New observations still update state and invalidate state that they directly contradict.
    Partial,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StateWriteStatus {
    Written,
    Unchanged,
    PreservedNewerVersion,
    Failed,
}
