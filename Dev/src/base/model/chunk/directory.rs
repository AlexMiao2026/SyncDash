//! A directory index page is a hint until the host has re-read every named file.
//! Only matching pages can omit their per-file response.
use crate::foundation::path::{RootRelativeDir, RootRelativePath};
use crate::model::digest::Blake3Digest;
use serde::{Deserialize, Serialize};

pub const MAX_REQUEST: u64 = 4 * 1024 * 1024;
pub const MAX_FILES: usize = 32768;
/// Bound how much host I/O a disconnect can force a single request to repeat.
pub const MAX_BATCH_BYTES: u64 = 256 * 1024 * 1024;
pub const PAGE_FILES: usize = 128;
pub const PAGE_BYTES: u64 = 16 * 1024 * 1024;

/// Recheck every listed directory independently of SFTP. A fully indexed
/// small directory needs just the name-set proof and ordered stat pairs.
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Listing {
    pub path: RootRelativeDir,
    pub names: Blake3Digest,
    pub count: u64,
    pub stamps: Vec<(u64, i64)>,
}

impl Listing {
    pub fn fingerprint(names: &[&str]) -> Blake3Digest {
        let mut state = blake3::Hasher::new();
        state.update(b"syncdash-listed-names-v1");
        for name in names {
            state.update(&(name.len() as u64).to_le_bytes());
            state.update(name.as_bytes());
        }
        Blake3Digest::from_hash(state.finalize())
    }
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub path: RootRelativePath,
    pub size: u64,
    pub modified_secs: i64,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub files: Vec<Member>,
    pub prior: Option<Blake3Digest>,
}

pub enum Reply {
    Listing(Blake3Digest),
    Unchanged,
    Changed(Vec<Blake3Digest>),
}

impl Page {
    pub fn digest(&self, hashes: &[Blake3Digest]) -> Blake3Digest {
        let mut fingerprint = blake3::Hasher::new();
        fingerprint.update(b"syncdash-directory-v1");
        for (member, digest) in self.files.iter().zip(hashes) {
            let path = member.path.as_str().as_bytes();
            fingerprint.update(&(path.len() as u64).to_le_bytes());
            fingerprint.update(path);
            fingerprint.update(&member.size.to_le_bytes());
            fingerprint.update(&member.modified_secs.to_le_bytes());
            fingerprint.update(digest.as_str().as_bytes());
        }
        Blake3Digest::from_hash(fingerprint.finalize())
    }
}
