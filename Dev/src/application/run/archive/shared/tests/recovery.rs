//! A client can lose the reply to the first publish, even after a successful rename.
use super::*;
use crate::fs::vfs::error::VfsErrorKind;

fn interrupted() -> Hosts {
    let hosts = Hosts::new();
    hosts.initial();
    hosts.a.seed_bytes("new", b"both", 19);
    hosts.b.seed_bytes("new", b"both", 19);
    hosts.b.set_noreplace_post_publish_error(|path| {
        (path.starts_with(".syncdash/shared-v1-") && path.ends_with(".jsonl"))
            .then_some(VfsErrorKind::Transient)
    });
    let plan = hosts.compare(0).unwrap();
    hosts.apply(0, &plan, 1);
    hosts.b.set_noreplace_post_publish_error(|_| None);
    hosts
}

#[test]
fn a_reversed_apply_repairs_the_single_proven_tip_before_file_changes() {
    let hosts = interrupted();
    let (source, target) = hosts.roots(1);
    let pair = Pair {
        job: &hosts.jobs[1],
        source: &source,
        target: &target,
    };
    let view = pair.observe().unwrap();
    let dir = view.directory.unwrap();
    let tip = format!("{}/{}", dir.path, dir.head().unwrap());
    let report = pair.storage(2).unwrap();
    assert_eq!(report.repair_side, Some(Side::Target));
    assert_eq!(report.eligible, 0);
    assert!(timeline::page(pair, 0, None).unwrap().repair_needed);
    hosts.b.seed_bytes("later", b"new file", 20);
    let plan = hosts.compare(1).unwrap();
    assert!(plan
        .header
        .shared_history
        .as_ref()
        .unwrap()
        .repair
        .is_some());
    assert!(target.stat(&tip).unwrap().is_none());
    hosts.apply(1, &plan, 0);
    assert!(target.stat(&tip).unwrap().is_some());
    assert!(target.stat("later").unwrap().is_some());
    assert!(pair.maintain(2, &report.approval.unwrap()).is_err());
    assert!(hosts.compare(0).unwrap().ops.is_empty());
}

#[test]
fn a_changed_preparation_record_blocks_repair_and_every_file_change() {
    let hosts = interrupted();
    hosts.b.seed_bytes("later", b"must not land", 100);
    let (source, target) = hosts.roots(0);
    let pair = Pair {
        job: &hosts.jobs[0],
        source: &source,
        target: &target,
    };
    let dir = pair.observe().unwrap().directory.unwrap();
    let plan = hosts.compare(0).unwrap();
    let approval = pair.storage(2).unwrap().approval.unwrap();
    let witness = format!(
        "{}/{}",
        dir.path.replacen("shared-v1-", "prepare-v1-", 1),
        dir.head().unwrap()
    );
    hosts.a.seed_bytes(&witness, b"{}", 33);
    assert!(hosts.compare(0).is_err());
    assert!(pair.maintain(2, &approval).is_err());
    hosts.apply(0, &plan, 1);
    assert!(source.stat("later").unwrap().is_none());
    hosts.b.seed_bytes(&witness, b"{}", 33);
    assert!(hosts.compare(1).is_err());
}

#[test]
fn maintenance_can_repair_only_metadata_with_no_file_changes() {
    let hosts = interrupted();
    hosts.b.seed_bytes("later", b"not approved", 23);
    let (source, target) = hosts.roots(0);
    let pair = Pair {
        job: &hosts.jobs[0],
        source: &source,
        target: &target,
    };
    let approval = pair.storage(2).unwrap().approval.unwrap();
    assert!(pair.maintain(3, &approval).is_err());
    pair.maintain(2, &approval).unwrap();
    assert!(pair.storage(2).unwrap().repair_side.is_none());
    assert!(source.stat("later").unwrap().is_none());
    assert_eq!(hosts.compare(1).unwrap().ops.len(), 1);
}

fn versions() -> Hosts {
    let hosts = Hosts::new();
    hosts.initial();
    for version in 1..=4 {
        hosts
            .b
            .seed_bytes("one", &[version], 20 + i64::from(version));
        let plan = hosts.compare(1).unwrap();
        hosts.apply(1, &plan, 0);
    }
    hosts
}

#[test]
fn compaction_preserves_offline_pins_and_rejects_stale_previews() {
    let hosts = versions();
    let (source, target) = hosts.roots(1);
    let pair = Pair {
        job: &hosts.jobs[1],
        source: &source,
        target: &target,
    };
    let old = timeline::page(pair, 0, None).unwrap();
    assert_eq!(old.total, 5);
    assert!(pair.storage(1).is_err());
    let report = pair.storage(2).unwrap();
    assert_eq!(report.eligible, 3);
    assert!(report.reclaimable_bytes > 0);
    let approval = report.approval.unwrap();
    assert!(pair.maintain(3, &approval).is_err());
    pair.maintain(2, &approval).unwrap();
    assert!(pair.maintain(2, &approval).is_err());
    assert!(timeline::page(pair, 0, old.head.as_deref()).is_err());
    let page = timeline::page(pair, 0, None).unwrap();
    assert_eq!((page.compacted, page.total), (3, 2));
    assert_eq!(pair.storage(2).unwrap().reclaimable_bytes, 0);
    assert!(hosts.compare(0).unwrap().ops.is_empty());
    hosts.a.remove_file("one").unwrap();
    let plan = hosts.compare(0).unwrap();
    assert_eq!(plan.ops[0].action, Action::Delete);
    hosts.apply(0, &plan, 0);
    assert!(hosts.compare(1).unwrap().ops.is_empty());
}

#[test]
fn interrupted_first_index_never_hides_a_snapshot_and_cleanup_is_resumable() {
    let hosts = versions();
    let (source, target) = hosts.roots(0);
    let pair = Pair {
        job: &hosts.jobs[0],
        source: &source,
        target: &target,
    };
    let preview = pair.storage(2).unwrap();
    hosts.a.set_noreplace_post_publish_error(|path| {
        path.ends_with(".idx").then_some(VfsErrorKind::Transient)
    });
    assert!(pair
        .maintain(2, preview.approval.as_ref().unwrap())
        .is_err());
    hosts.a.set_noreplace_post_publish_error(|_| None);
    let second = pair.storage(2).unwrap();
    assert_ne!(preview.approval, second.approval);
    assert_eq!(second.compacted, 0);
    assert_eq!(
        second.reclaimable_bytes,
        preview.reclaimable_bytes + 3 * segments::ENTRY_BYTES
    );
    assert!(pair.storage(3).is_err());
    pair.maintain(2, &second.approval.unwrap()).unwrap();
    assert!(hosts.compare(1).unwrap().ops.is_empty());
}

#[test]
fn a_same_length_index_change_invalidates_the_last_cleanup_check() {
    let hosts = versions();
    let (source, target) = hosts.roots(0);
    let pair = Pair {
        job: &hosts.jobs[0],
        source: &source,
        target: &target,
    };
    let dir = pair.observe().unwrap().directory.unwrap();
    let record = dir.index_record(dir.segment(0, 3)).unwrap();
    dir.publish_indexes(&pair, 3, &|| Ok(())).unwrap();
    record.check(target.as_ref()).unwrap();
    let mut forged = vec![0; 3 * 32];
    forged[1] = 1;
    hosts.b.seed_bytes(&record.path, &forged, 1);
    assert!(record.check(target.as_ref()).is_err());
    for root in [&source, &target] {
        for name in &dir.names {
            assert!(root
                .stat(&format!("{}/{name}", dir.path))
                .unwrap()
                .is_some());
        }
    }
}

#[test]
fn compact_indexes_fit_snapshot_paths_and_detect_damage_across_successive_cleanups() {
    let hosts = versions();
    let (source, target) = hosts.roots(0);
    let pair = Pair {
        job: &hosts.jobs[0],
        source: &source,
        target: &target,
    };
    for keep in [3, 2] {
        let preview = pair.storage(keep).unwrap();
        pair.maintain(keep, &preview.approval.unwrap()).unwrap();
        assert!(hosts.compare(1).unwrap().ops.is_empty());
    }
    let dir = pair.observe().unwrap().directory.unwrap();
    let mut indexes = hosts
        .b
        .read_dir(&dir.path)
        .unwrap()
        .into_iter()
        .filter(|de| de.name.as_str().ends_with(".idx"))
        .collect::<Vec<_>>();
    assert_eq!(indexes.len(), 2);
    assert!(indexes
        .iter()
        .all(|de| de.name.as_str().len() <= dir.names[0].len()));
    let path = format!("{}/{}", dir.path, indexes.pop().unwrap().name);
    let mut contents = Vec::new();
    std::io::Read::read_to_end(&mut hosts.b.open_read(&path).unwrap(), &mut contents).unwrap();
    contents[0] ^= 1;
    hosts.b.seed_bytes(&path, &contents, 1);
    assert!(hosts.compare(1).is_err());
    assert!(pair.storage(2).is_err());
    assert!(hosts.compare(0).is_err());
}
