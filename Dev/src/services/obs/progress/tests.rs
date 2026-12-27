use super::*;
use crate::model::event::PhaseStatus;
use std::sync::Mutex;

#[test]
fn cancel_makes_checkpoint_interrupt() {
    let (ctx, _) = RunCtx::collecting();
    let prog = PhaseProgress::begin(&ctx, Phase::Apply, None, 10, 100);
    assert!(prog.checkpoint().is_ok());
    ctx.ctl.request_cancel();
    let err = prog.checkpoint().unwrap_err();
    assert!(is_cancelled(&err));
}

#[test]
fn pause_blocks_and_accumulates() {
    let (ctx, store) = RunCtx::collecting();
    ctx.ctl.set_paused(true);
    let ctx2 = ctx.clone();
    let (entered_send, entered_receive) = std::sync::mpsc::channel();
    let (done_send, done_receive) = std::sync::mpsc::channel();
    let h = std::thread::spawn(move || {
        let prog = PhaseProgress::begin(&ctx2, Phase::Apply, None, 0, 0);
        entered_send.send(()).unwrap();
        prog.checkpoint().unwrap();
        done_send.send(()).unwrap();
    });
    entered_receive.recv().unwrap();
    assert!(done_receive
        .recv_timeout(std::time::Duration::from_millis(20))
        .is_err());
    ctx.ctl.set_paused(false);
    done_receive
        .recv_timeout(std::time::Duration::from_secs(1))
        .unwrap();
    h.join().unwrap();
    assert!(ctx.ctl.paused_total_ms() > 0);
    let evs = store.lock().unwrap();
    let paused = evs
        .iter()
        .filter(|e| matches!(e, ProgressEvent::Paused { .. }))
        .count();
    let resumed = evs
        .iter()
        .filter(|e| matches!(e, ProgressEvent::Resumed { .. }))
        .count();
    assert_eq!((paused, resumed), (1, 1));
}

#[test]
fn concurrent_pause_announces_once() {
    let (ctx, store) = RunCtx::collecting();
    ctx.ctl.set_paused(true);
    let start = Arc::new(std::sync::Barrier::new(5));
    let (done_send, done_receive) = std::sync::mpsc::channel();
    let mut handles = Vec::new();
    for _ in 0..4 {
        let ctx2 = ctx.clone();
        let start = start.clone();
        let done_send = done_send.clone();
        handles.push(std::thread::spawn(move || {
            let prog = PhaseProgress::begin(&ctx2, Phase::Apply, None, 0, 0);
            start.wait();
            prog.checkpoint().unwrap();
            done_send.send(()).unwrap();
        }));
    }
    drop(done_send);
    start.wait();
    assert!(done_receive
        .recv_timeout(std::time::Duration::from_millis(20))
        .is_err());
    ctx.ctl.set_paused(false);
    for _ in 0..4 {
        done_receive
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap();
    }
    for h in handles {
        h.join().unwrap();
    }
    let evs = store.lock().unwrap();
    let paused = evs
        .iter()
        .filter(|e| matches!(e, ProgressEvent::Paused { .. }))
        .count();
    let resumed = evs
        .iter()
        .filter(|e| matches!(e, ProgressEvent::Resumed { .. }))
        .count();
    assert_eq!(
        (paused, resumed),
        (1, 1),
        "4 blocked threads must announce exactly one pair"
    );
}

#[test]
fn concurrent_byte_revisions_preserve_changes_and_saturate_at_zero() {
    let (ctx, _) = RunCtx::collecting();
    let progress = PhaseProgress::begin(&ctx, Phase::Apply, None, 4, 400);
    std::thread::scope(|scope| {
        let progress = &progress;
        for actual in [50, 150, 40, 80] {
            scope.spawn(move || progress.revise_total_bytes(100, actual));
        }
    });
    assert_eq!(progress.counts(), (0, 4, 0, 320));
    progress.revise_total_bytes(500, 0);
    assert_eq!(progress.counts(), (0, 4, 0, 0));
    progress.finish().unwrap();
}

#[test]
fn counters_and_events_flow() {
    let (ctx, store) = RunCtx::collecting();
    let prog = PhaseProgress::begin(&ctx, Phase::ScanSource, Some("D:\\root".into()), 0, 0);
    prog.set_totals(2, 300);
    prog.item_done("a.txt");
    prog.add_bytes(100, "a.txt");
    prog.item_done("b.txt");
    prog.add_bytes(200, "b.txt");
    prog.error("b.txt", "hash", "source", "boom");
    assert_eq!(prog.counts(), (2, 2, 300, 300));
    prog.finish().unwrap();
    let evs = store.lock().unwrap();
    assert!(matches!(
        evs[0],
        ProgressEvent::PhaseStart {
            phase: Phase::ScanSource,
            ..
        }
    ));
    assert!(matches!(
        evs[1],
        ProgressEvent::Totals {
            reset: false,
            items_done: 0,
            items_total: 2,
            bytes_done: 0,
            bytes_total: 300,
            ..
        }
    ));
    assert_eq!(
        evs.iter()
            .filter(|e| matches!(e, ProgressEvent::Progress { .. }))
            .count(),
        1
    );
    assert!(evs.iter().any(|e| matches!(e, ProgressEvent::Error { .. })));
    assert!(matches!(
        evs.last(),
        Some(ProgressEvent::PhaseEnd {
            phase: Phase::ScanSource,
            status: PhaseStatus::Completed,
            items_done: 2,
            items_total: 2,
            bytes_done: 300,
            bytes_total: 300,
            ..
        })
    ));
    let json = serde_json::to_string(&evs[1]).unwrap();
    assert!(
        json.contains("\"kind\":\"totals\"") && json.contains("\"scan-source\""),
        "serde shape: {json}"
    );
}

#[test]
fn an_unfinished_phase_emits_a_failed_boundary_on_drop() {
    let (ctx, store) = RunCtx::collecting();
    {
        let prog = PhaseProgress::begin(&ctx, Phase::ScanTarget, None, 10, 100);
        prog.item_done("one");
    }
    assert!(matches!(
        store.lock().unwrap().last(),
        Some(ProgressEvent::PhaseEnd {
            phase: Phase::ScanTarget,
            status: PhaseStatus::Failed,
            items_done: 1,
            ..
        })
    ));
}

#[test]
fn a_cancelled_finish_propagates_interruption() {
    let (ctx, store) = RunCtx::collecting();
    let prog = PhaseProgress::begin(&ctx, Phase::ScanSource, None, 1, 0);
    ctx.ctl.request_cancel();

    let err = prog.finish().unwrap_err();
    assert!(is_cancelled(&err));
    assert!(matches!(
        store.lock().unwrap().last(),
        Some(ProgressEvent::PhaseEnd {
            phase: Phase::ScanSource,
            status: PhaseStatus::Cancelled,
            ..
        })
    ));
}

#[test]
fn a_sink_that_does_not_consume_progress_still_receives_exact_boundaries() {
    struct BoundarySink(Arc<Mutex<Vec<ProgressEvent>>>);
    impl ProgressSink for BoundarySink {
        fn emit(&self, ev: ProgressEvent) {
            self.0.lock().unwrap().push(ev);
        }

        fn wants_progress(&self) -> bool {
            false
        }
    }

    let events = Arc::new(Mutex::new(Vec::new()));
    let ctx = RunCtx::new(RunCtl::new(), Arc::new(BoundarySink(events.clone())));
    let progress = PhaseProgress::begin(&ctx, Phase::ScanTarget, None, 2, 300);
    progress.item_done("a.txt");
    progress.add_bytes(100, "a.txt");
    progress.item_done("b.txt");
    progress.add_bytes(200, "b.txt");
    progress.finish().unwrap();

    let events = events.lock().unwrap();
    assert!(!events
        .iter()
        .any(|event| matches!(event, ProgressEvent::Progress { .. })));
    assert!(matches!(
        events.last(),
        Some(ProgressEvent::PhaseEnd {
            items_done: 2,
            bytes_done: 300,
            status: PhaseStatus::Completed,
            ..
        })
    ));
}
