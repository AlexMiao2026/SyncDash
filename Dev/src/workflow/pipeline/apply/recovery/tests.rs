use super::*;
use crate::fs::vfs::{local::LocalVfs, random_name_token};

fn with_store(test: impl FnOnce(&LocalRoot, &LocalVfs)) {
    let base = std::env::temp_dir().join(format!(
        "syncdash-inventory-{}",
        random_name_token().unwrap()
    ));
    let receipts = base.join("receipts");
    let files = base.join("files");
    std::fs::create_dir_all(&files).unwrap();
    test(
        &LocalRoot::create(receipts.clone()).unwrap(),
        &LocalVfs::open(files.clone()).unwrap(),
    );
    std::fs::remove_dir(files).unwrap();
    std::fs::remove_dir(receipts).unwrap();
    std::fs::remove_dir(base).unwrap();
}

fn signed(key: &blake3::Hash, record: &Record) -> Vec<u8> {
    let body = serde_json::to_vec(record).unwrap();
    let tag = blake3::keyed_hash(key.as_bytes(), &body);
    [tag.as_bytes().as_slice(), &body].concat()
}

#[test]
fn inspection_binds_the_pair_and_reports_the_actual_length_without_adopting() {
    with_store(|root, local| {
        let mut writer = local.open_write("item.bin", &Default::default()).unwrap();
        writer.write(b"payload").unwrap();
        let stage = writer.partial_stage().unwrap();
        writer.seal(false).unwrap();
        let key = slot_key(local, "a", local, "b", &Side::Target, "item.bin").unwrap();
        let receipt = root.display_path().join(format!("transfer-{key}"));
        let mut record = Record {
            version: 2,
            binding: [1; 32],
            stage,
            confirmed: 3,
            digest: *blake3::hash(b"pay").as_bytes(),
            description: Some(Description {
                job: Some("recording".into()),
                job_id: Some("saved-id".into()),
                target_index: Some(1),
                destination: "display label only".into(),
                path: RootRelativePath::try_from("item.bin").unwrap(),
                side: Side::Target,
                size: 8,
                local: true,
            }),
        };
        let data = signed(&key, &record);
        std::fs::write(&receipt, &data).unwrap();
        let probe = Probe {
            source: local,
            target: local,
            left: "a".into(),
            right: "b".into(),
        };
        let local_only = page(root, 0, None).unwrap();
        assert_eq!(local_only.total, 1);
        assert_eq!(local_only.items[0].staged_bytes, None);
        assert_eq!(local_only.items[0].confirmed, Some(3));
        let checked = page(root, 0, Some(&probe)).unwrap().items.pop().unwrap();
        assert_eq!(checked.status, RecoveryStatus::Checkpoint);
        assert_eq!(checked.job_id.as_deref(), Some("saved-id"));
        assert_eq!(checked.target_index, Some(1));
        assert_eq!(checked.staged_bytes, Some(7));
        assert_eq!(checked.note, None);
        assert_eq!(std::fs::read(&receipt).unwrap(), data);
        let wrong = Probe {
            right: "c".into(),
            left: probe.left.clone(),
            ..probe
        };
        let skipped = page(root, 0, Some(&wrong)).unwrap().items.pop().unwrap();
        assert_eq!(skipped.staged_bytes, None);
        assert!(skipped.note.unwrap().contains("Different"));
        assert_eq!(writer.staged_len().unwrap(), 7);
        drop(writer);
        let missing = page(root, 0, Some(&probe)).unwrap().items.pop().unwrap();
        assert!(missing.note.unwrap().contains("missing"));
        record.confirmed = 9;
        std::fs::write(&receipt, signed(&key, &record)).unwrap();
        assert_eq!(
            page(root, 0, None).unwrap().items[0].status,
            RecoveryStatus::Unreadable
        );
        record.confirmed = 3;
        record.version = 1;
        record.description = None;
        std::fs::write(&receipt, signed(&key, &record)).unwrap();
        assert_eq!(
            page(root, 0, None).unwrap().items[0].status,
            RecoveryStatus::Legacy
        );
        let rejected = root
            .display_path()
            .join(format!("rejected-{key}-{}", random_name_token().unwrap()));
        std::fs::write(&rejected, &data).unwrap();
        assert_eq!(
            page(root, 0, None).unwrap().items[1].status,
            RecoveryStatus::Rejected
        );
        std::fs::remove_file(rejected).unwrap();
        std::fs::remove_file(receipt).unwrap();
    });
}

#[test]
fn unreadable_receipts_are_bounded_and_never_pruned_by_browsing() {
    with_store(|root, _| {
        let file = |n: usize| root.display_path().join(format!("transfer-{n:064x}"));
        for n in 0..=PAGE {
            std::fs::write(file(n), b"not a receipt").unwrap();
        }
        let a = page(root, 0, None).unwrap();
        let b = page(root, PAGE, None).unwrap();
        assert_eq!(a.total, PAGE + 1);
        assert_eq!(a.items.len(), PAGE);
        assert_eq!(b.items.len(), 1);
        assert!(a
            .items
            .iter()
            .all(|i| i.status == RecoveryStatus::Unreadable && i.receipt != b.items[0].receipt));
        assert!(page(root, usize::MAX, None).unwrap().items.is_empty());
        for n in 0..=PAGE {
            assert_eq!(std::fs::read(file(n)).unwrap(), b"not a receipt");
            std::fs::remove_file(file(n)).unwrap();
        }
    });
}

#[test]
fn only_fully_confirmed_rejected_stages_without_a_live_slot_are_candidates() {
    with_store(|root, local| {
        let mut writer = local.open_write("media.bin", &Default::default()).unwrap();
        writer.write(b"chunk").unwrap();
        let stage = writer.partial_stage().unwrap();
        writer.seal(false).unwrap();
        let key = slot_key(local, "a", local, "b", &Side::Source, "media.bin").unwrap();
        let probe = Probe {
            source: local,
            target: local,
            left: "a".into(),
            right: "b".into(),
        };
        let rejected = root
            .display_path()
            .join(format!("rejected-{key}-{}", random_name_token().unwrap()));
        let active = root.display_path().join(format!("transfer-{key}"));
        let mut record = Record {
            version: 2,
            binding: [2; 32],
            stage,
            confirmed: 3,
            digest: *blake3::hash(b"chu").as_bytes(),
            description: Some(Description {
                job: None,
                job_id: Some("owner".into()),
                target_index: Some(0),
                destination: "display".into(),
                path: RootRelativePath::try_from("media.bin").unwrap(),
                side: Side::Source,
                local: true,
                size: 16,
            }),
        };
        let candidates = |job| abandoned::read(root, &probe, job).unwrap();
        std::fs::write(&rejected, signed(&key, &record)).unwrap();
        assert!(candidates("owner").is_empty());
        record.confirmed = 5;
        record.digest = *blake3::hash(b"chunk").as_bytes();
        std::fs::write(&rejected, signed(&key, &record)).unwrap();
        assert_eq!(candidates("owner").len(), 1);
        assert!(candidates("another").is_empty());
        std::fs::write(&active, signed(&key, &record)).unwrap();
        assert!(candidates("owner").is_empty());
        std::fs::remove_file(active).unwrap();
        std::fs::remove_file(rejected).unwrap();
        drop(writer);
    });
}
