// Inject with Playwright before the bundled page loads. All data is synthetic and read-only.
(() => {
  if (location.origin !== 'http://syncdash.invalid' || window !== top
    || window.isTauri || '__TAURI_INTERNALS__' in window || '__TAURI_EVENT_PLUGIN_INTERNALS__' in window) {
    throw new Error('The desktop fixture requires an isolated syncdash.invalid browser page.');
  }
  const params = new URLSearchParams(location.search);
  const progress = location.pathname === '/progress.html';
  const label = progress ? 'progress' : 'main';
  const state = params.get('state') ?? (progress ? 'running' : 'review');
  const now = Date.now();
  const MiB = 1024 * 1024;

  const defaults = {
    schema: 5, shared_history: false, source: '', targets: [''], archive: null, mode: 'mirror', rigor: 'standard',
    evidence: null, use_cache: null, escalate: null, verify_writes: null, case_sensitive: false,
    symlinks: 'exclude', versioning: true, require_marker: false, min_free_pct: 0.01,
    max_delete_ratio: 0.5, fsync: true, on_conflict: 'report', max_conflicts: -1, sync_mode: false,
    include: [], exclude: [], deletable: [], delta: false, parallel: 4,
    autoscan_interval_secs: 60, autoscan_auto_apply: false,
  };
  const jobs = state === 'empty' ? [] : workspaceSample.jobs.map(([name, mode, source, ...targets], index) => ({
    ...defaults, name, mode, source,
    targets: state === 'inspection' && index === 0 ? ['ssh://studio/srv/Audio'] : targets,
    shared_history: state === 'inspection' && index === 0, job_id: 'studio-' + index,
    config_revision: 'revision-' + index, is_peer_job: false, ssh_checks: targets.map(phrase => phrase.startsWith('ssh://') || (state === 'inspection' && index === 0)),
    archive: mode === 'sync' ? '/Studio/.syncdash-archive' : null,
  }));
  const records = jobs.slice(0, 2).map(({ name, job_id }, index) => ({
    schema: 2, record_id: 'history-' + index, ts_ms: now - (index ? 86_400_000 : 120_000),
    subject: { job_name: name, binding: { kind: 'registered', job_id }, target_index: 0 },
    kind: 'apply', done: index ? 314 : 28, skipped: 0, errors: 0, bytes: (index ? 1250 : 350) * MiB,
    elapsed_ms: index ? 210_000 : 12_000, cancelled: false, artifacts: state === 'inspection' && index === 0 ? { kind: 'directory', run_id: 'demo-run' } : { kind: 'summary_only' },
    warnings: 0, ops_found: null, finished: true,
  }));
  const identical = workspaceSample.identical.map(([path, size]) => ({
    path, size: size * MiB, source_mtime_ms: now - 86_400_000, target_mtime_ms: now - 86_400_000,
    mtime_outside_window: false,
  }));

  function restore(job_id, target_index, config_revision) {
    const scope = { job_id, target_index, config_revision };
    const job = jobs[0];
    if (state === 'ready' || job_id !== job?.job_id || target_index !== 0
      || config_revision !== job.config_revision) {
      return { status: 'missing', execution_status: { status: 'unavailable', scope } };
    }
    const attempt = { verification_epoch: 1, compare_run_id: 11 };
    const owner = {
      job_name: job.name,
      identity: { ...scope, compare_run_id: 11, result_id: '0000000000000000000000000000000b' },
    };
    const execution_status = state === 'expired'
      ? { status: 'expired', scope, attempt, reason: 'application_restarted' }
      : { status: 'fresh', scope, attempt, owner };
    const ops = workspaceSample.differences.map(([path, action, size, from], index) => ({
      side: 'target', path, action, from, size: size * MiB, mtime_ms: now - (index + 1) * 900_000,
      reason: action === 'conflict' ? 'Both sides changed' : 'Source changed',
    }));
    const metas = ops.map(({ action, size, mtime_ms }) => action === 'copy' ? null : {
      src: action === 'delete' ? null : { size, mtime_ms },
      dst: { size: action === 'update' ? size * 0.75 : size, mtime_ms: mtime_ms - 3_600_000 },
    });
    const header = {
      schema: 1, kind: 'compare', mode: job.mode, generated_at_ms: now - 15_000,
      source_root: job.source, source_host: 'Studio', target_root: job.targets[0], target_host: 'Archive',
      op_count: ops.length, conflict_count: 1, source_entries: 13, target_entries: 10,
      source_excluded: 0, target_excluded: 0, source_walk_errors: 0, target_walk_errors: 0,
      source_walk_err_samples: [], target_walk_err_samples: [], source_icloud_stubs: 0, target_icloud_stubs: 0,
      source_icloud_stub_samples: [], target_icloud_stub_samples: [], source_unread_paths: [],
      target_unread_paths: [], source_unread_entries: 0, target_unread_entries: 0,
    };
    if (state === 'conflicts') {
      const index = ops.findIndex(row => row.action === 'conflict');
      const source = { ...ops[index], action: 'update' };
      const saved = 'Design/Notes.sync-conflict-20261220-102000-target.md';
      header.conflict_choices = [{
        index, keep_source: [source], keep_target: [{ ...source, side: 'source' }],
        keep_both: [{ ...source, action: 'move', path: saved, from: source.path },
          { ...source, action: 'copy', path: saved, side: 'source' }, source],
      }];
    }
    const plan = {
      owner, header, ops, metas, identical_count: identical.length, identical_bytes: identical.reduce((sum, row) => sum + row.size, 0),
      mtime_window_ms: 2000,
    };
    return { status: 'found', workspace: { plan, execution_status } };
  }

  function replayProgress() {
    if (state === 'waiting') return [];
    const events = [];
    const counts = { phase: 'apply', items_total: 28, bytes_total: 350 * MiB };
    const add = (kind, ts_ms, data = {}) => events.push({
      kind, ts_ms, sequence: events.length + 1, run_id: 32, purpose: 'apply', ...data,
    });
    add('phase_start', now - 20_000, { ...counts, label: 'Studio library' });
    for (const [seconds, items_done, size] of [
      [3, 2, 27], [6, 5, 69], [10, 8, 101], [13, 12, 170], [16, 16, 210], [20, 18, 232],
    ]) {
      add('progress', now - (20 - seconds) * 1000, {
        ...counts, items_done, bytes_done: size * MiB, current_path: 'Exports/Titles.mov',
      });
    }
    if (state === 'resumed' || state === 'reconnecting') {
      const file = {
        path: 'Recordings/Session 12/Studio mix/Track 04.wav',
        side: 'source', direction: 'download', state: 'transferring',
        size: 50_000_000_000, resumed_at: 10_000_000_000,
      };
      add('progress', now, { ...counts, bytes_total: file.size, items_done: 18,
        bytes_done: 12_000_000_000, current_path: file.path });
      add('transfer', now - 1000, {
        ...file, position: 11_800_000_000, payload: 100 * MiB, reused: 1_800_000_000 - 100 * MiB,
      });
      add('transfer', now, {
        ...file, position: 12_000_000_000, payload: 126 * MiB, reused: 2_000_000_000 - 126 * MiB,
      });
      if (state === 'reconnecting') {
        add('ssh_reconnect', now, { side: 'target', attempt: 4, delay_ms: 5000 });
      }
    }
    if (state === 'paired' || state === 'paired-paused') {
      const totals = { ...counts, bytes_total: 60_000_000_000, items_done: 18, bytes_done: 10_000_000_000 };
      add('progress', now, totals);
      add('transfer', now, {
        side: 'target', path: 'Exports/Session 12/' + 'long-mix-'.repeat(18) + 'track.raw',
        direction: 'upload', state: 'verifying', size: 10_000_000_000,
        position: 10_000_000_000, payload: 4 * MiB, reused: 10_000_000_000 - 4 * MiB, resumed_at: null,
      });
      add('transfer', now, {
        side: 'source', path: 'Recordings/Session 12/\u7247\u6bb5 #9.bin',
        direction: 'download', state: 'matching', size: 50_000_000_000,
        position: 0, payload: 0, reused: 0, resumed_at: null,
      });
      if (state === 'paired-paused') add('paused', now);
    }
    const failed = state === 'failed';
    const errors = failed || params.has('errors') ? 1 : 0;
    if (errors) add('error', now, {
      phase: 'apply', path: 'Design/Proof.png', message: 'Could not read the file', side: 'source', action: 'read',
    });
    if (state === 'paused') add('paused', now);
    if (failed || state === 'done') {
      const items_done = failed ? 18 : 28;
      const bytes_done = (failed ? 232 : 350) * MiB;
      add('phase_end', now, { ...counts, status: failed ? 'failed' : 'completed', items_done, bytes_done });
      add('summary', now, {
        done: items_done - errors, skipped: 0, errors, bytes_done, elapsed_ms: 20_000, paused_ms: 0, cancelled: false,
      });
    }
    return events;
  }

  const pathInfo = path => path?.startsWith('ssh://')
    ? { readiness: 'deferred', exists: null, is_dir: null, has_marker: null }
    : { readiness: path ? 'ready' : 'empty', exists: !!path, is_dir: !!path, has_marker: !!path };
  function read(command, args) {
    switch (command) {
      case 'plugin:event|listen': return args.handler;
      case 'plugin:event|unlisten':
      case 'plugin:webview|set_webview_zoom':
      case 'plugin:window|set_title':
      case 'plugin:window|set_progress_bar':
      case 'report_progress_window_mounted': return;
      case 'plugin:app|version': return '0.9.0';
      case 'replay_apply_events': return replayProgress();
      case 'replay_compare_events': return [];
      case 'list_jobs': return jobs;
      case 'jobs_dir': return '/Preview/Jobs';
      case 'get_job': {
        const { name, config_revision, is_peer_job, ssh_checks, ...job } = jobs.find(entry => entry.name === args.name);
        return { name, job_id: job.job_id, job, peer_link: null, config_revision };
      }
      case 'default_job': return defaults;
      case 'job_file_schema': return { on_disk: 5, current: 5 };
      case 'junk_presets': return [];
      case 'inspect_paths': return {
        source: pathInfo(args.source), target: pathInfo(args.target), warnings: [],
        notes: args.target?.startsWith('ssh://') ? [workspaceSample.sshTargetNote] : [],
      };
      case 'latest_run_records': return records.map(record => ({ job_id: record.subject.binding.job_id, record }));
      case 'log_runs': return records.filter(r => !args.jobId || args.jobId === r.subject.binding.job_id);
      case 'log_artifact': return [];
      case 'recovery_transfers': {
        const item = {
          receipt: 'transfer-a', updated_ms: now, job: 'Studio library', job_id: 'studio-0', target_index: 0, side: 'target', status: 'checkpoint',
          destination: 'ssh://studio/srv/Audio', stage: 'Audio/.syncdash.tmp.Session.9b4d', path: 'Audio/Session 09.wav',
          confirmed: 24 * MiB, size: 64 * MiB, staged_bytes: args.check ? 26 * MiB : null, note: null,
        };
        return { total: 3, items: args.offset === 0 ? [item, {
          ...item, path: 'Exports/' + 'abcdefgh'.repeat(18) + '.mov', status: 'rejected', receipt: 'rejected-b',
        }] : [{ ...item, receipt: 'rejected-c', path: null, confirmed: null, size: null, status: 'unreadable',
          note: 'The receipt is unreadable.', stage: null, job: null, destination: null, side: null }] };
      }
      case 'connection_timeline': return {
        total: 2, interruptions: 1, restored: 1, unreadable_lines: 0,
        entries: [
          { ts_ms: now, side: 'target', attempt: 1, delay_ms: 250,
            diagnostic: { state: 'retrying', issue: 'channel_closed', elapsed_ms: 0 } },
          { ts_ms: now + 1270, side: 'target', attempt: 1, delay_ms: null,
            diagnostic: { state: 'restored', issue: 'channel_closed', elapsed_ms: 1270 } },
        ],
      };
      case 'cleanup_policy': return null;
      case 'background_status': return { available: true, resident: false, login: false, paused: false };
      case 'queue_entries': return [];
      case 'undo_runs': return [{ id: 'example-interruption', recorded_ms: now, complete: true, interrupted: true, changes: 2 }];
      case 'preview_cleanup': return {
        approval: 'cleanup-' + args.policy.days, managed_bytes: 500 * MiB, reclaim_bytes: 128 * MiB,
        undo_runs: 2, trash_files: 4, versions: 1, stages: 1, protected: 5, limit_reached: false, examples: ['example-run'],
      };
      case 'inspect_storage': {
        const usage = {
          history_bytes: 62 * MiB, trash_bytes: 200 * MiB, version_bytes: 940 * MiB, stage_count: 0,
          stage_bytes: 0, unmatched_stages: 0, unmatched_examples: [],
        };
        return {
          source: usage, target: { ...usage, stage_count: 2, stage_bytes: 24 * MiB, unmatched_stages: 1,
            unmatched_examples: ['Audio/.syncdash.tmp.unknown'] },
          history: { versions: 28, compacted: 2, eligible: 26 - args.keep, reclaimable_bytes: 14 * MiB,
            repair_side: null, approval: 'verified-' + args.keep },
          missing_stages: 1, missing_examples: ['Audio/Partial.wav'], local_trash_bytes: 321 * MiB,
        };
      }
      case 'shared_history': return {
        total: 2, compacted: 1, repair_needed: false, head: 'example', versions: args.offset > 0 ? [
          { generation: 1, platform: 'macos', recorded_ms: now - 3600_000, files: 1, bytes: 83 * MiB, conflicts: 0 },
        ] : [
          { generation: 2, platform: 'windows', recorded_ms: now, files: 320, bytes: 85 * MiB, conflicts: 2 },
        ],
      };
      case 'probe_connections': return [
        { side: 'source', protocol: 'sftp', host: 'server', connect_ms: 272, folder_ms: 17, issue: null,
          features: { hardlink: false, fsync: false, space_query: false } },
        { side: 'target', protocol: 'ssh', host: 'studio', connect_ms: 420, folder_ms: null, features: null, issue: 'host_key' },
      ];
      case 'autoscan_status': return {
        active: false, generation: 0, job_id: null, job_name: null, config_revision: null, target_index: null,
        interval_secs: null, auto_apply: false, mode: null, detail: '', latest_ticket_id: 0,
        active_ticket: null, pending_trigger: null,
      };
      case 'restore_compare': return restore(args.jobId, args.targetIndex, args.expectedConfigRevision);
      case 'reconcile_compare_workspace': {
        const { job_id, target_index, config_revision } = args.compareIdentity;
        return restore(job_id, target_index, config_revision);
      }
      case 'list_identical': {
        const rows = identical.filter(row => row.path.toLowerCase().includes(args.query.toLowerCase()));
        return { total: rows.length, rows: rows.slice(args.offset, args.offset + args.limit) };
      }
      default: throw new Error('Unsupported visual fixture command: ' + command);
    }
  }

  // These pages read static snapshots. No live events or native callbacks are delivered.
  let listenerId = 0;
  window.isTauri = true;
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label }, currentWebview: { label, windowLabel: label } },
    transformCallback: () => ++listenerId,
    invoke: async (command, args) => structuredClone(read(command, args)),
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
})();
