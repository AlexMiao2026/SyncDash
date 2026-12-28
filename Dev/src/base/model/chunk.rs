//! Wire vocabulary for FastCDC packages and the read-only SSH block protocol.

use serde::{Deserialize, Serialize};

use crate::foundation::path::RootRelativePath;

pub mod directory;

pub const DELTA_MIN_SIZE: u64 = 4 * 1024 * 1024;

/// A bounded index costs 8 KiB per GiB. Larger files still support streaming proofs.
pub const SSH_BLOCK_SIZE: u64 = 4 * 1024 * 1024;
pub const SSH_INDEX_LIMIT: u64 = (1 << 20) * SSH_BLOCK_SIZE;
/// Feature agreement for paired clients. Changing a required wire contract
/// needs a new descriptor even when old SFTP-only servers still work.
pub const SSH_HELPER_FEATURES: &[u8] = b"syncdash:blocks1,scan1,watch1";
pub const SSH_PROOF_MAGIC: &[u8; 8] = b"SDBLK001";
pub const SSH_REQUEST_LIMIT: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BlockRequest {
    #[serde(rename = "scan_v1")]
    Scan {
        root: String,
        listings: Vec<directory::Listing>,
        pages: Vec<directory::Page>,
    },
    #[serde(rename = "watch_v1")]
    Watch {
        root: String,
    },
    #[serde(rename = "capabilities_v1")]
    Capabilities {
        root: String,
    },
    Probe {
        root: String,
    },
    File {
        root: String,
        rel: RootRelativePath,
        size: u64,
        index: bool,
    },
}

pub struct FileProof {
    pub full: super::digest::Blake3Digest,
    pub sample: super::digest::Blake3Digest,
    pub blocks: Vec<blake3::Hash>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct ChunkInfo {
    pub off: u64,
    pub len: u32,
    pub hash: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct FileChunks {
    pub rel: RootRelativePath,
    pub size: u64,
    /// blake3 of the whole file
    pub hash: String,
    pub chunks: Vec<ChunkInfo>,
}

/// Delta reassembly source: `base` reads the receiver's existing file and `blob` reads the
/// transferred delta blob. Keeping this vocabulary in `model` prevents a dependency cycle between
/// package apply and version storage.
#[derive(Serialize, Deserialize, Clone)]
pub struct RecipeStep {
    pub s: String,
    pub off: u64,
    pub len: u32,
}
