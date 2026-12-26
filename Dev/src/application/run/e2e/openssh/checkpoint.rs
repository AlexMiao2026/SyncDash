//! Reopen both backends and re-Compare from scratch before adopting any saved byte.

use super::*;
use crate::model::event::{Phase, ProgressEvent};
use crate::obs::progress::{RunCtl, RunCtx};
use crate::run::local::{apply_resolved, compare_resolved};

pub(super) fn exercise(
    base: &Path,
    open: &impl Fn(&Path) -> crate::fs::vfs::error::VfsResult<Arc<dyn Vfs>>,
    outage: Arc<dyn Fn() + Send + Sync>,
) {
    enum Change {
        None,
        Stage,
        Source,
    }
    for (name, upload, change) in [
        ("upload", true, Change::None),
        ("download", false, Change::None),
        ("corrupted", false, Change::Stage),
        ("changed", false, Change::Source),
    ] {
        let source = base.join(format!("checkpoint {name} source"));
        let target = base.join(format!("checkpoint {name} target"));
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        let mut content = (0..5 * 1024 * 1024)
            .map(|n| (n % 251) as u8)
            .collect::<Vec<_>>();
        fs::write(source.join("payload.bin"), &content).unwrap();
        let local = |path: &Path| crate::run::roots::resolve_root(path.to_str().unwrap()).unwrap();
        let roots = || {
            if upload {
                (local(&source), open(&target).unwrap())
            } else {
                (open(&source).unwrap(), local(&target))
            }
        };
        let mut job = super::super::bare_job();
        if matches!(change, Change::Source) {
            job.rigor = "quick".into();
        }
        {
            let (origin, destination) = roots();
            let plan = compare_resolved(&job, &origin, &destination, &RunCtx::null())
                .unwrap()
                .plan;
            let cancel = RunCtl::new();
            let ctx = RunCtx::new(
                cancel.clone(),
                Arc::new(move |e| {
                    if let ProgressEvent::Progress {
                        phase: Phase::Apply,
                        bytes_done: 1..,
                        ..
                    } = e
                    {
                        cancel.request_cancel();
                    }
                }),
            );
            let halted = apply_resolved(
                &job,
                &plan,
                &plan.ops,
                &origin,
                &destination,
                None,
                false,
                std::time::Instant::now(),
                &ctx,
            );
            assert!(halted.cancelled);
            assert_eq!(halted.done, 0);
        }
        let stage = fs::read_dir(&target)
            .unwrap()
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(crate::foundation::names::TEMP_PREFIX)
            })
            .expect("cancellation should retain the private stage")
            .path();
        if !upload && matches!(change, Change::None) {
            // The process can stop after writing bytes but before updating its receipt.
            use std::io::Write;
            let mut saved = fs::OpenOptions::new().append(true).open(&stage).unwrap();
            let pos = saved.metadata().unwrap().len() as usize;
            saved.write_all(&content[pos..pos + 113]).unwrap();
        }
        let mut prefix = fs::read(&stage).unwrap();
        let offset = prefix.len();
        assert!(offset > 0 && offset < content.len());
        assert_eq!(&content[..offset], prefix.as_slice());
        assert!(!target.join("payload.bin").exists());
        let failure = match change {
            Change::None => None,
            Change::Stage => {
                prefix[0] ^= 1;
                fs::write(&stage, &prefix).unwrap();
                Some("private staging file")
            }
            Change::Source => {
                let file = source.join("payload.bin");
                let time =
                    filetime::FileTime::from_last_modification_time(&fs::metadata(&file).unwrap());
                content[0] ^= 1;
                fs::write(&file, &content).unwrap();
                filetime::set_file_mtime(&file, time).unwrap();
                Some("source changed during transfer")
            }
        };

        let (origin, destination) = roots();
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = events.clone();
        let offsets = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = offsets.clone();
        let outage = outage.clone();
        let interrupt = !upload && failure.is_none();
        let interrupted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let triggered = interrupted.clone();
        let ctx = RunCtx::new(
            RunCtl::new(),
            Arc::new(move |event| match event {
                ProgressEvent::Progress {
                    phase: Phase::Apply,
                    bytes_done: 1..,
                    ..
                } if interrupt && !triggered.swap(true, Ordering::AcqRel) => outage(),
                ProgressEvent::Transfer {
                    resumed_at: Some(at),
                    position,
                    ..
                } => captured.lock().unwrap().push((at, position)),
                ProgressEvent::Log { message, .. } | ProgressEvent::Error { message, .. } => {
                    sink.lock().unwrap().push(message)
                }
                _ => {}
            }),
        );
        let plan = compare_resolved(&job, &origin, &destination, &ctx)
            .unwrap()
            .plan;
        assert_eq!(plan.ops.len(), 1);
        assert_eq!(fs::read(&stage).unwrap(), prefix);
        let outcome = apply_resolved(
            &job,
            &plan,
            &plan.ops,
            &origin,
            &destination,
            None,
            false,
            std::time::Instant::now(),
            &ctx,
        );
        let lines = events.lock().unwrap().join("\n");
        assert_eq!(interrupted.load(Ordering::Acquire), interrupt, "{lines}");
        if let Some(reason) = failure {
            assert_eq!(outcome.errors, 1, "{lines}");
            assert!(lines.contains(reason), "{lines}");
            assert!(!target.join("payload.bin").exists());
            let rejected = fs::read(&stage).unwrap();
            assert!(rejected.starts_with(&prefix));
            let (_, fresh, log) = super::super::try_cycle(&job, &origin, &destination);
            assert_eq!((fresh.done, fresh.errors), (1, 0), "{log}");
            assert_eq!(fs::read(&stage).unwrap(), rejected);
        } else {
            assert_eq!((outcome.done, outcome.errors), (1, 0), "{lines}");
            assert!(
                lines.contains(&format!("from checkpoint at byte {offset}:")),
                "{lines}"
            );
            let seen = offsets.lock().unwrap();
            assert_eq!(seen.first().copied(), Some((offset as u64, offset as u64)));
            assert!(
                seen.iter()
                    .all(|&(at, pos)| at >= offset as u64 && at <= pos),
                "{seen:?}"
            );
            assert!(!stage.exists());
        }
        assert_eq!(fs::read(target.join("payload.bin")).unwrap(), content);
        assert!(compare_resolved(&job, &origin, &destination, &ctx)
            .unwrap()
            .plan
            .ops
            .is_empty());
    }
}
