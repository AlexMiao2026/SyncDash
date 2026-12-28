//! In-memory scopes keep the default recovery checks independent of SSH and user files.

use super::{execute, review, Pair, Side};
use crate::foundation::path::RootRelativePath;
use crate::fs::vfs::{memory::MemVfs, Vfs};
use crate::job::Job;
use crate::model::{
    digest::Blake3Digest,
    undo::{Change, Image, Inverse, Retained},
};
use std::sync::Arc;

fn file(bytes: &[u8], mtime_ms: i64) -> Image {
    Image::File {
        digest: Blake3Digest::hash_bytes(bytes),
        size: bytes.len() as u64,
        mtime_ms,
        mode: None,
    }
}

fn replacement() -> Change {
    Change {
        side: Side::Target,
        path: RootRelativePath::try_from("mix.wav").unwrap(),
        inverse: Inverse::Replace {
            published: file(b"after", 20),
            original: file(b"prior", 10),
            store: Retained::Trash { batch: 1 },
        },
    }
}

#[test]
fn same_metadata_edits_to_live_or_retained_bytes_block_undo() {
    let memory = Arc::new(MemVfs::new("undo-target"));
    let job = Job::default();
    let source: Arc<dyn Vfs> = Arc::new(MemVfs::new("undo-source"));
    let target: Arc<dyn Vfs> = memory.clone();
    let pair = Pair {
        job: &job,
        source: &source,
        target: &target,
    };
    let change = replacement();
    let original = ".syncdash/trash/1/mix.wav";
    memory.seed_bytes("mix.wav", b"after", 20);
    memory.seed_bytes(original, b"other", 10);
    assert!(review::inspect(pair, &change, false).is_err());
    memory.seed_bytes(original, b"prior", 10);
    assert!(!review::inspect(pair, &change, false).unwrap());
    memory.seed_bytes("mix.wav", b"edits", 20);
    assert!(review::inspect(pair, &change, false).is_err());
    assert!(execute::restore(pair, &[change], &|| Ok(())).is_err());
    assert!(super::content::matches(target.as_ref(), "mix.wav", &file(b"edits", 20)).unwrap());
}

#[test]
fn recovery_preserves_original_payload_and_is_idempotent_on_review() {
    let memory = Arc::new(MemVfs::new("restore-target"));
    let job = Job {
        fsync: false,
        ..Job::default()
    };
    let source: Arc<dyn Vfs> = Arc::new(MemVfs::new("restore-source"));
    let target: Arc<dyn Vfs> = memory.clone();
    let pair = Pair {
        job: &job,
        source: &source,
        target: &target,
    };
    let change = replacement();
    memory.seed_bytes("mix.wav", b"after", 20);
    memory.seed_bytes(".syncdash/trash/1/mix.wav", b"prior", 10);
    execute::restore(pair, std::slice::from_ref(&change), &|| Ok(())).unwrap();
    assert!(review::inspect(pair, &change, false).unwrap());
    assert!(super::content::matches(
        target.as_ref(),
        ".syncdash/trash/1/mix.wav",
        &file(b"prior", 10)
    )
    .unwrap());
    assert!(source.stat("mix.wav").unwrap().is_none());
}
