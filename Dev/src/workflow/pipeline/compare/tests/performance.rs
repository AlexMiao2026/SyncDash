//! Reproducible in-memory Compare workload. Time the test binary directly to exclude compilation.

use std::time::Instant;

use super::super::evidence::{evidence, identical_page};
use super::super::{compare, CompareOptions};
use super::fixtures::{file, snap};
use crate::model::plan::Action;

#[test]
#[ignore = "isolated large-snapshot performance check"]
fn mirror_50k_with_evidence_and_pages() {
    let snapshot = |source: bool| {
        let mut entries = Vec::with_capacity(50_000);
        for i in 0..50_000 {
            let batch = i / 1000;
            let folder = if batch % 20 == 0 { "Café" } else { "Studio" };
            let suffix = match (i % 10, source) {
                (0, true) => "new",
                (0, false) => "old",
                _ => "mix",
            };
            let path = format!("Projects/batch-{batch:03}/{folder}/Track-{i:05}-{suffix}.wav");
            let content = if !source && i % 10 < 2 { "B" } else { "A" };
            entries.push(file(&path, content));
        }
        let table = snap("macos", entries);
        table.validate().unwrap();
        table
    };
    let source = snapshot(true);
    let target = snapshot(false);
    let options = CompareOptions::default();
    let start = Instant::now();
    let plan = compare(&source, &target, "mirror", None, false, &options);
    let planned = start.elapsed();
    let facts = evidence(&source, &target, &plan, &options);
    let measured = start.elapsed();
    let first = identical_page(&source, &target, &options, "", 0, 128);
    let filtered = identical_page(&source, &target, &options, "/BATCH-007/", 400, 128);
    let total = start.elapsed();
    eprintln!(
        "compare={planned:?} evidence={:?} pages={:?} total={total:?}",
        measured - planned,
        total - measured,
    );

    assert_eq!(plan.ops.len(), 15_000);
    for action in [Action::Copy, Action::Update, Action::Delete] {
        assert_eq!(
            plan.ops.iter().filter(|op| op.action == action).count(),
            5_000
        );
    }
    assert_eq!(facts.metas.len(), plan.ops.len());
    assert_eq!(
        (facts.identical_count, facts.identical_bytes),
        (40_000, 40_000)
    );
    assert_eq!((first.0, first.1.len()), (40_000, 128));
    assert_eq!(
        first.1[0].path,
        "Projects/batch-000/Café/Track-00002-mix.wav"
    );
    assert_eq!((filtered.0, filtered.1.len()), (800, 128));
    assert_eq!(
        filtered.1[0].path,
        "Projects/batch-007/Studio/Track-07502-mix.wav"
    );
}
