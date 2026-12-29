use super::*;
use crate::fs::vfs::{memory::MemVfs, Vfs};
use crate::job::Job;
use files::{File, Location};
use std::sync::Arc;

fn policy(days: u32, max_mib: u32) -> CleanupPolicy {
    CleanupPolicy {
        days,
        max_mib,
        keep_latest: 1,
        automatic: false,
    }
}

fn batch(id: &str, time: u64, protected: bool) -> Batch {
    Batch {
        id: id.into(),
        time,
        protected,
        stage: false,
        records: vec![],
        payloads: vec![File::new(
            Location::Target,
            format!(".syncdash/trash/1/{id}"),
            1024 * 1024,
            "a".repeat(64),
        )
        .unwrap()],
        trash: 1,
        versions: vec![],
    }
}

#[test]
fn age_capacity_and_protection_are_independent() {
    let groups = || {
        vec![
            batch("old", DAY, false),
            batch("middle", 7 * DAY, false),
            batch("new", 9 * DAY, true),
        ]
    };
    let by_age = select(policy(5, 0), groups(), 10 * DAY, Default::default(), |_| {
        Ok(())
    })
    .unwrap();
    assert_eq!(by_age.preview.examples, ["old"]);
    let by_size = select(policy(0, 1), groups(), 10 * DAY, Default::default(), |_| {
        Ok(())
    })
    .unwrap();
    assert_eq!(by_size.preview.examples, ["old", "middle"]);
    assert_eq!(by_size.preview.reclaim_bytes, 2 * 1024 * 1024);
    let blocked = select(policy(1, 1), groups(), 10 * DAY, Default::default(), |_| {
        Err(invalid("changed"))
    })
    .unwrap();
    assert!(blocked.preview.limit_reached);
    assert_eq!(blocked.preview.protected, 3);
    assert_eq!(blocked.preview.reclaim_bytes, 0);
    assert!(policy(0, 0).validate().is_err());
    assert!(CleanupPolicy {
        keep_latest: 0,
        ..policy(1, 1)
    }
    .validate()
    .is_err());
}

#[test]
fn changed_payload_and_lease_loss_never_remove_an_unreviewed_file() {
    let memory = Arc::new(MemVfs::new("retention-target"));
    let job = Job::default();
    let source: Arc<dyn Vfs> = Arc::new(MemVfs::new("retention-source"));
    let target: Arc<dyn Vfs> = memory.clone();
    let pair = Pair {
        job: &job,
        source: &source,
        target: &target,
    };
    let scope = Scope {
        id: "a".repeat(64),
        source: "source".into(),
        target: "target".into(),
    };
    let path = ".syncdash/trash/1/song";
    let file = File::new(
        Location::Target,
        path.to_owned(),
        4,
        blake3::hash(b"orig").to_hex().to_string(),
    )
    .unwrap();
    memory.seed_bytes(path, b"edit", 10);
    assert!(file.remove(pair, &scope, &|| Ok(())).is_err());
    assert!(memory.stat(path).unwrap().is_some());
    memory.seed_bytes(path, b"orig", 10);
    assert!(file.remove(pair, &scope, &|| Err(invalid("lost"))).is_err());
    assert!(memory.stat(path).unwrap().is_some());
    memory.seed_bytes(".syncdash/trash/1/unknown", b"orig", 10);
    file.remove(pair, &scope, &|| Ok(())).unwrap();
    assert!(memory.stat(path).unwrap().is_none());
    assert!(memory.stat(".syncdash/trash/1/unknown").unwrap().is_some());
}
