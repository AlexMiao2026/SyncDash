//! Matching NFC and NFD names by raw bytes would make every mirror delete and resend the same
//! file. Keep both non-ASCII spellings.

use std::sync::Arc;

use super::*;
use crate::fs::vfs::local::LocalVfs;
use crate::fs::vfs::memory::MemVfs;
use crate::fs::vfs::{Vfs, WriteHint};

const NFC_NAME: &str = "unicode/caf\u{00e9}.txt";
const NFD_NAME: &str = "unicode/cafe\u{0301}.txt";

const PAYLOAD_SEED: u64 = 77;
const PAYLOAD_SIZE: usize = 2_048;
const STAMP: i64 = 1_767_225_600_000;

/// Write through `Vfs` so the shell cannot alter the spelling.
fn place(root: &Arc<dyn Vfs>, name: &str) {
    let payload = crate::fs::vfs::memory::filler(PAYLOAD_SEED, PAYLOAD_SIZE);
    root.mkdir_all("unicode").unwrap();
    let hint = WriteHint {
        mtime_ms: Some(STAMP),
        mode: None,
    };
    let mut w = root.open_write(name, &hint).unwrap();
    w.write(&payload).unwrap();
    w.seal(false).unwrap();
    w.commit().unwrap();
    let _ = root.set_mtime(name, STAMP);
}

#[test]
fn the_same_name_in_nfc_and_nfd_is_one_file() {
    let sv: Arc<dyn Vfs> = Arc::new(MemVfs::new("uni-src"));
    let tv: Arc<dyn Vfs> = Arc::new(MemVfs::new("uni-tgt"));
    place(&sv, NFC_NAME);
    place(&tv, NFD_NAME);

    let (_, ctx) = watched();
    let out = crate::run::local::compare_resolved(&bare_job(), &sv, &tv, &ctx).expect("compare");
    assert!(
        out.plan.ops.is_empty(),
        "the same name spelled two ways is one file — any op here is a re-transfer that would \
         repeat on every run: {:?}",
        out.plan.ops
    );
}

/// Exercise real APFS decomposition across an NTFS-to-APFS SFTP pair.
#[test]
#[ignore = "needs a live SFTP server in SYNCDASH_E2E_SFTP_URL"]
fn nfc_and_nfd_agree_across_a_real_windows_mac_pair() {
    let base_url = std::env::var("SYNCDASH_E2E_SFTP_URL")
        .expect("set SYNCDASH_E2E_SFTP_URL to ssh://alias/scratch or sftp://user@host/scratch");
    let base = lanes::live_base("sftp", &base_url);
    let (name, tv) = lanes::fresh_child(&base, &base_url);

    let local = std::env::temp_dir().join(format!("syncdash-uni-{name}"));
    std::fs::create_dir(&local).unwrap();
    let sv: Arc<dyn Vfs> = Arc::new(LocalVfs::open(local.clone()).unwrap());

    place(&sv, NFC_NAME);
    place(&tv, NFD_NAME);

    let (_, ctx) = watched();
    let out = crate::run::local::compare_resolved(&bare_job(), &sv, &tv, &ctx).expect("compare");
    let ops = out.plan.ops.clone();

    crate::fs::vfs::conformance::remove_tree(&base, &name).unwrap();
    drop(sv);
    std::fs::remove_dir_all(&local).unwrap();

    assert!(
        ops.is_empty(),
        "NTFS wrote NFC, APFS holds NFD, and they are the same file — {ops:?}"
    );
}
