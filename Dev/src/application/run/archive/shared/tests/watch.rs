//! Prove the fast path actually ran, including a same-metadata edit,
//! then change agreement from the opposite device without a local event.
use super::*;
use crate::model::event::ProgressEvent;
use crate::obs::progress::RunCtl;
use crate::run::watch::snapshots::Update;
use std::sync::atomic::{AtomicUsize, Ordering};

fn baseline(hosts: &Hosts, path: &str) -> Update {
    let (a, b) = hosts.roots(0);
    let result = local::compare_watched(&hosts.jobs[0], &a, &b, &RunCtx::null(), None).unwrap();
    Update {
        revision: result.plan.header.shared_history,
        source: result.source,
        target: result.target,
        paths: [path.to_owned()].into_iter().collect(),
    }
}

fn refreshed(hosts: &Hosts, update: Update) -> (Plan, usize) {
    let (a, b) = hosts.roots(0);
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let ctx = RunCtx::new(
        RunCtl::new(),
        Arc::new(move |event: ProgressEvent| {
            if matches!(event, ProgressEvent::Log { ref message, .. } if message.starts_with("Incremental "))
            {
                observed.fetch_add(1, Ordering::Relaxed);
            }
        }),
    );
    let result = local::compare_watched(&hosts.jobs[0], &a, &b, &ctx, Some(update)).unwrap();
    (result.plan, count.load(Ordering::Relaxed))
}

#[test]
fn watch_rehashes_both_sides_and_preserves_conflicts() {
    let mut hosts = Hosts::new();
    hosts
        .jobs
        .iter_mut()
        .for_each(|j| j.rigor = "balanced".into());
    hosts.initial();
    let update = baseline(&hosts, "one");
    hosts.a.seed_bytes("one", b"modified", 10);
    let (plan, hits) = refreshed(&hosts, update);
    assert_eq!(hits, 2);
    assert!(plan
        .ops
        .iter()
        .any(|op| op.path == "one" && op.action == Action::Update));
    let update = baseline(&hosts, "one");
    hosts.b.seed_bytes("one", b"opposite", 10);
    let (plan, _) = refreshed(&hosts, update);
    assert!(plan
        .ops
        .iter()
        .any(|op| op.path == "one" && op.action == Action::Conflict));
}

#[test]
fn opposite_initiator_and_unpaired_roots_force_full_observation() {
    let mut hosts = Hosts::new();
    hosts.jobs.iter_mut().for_each(|j| j.rigor = "quick".into());
    let first = baseline(&hosts, "one");
    assert_eq!(refreshed(&hosts, first).1, 0);
    hosts.initial();
    let update = baseline(&hosts, "one");
    hosts.b.seed_bytes("two", b"revision", 20);
    hosts.apply(1, &hosts.compare(1).unwrap(), 0);
    hosts.a.seed_bytes("two", b"new edit", 30);
    let (plan, hits) = refreshed(&hosts, update);
    assert_eq!(hits, 0);
    assert!(plan
        .ops
        .iter()
        .any(|op| op.path == "two" && op.action == Action::Update));
}

#[test]
fn an_unreported_sibling_requires_a_whole_tree_comparison() {
    let mut hosts = Hosts::new();
    hosts
        .jobs
        .iter_mut()
        .for_each(|j| j.rigor = "balanced".into());
    hosts.initial();
    let update = baseline(&hosts, "one");
    hosts.a.seed_bytes("unexpected", b"new", 99);
    let (plan, hits) = refreshed(&hosts, update);
    assert!(hits < 2);
    assert!(plan
        .ops
        .iter()
        .any(|op| op.path == "unexpected" && op.action == Action::Copy));
}
