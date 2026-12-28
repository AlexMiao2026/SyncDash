//! Exercise the actual OpenSSH framing, SFTP handles and publication checks.
//! The server dispatches one exact command in process. It never starts a shell.

use super::*;
use crate::model::chunk::{BlockRequest, SSH_BLOCK_SIZE};
use crate::model::event::{ProgressEvent, TransferDirection, TransferState};
use crate::model::plan::Action;
use crate::obs::progress::{RunCtl, RunCtx};
use crate::run::local::{apply_resolved, compare_resolved};

pub(super) async fn answer(
    root: PathBuf,
    mut channel: Channel<Msg>,
    handle: server::Handle,
    id: ChannelId,
) {
    use tokio::io::AsyncReadExt;
    let mut input = Vec::new();
    channel
        .make_reader()
        .take(crate::model::chunk::directory::MAX_REQUEST + 1)
        .read_to_end(&mut input)
        .await
        .unwrap();
    let reply = tokio::task::spawn_blocking(move || {
        let (BlockRequest::File { root: path, .. }
        | BlockRequest::Scan { root: path, .. }
        | BlockRequest::Watch { root: path }
        | BlockRequest::Capabilities { root: path }
        | BlockRequest::Probe { root: path }) = serde_json::from_slice(&input).unwrap();
        assert_eq!(Path::new(&path), root);
        let mut output = Vec::new();
        crate::pipeline::scan::ssh_blocks::serve(&input[..], &mut output).map(|_| output)
    })
    .await
    .unwrap();
    let status = if let Ok(data) = reply {
        handle.data(id, data).await.unwrap();
        0
    } else {
        2
    };
    handle.eof(id).await.unwrap();
    handle.exit_status_request(id, status).await.unwrap();
    handle.close(id).await.unwrap();
}

fn replace(path: &Path, data: &[u8]) {
    let time = filetime::FileTime::from_last_modification_time(&fs::metadata(path).unwrap());
    fs::write(path, data).unwrap();
    filetime::set_file_mtime(path, time).unwrap();
}

pub(super) fn exercise(base: &Path, peer: &Path, config: &Path) {
    let dir = base.join("block client");
    fs::create_dir(&dir).unwrap();
    fs::create_dir(peer).unwrap();
    let RootSpec::Endpoint(spec) = parse(&format!(
        "ssh://cloud-test{}|timeout=8|blocks",
        peer.display()
    )) else {
        panic!()
    };
    let remote = sftp::isolated_ssh(spec, config).unwrap();
    let local = crate::run::roots::resolve_root(dir.to_str().unwrap()).unwrap();
    let job = crate::job::Job {
        mode: "sync".into(),
        archive: Some(base.join("blocks.jsonl")),
        delta: true,
        rigor: "quick".into(),
        verify_writes: Some(false),
        ..super::super::bare_job()
    };
    let name = "Track #1 'full take'.raw";
    let left = dir.join(name);
    let right = peer.join(name);
    let block = SSH_BLOCK_SIZE as usize;
    let mut content = vec![3; 2 * block + 147];
    content[block..2 * block].fill(7);
    fs::write(&right, &content).unwrap();

    let cycle = |late: Option<(TransferState, PathBuf, Vec<u8>)>| {
        let plan = compare_resolved(&job, &local, &remote, &RunCtx::null())
            .unwrap()
            .plan;
        assert_eq!(plan.ops.len(), 1, "{:?}", plan.ops);
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = events.clone();
        let ctx = RunCtx::new(
            RunCtl::new(),
            Arc::new(move |event| {
                if let ProgressEvent::Transfer {
                    state,
                    direction,
                    position,
                    payload,
                    reused,
                    ..
                } = event
                {
                    if let Some((when, path, edit)) = &late {
                        if state == *when {
                            replace(path, edit);
                        }
                    }
                    recorded
                        .lock()
                        .unwrap()
                        .push((state, direction, position, payload, reused));
                }
            }),
        );
        let result = apply_resolved(
            &job,
            &plan,
            &plan.ops,
            &local,
            &remote,
            Some(base.join("block trash")),
            false,
            std::time::Instant::now(),
            &ctx,
        );
        let events = events.lock().unwrap();
        (result, events.clone())
    };
    let size = content.len() as u64;
    let (result, events) = cycle(None);
    assert_eq!((result.done, result.errors), (1, 0), "{events:?}");
    assert_eq!(fs::read(&left).unwrap(), content);
    assert_eq!(events.last().unwrap().3, size);

    for (path, index, direction, can_reuse) in [
        (
            &left,
            block / 2,
            TransferDirection::Upload,
            remote.caps().copy_blocks,
        ),
        (&right, block + 7, TransferDirection::Download, true),
    ] {
        content[index] ^= 1;
        replace(path, &content);
        let (result, events) = cycle(None);
        assert_eq!((result.done, result.errors), (1, 0), "{events:?}");
        let payload = if can_reuse { SSH_BLOCK_SIZE } else { size };
        assert_eq!(
            events.last(),
            Some(&(
                TransferState::Complete,
                direction,
                size,
                payload,
                size - payload
            ))
        );
        if can_reuse {
            for phase in [
                TransferState::Matching,
                TransferState::Verifying,
                TransferState::Publishing,
            ] {
                assert!(events.iter().any(|e| e.0 == phase));
            }
        }
        assert_eq!(fs::read(&left).unwrap(), content);
        assert_eq!(fs::read(&right).unwrap(), content);
    }
    assert!(compare_resolved(&job, &local, &remote, &RunCtx::null())
        .unwrap()
        .plan
        .ops
        .is_empty());

    // Change an already-sent block on upload and a locally reused block on
    // download. Both streams still match Compare, but their sources no longer do.
    for (source, destination, late_index) in [(&left, &right, 80), (&right, &left, block + 21)] {
        let mut planned = content.clone();
        planned[40] ^= 1;
        replace(source, &planned);
        planned[late_index] ^= 1;
        let (result, events) = cycle(Some((
            TransferState::Verifying,
            source.clone(),
            planned.clone(),
        )));
        assert_eq!((result.done, result.errors), (0, 1), "{events:?}");
        assert_eq!(fs::read(destination).unwrap(), content);
        assert_eq!(fs::read(source).unwrap(), planned);
        replace(source, &content);
    }

    // Change the destination between reconstruction and publication. Both
    // versions have the same size and timestamp as their common ancestor.
    let mut other = content.clone();
    content[41] ^= 1;
    other[42] ^= 1;
    replace(&left, &content);
    let (result, events) = cycle(Some((
        TransferState::Publishing,
        right.clone(),
        other.clone(),
    )));
    assert_eq!((result.done, result.errors), (0, 1), "{events:?}");
    assert_eq!(events.last().unwrap().0, TransferState::Failed);
    assert_eq!(fs::read(&left).unwrap(), content);
    assert_eq!(fs::read(&right).unwrap(), other);
    let plan = compare_resolved(&job, &local, &remote, &RunCtx::null())
        .unwrap()
        .plan;
    assert_eq!(plan.ops[0].action, Action::Conflict);
}
