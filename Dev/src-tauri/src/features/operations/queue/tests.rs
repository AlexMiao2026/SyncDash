use super::*;
use crate::contracts::{
    jobs::InspectionTarget,
    queue::{QueueAction, QueuePriority},
};
use crate::features::operations::lifecycle::model::RunPurpose;
use syncdash::foundation::token::random_token_128;

fn entry(priority: QueuePriority, delay: u32, repeat: u32) -> QueueEntry {
    let target = InspectionTarget {
        job_id: random_token_128().unwrap(),
        config_revision: "a".repeat(64),
        target_index: 0,
    };
    model::schedule(
        QueueRequest {
            target,
            action: QueueAction::Compare,
            priority,
            delay_minutes: delay,
            repeat_minutes: repeat,
        },
        "Example job".into(),
        1000,
    )
    .unwrap()
}

#[test]
fn offline_job_releases_slot_until_fresh_compare() {
    let mut items = vec![
        entry(QueuePriority::High, 0, 0),
        entry(QueuePriority::Low, 0, 0),
    ];
    model::claim(&mut items[0]).unwrap();
    model::complete(&mut items[0], model::Outcome::Retry("offline".into()), 1000).unwrap();
    assert_eq!(model::next(&items, 60_999), Some(1));
    assert_eq!(model::next(&items, 61_000), Some(0));
}

#[test]
fn eligible_priority_then_fifo_and_coalesced_repeat() {
    use QueuePriority::*;
    let mut items = vec![
        entry(Low, 0, 0),
        entry(High, 1, 0),
        entry(Normal, 0, 5),
        entry(Normal, 0, 0),
    ];
    assert_eq!(model::next(&items, 999), None);
    assert_eq!(model::next(&items, 1000), Some(2));
    assert_eq!(model::next(&items, 61_000), Some(1));
    model::claim(&mut items[2]).unwrap();
    model::complete(
        &mut items[2],
        model::Outcome::Completed("done".into()),
        1_000_000,
    )
    .unwrap();
    assert_eq!(items[2].due_ms, 1_300_000);
    assert_eq!(items[2].status, QueueStatus::Waiting);
    model::complete(
        &mut items[1],
        model::Outcome::Review("conflict".into()),
        1_000_000,
    )
    .unwrap();
    assert_eq!(model::next(&items, 1_000_001), Some(3));
}

#[test]
fn affinity_pause_and_stale_actions_are_fenced() {
    let mut entries = vec![entry(QueuePriority::Normal, 1, 0)];
    let mut duplicate = entries[0].clone();
    duplicate.id = random_token_128().unwrap();
    assert!(model::validate(&[entries[0].clone(), duplicate]).is_err());
    let id = entries[0].id.clone();
    model::control(&mut entries, &id, 1, QueueControl::Pause, 1000).unwrap();
    assert!(model::control(&mut entries, &id, 1, QueueControl::Remove, 1000).is_err());
    assert!(model::next(&entries, 90_000).is_none());
    model::control(&mut entries, &id, 2, QueueControl::Resume, 1000).unwrap();
    assert_eq!(model::next(&entries, 60_999), None);
    assert_eq!(model::next(&entries, 61_000), Some(0));
}

#[test]
fn restart_preserves_pause_recovers_inflight_once_and_rejects_damaged_state() {
    let dir = std::env::temp_dir().join(format!("syncdash-queue-{}", random_token_128().unwrap()));
    let (store, empty) = store::Store::open(dir.clone()).unwrap();
    assert!(empty.is_empty());
    assert!(store::Store::open(dir.clone()).is_err());
    let mut items = vec![
        entry(QueuePriority::Normal, 0, 0),
        entry(QueuePriority::High, 0, 0),
    ];
    items[0].status = QueueStatus::Paused;
    model::claim(&mut items[1]).unwrap();
    store.save(&items).unwrap();
    assert!(!store.options().unwrap().resident);
    store
        .save_options(store::Options {
            resident: true,
            paused: true,
        })
        .unwrap();
    drop(store);
    let (store, restored) = store::Store::open(dir.clone()).unwrap();
    assert!(store.options().unwrap().paused && store.options().unwrap().resident);
    assert_eq!(restored[0].status, QueueStatus::Paused);
    assert_eq!(restored[1].status, QueueStatus::Waiting);
    assert_eq!(restored[1].version, items[1].version + 1);
    drop(store);
    let (store, next) = store::Store::open(dir.clone()).unwrap();
    assert_eq!(next[1].version, restored[1].version);
    drop(store);
    let file = dir.join("schedule.json");
    let text = std::fs::read_to_string(&file)
        .unwrap()
        .replace("\"compare\"", "\"sync\"");
    std::fs::write(&file, text).unwrap();
    assert!(store::Store::open(dir.clone()).is_err());
    std::fs::remove_file(dir.join("options.json")).unwrap();
    std::fs::remove_file(file).unwrap();
    std::fs::remove_file(dir.join("owner")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn queue_reservation_excludes_foreground_work_between_compare_and_apply() {
    let lifecycle = Arc::new(RunLifecycle::default());
    let foreground = lifecycle.command_lease().unwrap();
    assert!(lifecycle.background_command().is_none());
    drop(foreground);
    let command = lifecycle.background_command().unwrap();
    let compare = command.start_run(RunPurpose::Compare).unwrap();
    drop(compare);
    assert!(lifecycle.command_lease().is_err());
    assert!(lifecycle.reserve_progress_launch().is_err());
    assert!(lifecycle.with_idle_mutation("edit", || Ok(())).is_err());
    drop(command.start_run(RunPurpose::Apply).unwrap());
    drop(command);
    assert!(lifecycle.command_lease().is_ok());
}

#[test]
fn pause_during_apply_preparation_fences_the_old_job_and_releases_the_next_one() {
    let dir = std::env::temp_dir().join(format!("syncdash-queue-{}", random_token_128().unwrap()));
    let (store, _) = store::Store::open(dir.clone()).unwrap();
    let queue = Queue {
        state: Mutex::new(State {
            store: Ok(store),
            entries: vec![
                entry(QueuePriority::High, 0, 0),
                entry(QueuePriority::Normal, 0, 0),
            ],
            control: None,
            closing: false,
            tray: false,
            options: store::Options::default(),
        }),
        changed: Condvar::new(),
    };
    let lifecycle = Arc::new(RunLifecycle::default());
    let (job, command) = queue.take_due(&lifecycle).unwrap().unwrap();
    let control = RunCtl::new();
    job.attach(control.clone()).unwrap();
    let id = job.entry.id.clone();
    queue
        .change(id.clone(), job.entry.version, QueueControl::Pause)
        .unwrap();
    assert!(control.cancelled());
    assert!(job.attach(RunCtl::new()).is_err());
    job.connection_failure(&std::io::ErrorKind::TimedOut.into());
    assert!(job.transient.get());
    job.connection_failure(&std::io::ErrorKind::PermissionDenied.into());
    assert!(!job.transient.get());
    drop(command);
    let (second, _) = queue.take_due(&lifecycle).unwrap().unwrap();
    assert_ne!(second.entry.id, id);
    drop(queue);
    std::fs::remove_file(dir.join("schedule.json")).unwrap();
    std::fs::remove_file(dir.join("owner")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
