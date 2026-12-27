//! Exercise receipt replacement and retirement with native filesystem handles.

use super::*;
use crate::fs::vfs::{local::LocalVfs, random_name_token};

fn with_store(test: impl FnOnce(&LocalRoot, &LocalVfs)) {
    let dir = std::env::temp_dir().join(format!(
        "syncdash-checkpoint-{}",
        random_name_token().unwrap()
    ));
    let recovery = dir.join("records");
    let files = dir.join("files");
    std::fs::create_dir_all(&files).unwrap();
    test(
        &LocalRoot::create(recovery.clone()).unwrap(),
        &LocalVfs::open(files.clone()).unwrap(),
    );
    std::fs::remove_dir(files).unwrap();
    std::fs::remove_dir(recovery).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

fn slot(root: &LocalRoot, binding: u8) -> Slot {
    Slot {
        root: root.clone(),
        name: RootRelativePath::new("transfer-test").unwrap(),
        key: [1; 32],
        binding: [binding; 32],
        description: None,
    }
}

#[test]
fn checkpoint_progress_is_atomic_bounded_and_recoverable_after_reopening() {
    with_store(|root, local| {
        let writer = local.open_write("item.bin", &Default::default()).unwrap();
        let mut checkpoint =
            Checkpoint::create(slot(root, 2), writer.partial_stage().unwrap()).unwrap();
        let mut hash = blake3::Hasher::new();
        hash.update(b"prefix");
        checkpoint = checkpoint.progress(6, &hash).unwrap();
        let store = slot(root, 2);
        let (first, handle) = store.load().unwrap().unwrap();
        assert_eq!(first.confirmed, 6);
        assert_eq!(first.digest, *hash.finalize().as_bytes());
        drop(handle);
        hash.update(&vec![3; CHECKPOINT_INTERVAL as usize]);
        checkpoint = checkpoint.progress(6 + CHECKPOINT_INTERVAL, &hash).unwrap();
        drop(checkpoint);
        let (saved, handle) = store.load().unwrap().unwrap();
        assert_eq!(saved.confirmed, 6 + CHECKPOINT_INTERVAL);
        assert_eq!(saved.digest, *hash.finalize().as_bytes());
        assert!(handle.metadata().unwrap().len() < MAX_RECEIPT);
        Checkpoint::adopt(store, saved, handle).retire().unwrap();
        assert!(slot(root, 2).load().unwrap().is_none());
    });
}

#[test]
fn mismatched_or_corrupt_receipts_cannot_be_used_or_permanently_block_a_copy() {
    with_store(|root, local| {
        let writer = local.open_write("item.bin", &Default::default()).unwrap();
        let create = || Checkpoint::create(slot(root, 2), writer.partial_stage().unwrap()).unwrap();
        drop(create());
        assert!(slot(root, 3).load().is_err());
        let store = slot(root, 2);
        assert!(store.load().unwrap().is_none());
        let rejected = std::fs::read_dir(root.display_path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert!(rejected
            .file_name()
            .to_string_lossy()
            .starts_with("rejected-"));
        std::fs::remove_file(rejected.path()).unwrap();
        for bytes in [vec![0; 8], vec![7; 80], vec![0; MAX_RECEIPT as usize + 1]] {
            drop(create());
            std::fs::write(root.display_path().join(store.name.as_str()), &bytes).unwrap();
            assert!(store.load().is_err());
            assert!(store.load().unwrap().is_none());
            let entries: Vec<_> = std::fs::read_dir(root.display_path())
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(entries.len(), 1);
            assert!(entries[0]
                .file_name()
                .to_string_lossy()
                .starts_with("rejected-"));
            assert_eq!(std::fs::read(entries[0].path()).unwrap(), bytes);
            std::fs::remove_file(entries[0].path()).unwrap();
        }
        create().retire().unwrap();
    });
}
