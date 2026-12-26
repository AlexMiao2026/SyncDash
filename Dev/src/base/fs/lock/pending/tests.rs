//! Reconnect with a fresh guard and a persisted release, without a real network.

use super::*;
use crate::foundation::names::LOCK_NAME;
use crate::fs::lock::artifact::{
    claim_name, heartbeat_name, release_name, LockRelease, LOCK_PROTOCOL,
};
use crate::fs::lock::record_store::{publish_record, read_record};
use crate::fs::lock::RootLock;
use crate::fs::vfs::memory::MemVfs;

fn store() -> PendingReleases {
    let id = crate::fs::vfs::random_name_token().unwrap();
    PendingReleases(std::env::temp_dir().join(format!("syncdash-release-{id}")))
}

fn disconnected(store: &PendingReleases) -> (Arc<dyn Vfs>, LockAnchor, LockClaim) {
    let root: Arc<dyn Vfs> = Arc::new(MemVfs::new("disconnected"));
    let mut guard = RootLock::acquire(&root, Some(PendingReleases(store.0.clone()))).unwrap();
    // Lose sight of the ledger during finish, then restore the same server state.
    root.remove_file(LOCK_NAME).unwrap();
    let error = guard.finish().unwrap_err();
    assert!(error.to_string().contains("Pending SFTP release saved"));
    publish_record(&root, LOCK_NAME, &guard.anchor).unwrap();
    (root, guard.anchor.clone(), guard.claim.clone())
}

#[test]
fn retry_completes_exact_claim_once_and_preserves_contender_exclusion() {
    let store = store();
    let (root, _, old) = disconnected(&store);
    let acquire = || RootLock::acquire(&root, Some(PendingReleases(store.0.clone())));
    assert_eq!(
        RootLock::acquire_vfs(&root).err().unwrap().kind(),
        io::ErrorKind::WouldBlock
    );
    let second = acquire().unwrap();
    assert_eq!(second.claim.generation, old.generation + 1);
    assert_eq!(acquire().err().unwrap().kind(), io::ErrorKind::WouldBlock);
    drop(second);
    std::fs::remove_dir(store.0).unwrap();
}

#[test]
fn different_root_or_replacement_owner_cannot_consume_an_old_release() {
    let store = store();
    let (root, anchor, old) = disconnected(&store);
    let other: Arc<dyn Vfs> = Arc::new(MemVfs::new("different-root"));
    assert!(!store.complete(&other, &anchor, &old, false).unwrap());
    let path = claim_name(&old.ledger_id, old.generation);
    let heartbeat = heartbeat_name(&old.ledger_id, old.generation, &old.owner_id);
    root.remove_file(&heartbeat).unwrap();
    root.remove_file(&path).unwrap();
    let replacement = LockClaim {
        owner_id: crate::fs::vfs::random_name_token().unwrap(),
        ..old.clone()
    };
    publish_record(&root, &path, &replacement).unwrap();
    let error = RootLock::acquire(&root, Some(PendingReleases(store.0.clone())))
        .err()
        .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert!(store.complete(&root, &anchor, &old, false).is_err());
    assert!(
        !crate::fs::lock::ledger::inspect_ledger(&root, &anchor)
            .unwrap()
            .latest_released
    );
    let (name, _) = PendingReleases::key(&root, &old).unwrap();
    std::fs::remove_file(store.0.join(name.as_str())).unwrap();
    std::fs::remove_dir(store.0).unwrap();
}

#[test]
fn acknowledged_release_with_different_timestamp_is_never_replaced() {
    let store = store();
    let (root, _, old) = disconnected(&store);
    let path = release_name(&old.ledger_id, old.generation, &old.owner_id);
    let original = LockRelease {
        protocol: LOCK_PROTOCOL,
        ledger_id: old.ledger_id.clone(),
        generation: old.generation,
        owner_id: old.owner_id.clone(),
        released_ms: 10,
    };
    publish_record(&root, &path, &original).unwrap();
    release_claim(&root, &old).unwrap();
    let guard = RootLock::acquire(&root, Some(PendingReleases(store.0.clone()))).unwrap();
    assert_eq!(guard.claim.generation, old.generation + 1);
    assert_eq!(
        read_record::<LockRelease>(&root, &path).unwrap(),
        Some(original)
    );
    std::fs::remove_dir(store.0).unwrap();
}

#[test]
fn corrupt_or_incomplete_receipt_does_not_unlock_a_root() {
    let store = store();
    let (root, anchor, old) = disconnected(&store);
    let (name, _) = PendingReleases::key(&root, &old).unwrap();
    let path = store.0.join(name.as_str());
    for malformed in [&b"short"[..], &[0u8; 34]] {
        std::fs::write(&path, malformed).unwrap();
        assert!(store.complete(&root, &anchor, &old, false).is_err());
        assert_eq!(
            RootLock::acquire_vfs(&root).err().unwrap().kind(),
            io::ErrorKind::WouldBlock
        );
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(store.0).unwrap();
}

#[test]
fn oversized_or_invalid_cleanup_lists_never_prevent_owner_recovery() {
    for name in ["unrelated.txt".into(), "a".repeat(MAX_RECEIPT as usize)] {
        assert_eq!(encode_stages(&[name]).unwrap(), b"[]");
    }
    let name = format!(".syncdash.tmp.user-file.{}", "b".repeat(32));
    let list = encode_stages(std::slice::from_ref(&name)).unwrap();
    assert_eq!(stage_names(&list).unwrap()[0].as_str(), name);
}

#[test]
fn cleanup_is_limited_to_private_staging_names_under_real_directories() {
    let token = "a".repeat(32);
    let name = format!(".syncdash.tmp.payload.bin.{token}");
    for bad in [
        "payload.bin",
        ".syncdash.lock",
        ".syncdash.tmp.short",
        &format!("../{name}"),
    ] {
        assert!(stage_names(&serde_json::to_vec(&[bad]).unwrap()).is_err());
    }
    let root = MemVfs::new("staging");
    let rel = format!("folder/{name}");
    let paths = stage_names(&serde_json::to_vec(&[&rel]).unwrap()).unwrap();
    root.seed_bytes(&rel, b"partial", 1);
    root.seed_bytes("folder/payload.bin", b"original", 1);
    remove_stage(&root, &paths[0]).unwrap();
    assert!(root.stat(&rel).unwrap().is_none());
    assert!(root.stat("folder/payload.bin").unwrap().is_some());
    let links = MemVfs::new("links");
    links.make_symlink("folder", "elsewhere").unwrap();
    assert!(remove_stage(&links, &paths[0]).is_err());
}
