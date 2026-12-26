//! Opt-in end-to-end costs for local evidence storage and read-only review.

use std::time::Instant;

use super::{artifact_path, open, publish, recordings, CompareWorkspaceLookupDto, TestDirectory};

const FILES: usize = 20_000;
const DIFFERENCES: usize = FILES / 5;
const IDENTICAL: usize = FILES - DIFFERENCES;

#[test]
#[ignore = "isolated synthetic Compare repository benchmark"]
fn retained_compare_20k() {
    let directory = TestDirectory::new("performance");
    let repository = open(&directory);
    let setup = Instant::now();
    let result = recordings(FILES);
    let identity = result.owner.identity.clone();
    assert_eq!(result.plan.operations.len(), DIFFERENCES);
    assert_eq!(result.plan.identical_count, IDENTICAL as u64);
    let setup_ms = setup.elapsed().as_secs_f64() * 1000.0;

    let start = Instant::now();
    publish(&repository, result);
    let publish_ms = start.elapsed().as_secs_f64() * 1000.0;
    let bytes = std::fs::metadata(artifact_path(&directory, &identity))
        .unwrap()
        .len();
    drop(repository);

    let start = Instant::now();
    let repository = open(&directory);
    let reopen_ms = start.elapsed().as_secs_f64() * 1000.0;
    let start = Instant::now();
    let restored = repository.restore_workspace("job", 0, "revision").unwrap();
    let restore_ms = start.elapsed().as_secs_f64() * 1000.0;
    let CompareWorkspaceLookupDto::Found { workspace } = restored else {
        panic!("the result did not survive reopen");
    };
    assert_eq!(workspace.plan.owner.identity, identity);
    assert_eq!(workspace.plan.ops.len(), DIFFERENCES);
    assert_eq!(workspace.plan.identical_count, IDENTICAL as u64);

    let start = Instant::now();
    let mut returned = 0;
    for offset in (0..IDENTICAL).step_by(2000) {
        let page = repository
            .identical_page(&identity, "", offset, 2000)
            .unwrap();
        assert_eq!(page.total, IDENTICAL as u64);
        assert_eq!(page.rows.len(), 2000);
        assert_eq!(page.rows[0].size, 65_536 + (offset / 4 * 5 + 1) as u64);
        returned += page.rows.len();
    }
    let pages_ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(returned, IDENTICAL);
    eprintln!(
        "retained_compare files_per_side={FILES} differences={DIFFERENCES} identical={returned} \
         artifact_bytes={bytes} setup_ms={setup_ms:.3} publish_ms={publish_ms:.3} \
         reopen_ms={reopen_ms:.3} restore_ms={restore_ms:.3} pages_ms={pages_ms:.3}"
    );
}

#[test]
#[ignore = "isolated live memory sample for four retained Compare results"]
fn retained_hot_cache_4x20k() {
    const JOBS: usize = 4;
    let repository = super::CompareResultRepository::default();
    repository.store.lock().unwrap().cache_capacity = JOBS;
    let mut identities = Vec::with_capacity(JOBS);
    let start = Instant::now();
    for run in 1..=JOBS {
        let mut result = recordings(FILES);
        result.owner = super::owner(
            &format!("job-{run}"),
            "Recordings",
            0,
            "revision",
            run as u64,
        );
        assert_eq!(result.plan.operations.len(), DIFFERENCES);
        assert_eq!(result.plan.identical_count, IDENTICAL as u64);
        identities.push(result.owner.identity.clone());
        publish(&repository, result);
    }
    assert_eq!(repository.store.lock().unwrap().versions_by_id.len(), JOBS);
    let setup_ms = start.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "retained_hot_ready pid={} jobs={JOBS} files_per_side={FILES} differences_per_job={DIFFERENCES} \
         identical_per_job={IDENTICAL} setup_ms={setup_ms:.3} sample_ms=5000",
        std::process::id()
    );
    // Leave the cache live for one external process sample before any paging allocations.
    std::thread::park_timeout(std::time::Duration::from_secs(5));
    for identity in identities {
        let page = repository
            .identical_page(&identity, "", IDENTICAL - 1, 1)
            .unwrap();
        assert_eq!(page.total, IDENTICAL as u64);
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].path, "Recordings/Session 199/Track 19999.wav");
    }
}
