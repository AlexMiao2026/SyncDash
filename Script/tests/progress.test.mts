import type { RunSummaryEvent } from '#core/domain/runs/runEvents.ts';
import type { Phase } from '#core/types/generated/Phase.ts';
import assert from 'node:assert/strict';
import test from 'node:test';

import {
  NO_COMPARE_RUN_FAULTS,
  recordCompareFault,
  reduceCompareStages,
} from '#core/domain/compare/compareProgress.ts';
import type { CompareProgressEvent } from '#core/domain/compare/compareProgress.ts';
import { applyTransferEvent, resetTransferRates, transferRate } from '#core/application/progress/transfers.ts';
import type { FileTransfer } from '#core/application/progress/transfers.ts';
import { mergeRunEventReplay } from '#core/domain/runs/runEvents.ts';
import {
  activeElapsedMs,
  calculateWindowRate,
  completionPercent,
  endStage,
  newRunState,
  progressClockRunning,
  reconcileProgressPause,
  recordProgressIssue,
  startStage,
} from '#core/application/progress/runstate.ts';
import type { ProgressStage } from '#core/application/progress/runstate.ts';
import { observeGraphClock } from '#ui/pages/progress/components/graphClock.ts';
import {
  deriveProgressPresentation,
  formatStageProgress,
} from '#ui/pages/progress/model/progressPresentation.ts';

/// The envelope is a discriminated union now, so a fixture cannot claim to be every variant at
/// once. Building it loosely and asserting the shape at the boundary keeps these cases readable
/// without weakening the type the production code sees.
const event = (
  kind: CompareProgressEvent['kind'],
  phase: Phase,
  extra: Record<string, unknown> = {},
): CompareProgressEvent => ({
  sequence: 1, kind, phase, run_id: 1, purpose: 'compare', ts_ms: 1, ...extra,
} as unknown as CompareProgressEvent);

const errorEvent = (extra: Record<string, unknown>): CompareProgressEvent => ({
  sequence: 1, kind: 'error', phase: 'scan-source', run_id: 1, purpose: 'compare', ts_ms: 1,
  path: '', action: 'hash', side: 'source', message: '', ...extra,
} as unknown as CompareProgressEvent);

/// A walk error event restates what the finished plan header carries in full, so counting it here
/// too would show one denied subtree as two problems.
test('walk errors stay out of the run faults the header already reports', () => {
  const faults = recordCompareFault(NO_COMPARE_RUN_FAULTS, errorEvent({
    action: 'walk', message: '2 subtree(s) could not be read',
  }));
  assert.deepEqual(faults, NO_COMPARE_RUN_FAULTS);
});

/// A per-file read failure appears in no header list, and the path it names is the only place the
/// user can learn which file it was.
test('a per-file read failure is retained with its path', () => {
  const faults = recordCompareFault(NO_COMPARE_RUN_FAULTS, errorEvent({
    path: 'a/b.dat', message: 'file changed while content evidence was being read',
  }));
  assert.equal(faults.total, 1);
  assert.equal(faults.retained[0].path, 'a/b.dat');
});

test('an identical repeat still counts but is listed once', () => {
  const one = recordCompareFault(NO_COMPARE_RUN_FAULTS, errorEvent({ path: 'a', message: 'x' }));
  const two = recordCompareFault(one, errorEvent({ path: 'a', message: 'x' }));
  assert.equal(two.total, 2);
  assert.equal(two.retained.length, 1);
});

/// The cap is what makes the count and the list diverge, and the reader is told rather than shown
/// a list that silently stopped.
test('past the retention cap the total keeps counting', () => {
  let faults = NO_COMPARE_RUN_FAULTS;
  for (let index = 0; index < 51; index += 1) {
    faults = recordCompareFault(faults, errorEvent({ path: `f${index}`, message: 'unreadable' }));
  }
  assert.equal(faults.total, 51);
  assert.equal(faults.retained.length, 50);
});

test('parallel scan start does not complete the other scan', () => {
  let stages = reduceCompareStages([], event('phase_start', 'scan-target'));
  stages = reduceCompareStages(stages, event('progress', 'scan-target', {
    items_done: 40, items_total: 100, bytes_done: 400, bytes_total: 1000,
  }));
  stages = reduceCompareStages(stages, event('phase_start', 'scan-source'));

  const target = stages.find((stage) => stage.phase === 'scan-target')!;
  assert.equal(target.active, true);
  assert.equal(target.done, false);
  assert.equal(target.itemsDone, 40);
});

test('only that phase explicit end changes its terminal state', () => {
  let stages = reduceCompareStages([], event('phase_start', 'scan-target'));
  stages = reduceCompareStages(stages, event('phase_start', 'scan-source'));
  stages = reduceCompareStages(stages, event('phase_end', 'scan-target', {
    status: 'completed', items_done: 100, items_total: 100,
  }));

  assert.equal(stages.find((stage) => stage.phase === 'scan-target')!.done, true);
  assert.equal(stages.find((stage) => stage.phase === 'scan-source')!.active, true);

  stages = reduceCompareStages(stages, event('phase_end', 'scan-source', { status: 'failed' }));
  const source = stages.find((stage) => stage.phase === 'scan-source')!;
  assert.equal(source.active, false);
  assert.equal(source.done, false);
  assert.equal(source.failed, true);
});

test('delayed worker snapshots cannot regress a compare row', () => {
  let stages = reduceCompareStages([], event('phase_start', 'scan-source'));
  stages = reduceCompareStages(stages, event('progress', 'scan-source', {
    items_done: 10, items_total: 100, bytes_done: 500, bytes_total: 1000,
  }));
  stages = reduceCompareStages(stages, event('progress', 'scan-source', {
    items_done: 9, items_total: 100, bytes_done: 400, bytes_total: 1000,
  }));

  assert.equal(stages[0].itemsDone, 10);
  assert.equal(stages[0].bytesDone, 500);
});

/// A terminal summary, with every counter the wire type requires.
const summary = (over: Partial<RunSummaryEvent> = {}): RunSummaryEvent => ({
  sequence: 1, kind: 'summary', run_id: 1, ts_ms: Date.now(), purpose: 'apply',
  done: 0, skipped: 0, errors: 0, bytes_done: 0, elapsed_ms: 0, paused_ms: 0, cancelled: false,
  ...over,
});

test('progress keeps every issue and counts warnings separately across renders', () => {
  const run = newRunState(1, 1000);
  for (let i = 0; i < 3000; i++) {
    recordProgressIssue(run, {
      action: 'copy', side: 'target', path: String(i), message: 'offline', warning: i % 3 === 0,
    });
  }
  const { warningCount, errorCount } = deriveProgressPresentation(run, null);
  assert.deepEqual([warningCount, errorCount, run.errors.length], [1000, 2000, 3000]);
  assert.equal(run.errors.at(-1)?.path, '2999');
  assert.equal(deriveProgressPresentation(newRunState(2), null).warningCount, 0);
});

test('Apply time follows event timestamps and freezes during a pause and after Summary', () => {
  assert.equal(progressClockRunning(newRunState()), false);
  const run = newRunState(1, 1000);
  run.applying = true;
  assert.equal(progressClockRunning(run), true);
  assert.equal(activeElapsedMs(run, 2500), 1500);

  run.pausedSince = 3000;
  assert.equal(progressClockRunning(run), false);
  assert.equal(activeElapsedMs(run, 4500), 2000);
  reconcileProgressPause(run, {
    sequence: 3, kind: 'resumed', purpose: 'apply', run_id: 1, ts_ms: 4500, paused_ms: 1500,
  });
  assert.equal(progressClockRunning(run), true);
  assert.equal(activeElapsedMs(run, 5000), 2500);

  run.running = false;
  run.summary = summary({ ts_ms: 5200, elapsed_ms: 4200, paused_ms: 1500 });
  assert.equal(progressClockRunning(run), false);
  assert.equal(activeElapsedMs(run, 60_000), 2700);
  assert.equal(activeElapsedMs(run, 600_000), 2700);
});

test('root preparation counts toward wall duration without adding a flat tail to the graph', () => {
  const run = newRunState(1, 9000);
  run.samples = [
    { activeElapsedMs: 0, bytesDone: 0, itemsDone: 0 },
    { activeElapsedMs: 2000, bytesDone: 4000, itemsDone: 2 },
  ];
  assert.equal(activeElapsedMs(run, 10_400), 2000, 'a late worker timestamp cannot reverse the chart');
  run.running = false;
  run.summary = summary({ ts_ms: 11_000, elapsed_ms: 10_000, done: 2, bytes_done: 4000 });
  run.samples.push({ activeElapsedMs: activeElapsedMs(run), bytesDone: 4000, itemsDone: 2 });
  assert.deepEqual(calculateWindowRate(run, 4000), { bytesPerSecond: 2000, itemsPerSecond: 1 });
  assert.match(deriveProgressPresentation(run, null).summaryStatusText!, /0:10 elapsed/);
});

test('a reconnect during a later pause excludes both the completed and current pauses', () => {
  const run = newRunState(1, 1000);
  reconcileProgressPause(run, {
    sequence: 3, kind: 'resumed', purpose: 'apply', run_id: 1, ts_ms: 5000, paused_ms: 3000,
  });
  run.pausedSince = 7000;
  assert.equal(activeElapsedMs(run, 12_000), 3000);
  reconcileProgressPause(run, {
    sequence: 5, kind: 'resumed', purpose: 'apply', run_id: 1, ts_ms: 12_000, paused_ms: 8000,
  });
  assert.equal(activeElapsedMs(run, 13_000), 4000);
});

test('a cumulative pause after compacted replay discards only samples beyond the corrected time', () => {
  const run = newRunState(1, 1000);
  run.pausedSince = 35_000;
  run.samples = [
    { activeElapsedMs: 1000, bytesDone: 200, itemsDone: 1 },
    { activeElapsedMs: 34_000, bytesDone: 400, itemsDone: 2 },
  ];
  reconcileProgressPause(run, {
    sequence: 8, kind: 'resumed', purpose: 'apply', run_id: 1, ts_ms: 37_000, paused_ms: 32_000,
  });
  assert.equal(activeElapsedMs(run, 37_000), 4000);
  assert.deepEqual(run.samples.map((point) => point.activeElapsedMs), [1000]);
  assert.equal(calculateWindowRate(run, 4000), null);
});

test('progress uses grouped en-US counts, singular units and the full terminal duration', () => {
  const progress = event('progress', 'apply', { items_done: 1792, items_total: 2400, bytes_done: 0 });
  assert.equal(formatStageProgress(progress), '1,792 / 2,400 items · 0 B');
  assert.equal(formatStageProgress(event('progress', 'apply', {
    items_done: 1, items_total: 1, bytes_done: 0,
  })), '1 / 1 item · 0 B');
  const run = newRunState(1, 1000);
  run.running = false;
  run.summary = summary({ ts_ms: 91_000, done: 2399, errors: 1, elapsed_ms: 90_000, paused_ms: 12_000 });
  assert.equal(activeElapsedMs(run), 78_000);
  assert.equal(deriveProgressPresentation(run, null).summaryStatusText,
    'Done — 2,399 applied, 0 skipped, 1 error · 0 B · 1:30 elapsed');
});

test('graph painting stops while hidden and after disposal, with one final static frame', (context) => {
  context.mock.timers.enable({ apis: ['setInterval'] });
  const page = Object.assign(new EventTarget(), { hidden: false });
  const setHidden = (hidden: boolean) => {
    page.hidden = hidden;
    page.dispatchEvent(new Event('visibilitychange'));
  };
  let frames = 0;
  const paint = () => { frames++; };
  const stop = observeGraphClock(page, true, paint);
  context.mock.timers.tick(200);
  assert.equal(frames, 3);
  setHidden(true);
  context.mock.timers.tick(1000);
  assert.equal(frames, 3);
  setHidden(false);
  assert.equal(frames, 4);
  context.mock.timers.tick(100);
  assert.equal(frames, 5);
  stop();

  setHidden(true);
  const stopFinal = observeGraphClock(page, false, paint);
  context.mock.timers.tick(1000);
  assert.equal(frames, 5);
  setHidden(false);
  assert.equal(frames, 6);
  context.mock.timers.tick(1000);
  assert.equal(frames, 6);
  stopFinal();
  setHidden(true);
  setHidden(false);
  assert.equal(frames, 6);
});

test('live progress reserves 100 for a successful Summary', () => {
  const run = newRunState(1, Date.now());
  run.totals = { items: 1, bytes: 1000 };
  run.completed = { items: 0, bytes: 1000 };
  assert.equal(completionPercent(run), 99);

  run.running = false;
  run.summary = summary({ done: 1 });
  assert.equal(completionPercent(run), 100);

  const empty = newRunState(2, Date.now());
  empty.running = false;
  empty.summary = summary({ run_id: 2 });
  assert.equal(completionPercent(empty), 100);
});

test('a repeated phase cannot erase an earlier failure', () => {
  const row: ProgressStage = { phase: 'apply', detail: '', active: true, done: false };
  endStage(row, 'failed');
  startStage(row);
  endStage(row, 'completed');

  assert.equal(row.active, false);
  assert.equal(row.done, false);
  assert.equal(row.failed, true);
});

test('reconnect merges the snapshot with events received during the request exactly once', () => {
  const one = event('phase_start', 'scan-source', { sequence: 1 });
  const two = event('progress', 'scan-source', { sequence: 2, items_done: 1 });
  const three = event('progress', 'scan-source', { sequence: 3, items_done: 2 });

  const merged = mergeRunEventReplay([one, two], [two, three]);

  assert.deepEqual(merged.map((item) => item.sequence), [1, 2, 3]);
});

const transfer: FileTransfer['latest'] = {
  kind: 'transfer', state: 'transferring', direction: 'upload', side: 'target',
  sequence: 14, run_id: 99, purpose: 'apply', ts_ms: 2000, path: 'mix/master.wav',
  size: 50_000_000_000, position: 10_000_000_000, resumed_at: 10_000_000_000,
  payload: 0, reused: 0,
};

test('SSH transfer rates exclude checkpoints and distinguish payload from local block reuse', () => {
  const { transfers } = newRunState(99);
  assert.equal(applyTransferEvent(transfers, transfer), true);
  const second = {
    ...transfer, ts_ms: 3000, position: 20_000_000_000,
    payload: 100_000_000, reused: 9_900_000_000,
  };
  assert.equal(applyTransferEvent(transfers, second), false);
  const active = () => [...transfers.files.values()][0];
  assert.deepEqual(transferRate(active(), 3100), { bytesPerSecond: 100_000_000, remainingMs: 3000 });
  assert.equal(transferRate(active(), 7100), null);
  assert.equal(applyTransferEvent(transfers, { ...second, resumed_at: second.position, ts_ms: 3100 }), true);
  assert.equal(transferRate(active(), 3100), null);
  resetTransferRates(transfers);
  assert.equal(active().samples.length, 0);
  applyTransferEvent(transfers, { ...second, state: 'verifying' });
  assert.equal(transferRate(active(), 3200), null);
});

test('a reconnect clears rate predictions until each root recovers and fresh bytes arrive', () => {
  const state = newRunState(99);
  const { transfers } = state;
  const retry = {
    kind: 'ssh_reconnect', sequence: 10, run_id: 99, purpose: 'apply', ts_ms: 2100,
    side: 'source', attempt: 3, delay_ms: 2500,
  } as const;
  state.samples = [
    { activeElapsedMs: 5, bytesDone: 0, itemsDone: 0 },
    { activeElapsedMs: 2000, bytesDone: 250, itemsDone: 0 },
  ];
  applyTransferEvent(transfers, transfer);
  applyTransferEvent(transfers, retry);
  applyTransferEvent(transfers, { ...retry, side: 'target' });
  applyTransferEvent(transfers, { ...retry, delay_ms: null });
  assert.equal(transfers.retries.size, 1);
  assert.equal(calculateWindowRate(state, 4000), null);
  assert.equal(deriveProgressPresentation(state, null).estimatedTimeRemaining, 'Reconnecting…');
  applyTransferEvent(transfers, { ...retry, side: 'target', delay_ms: null });
  assert.equal(transfers.retries.size, 0);
  state.rateSinceMs = 3000;
  state.samples.push({ activeElapsedMs: 3100, bytesDone: 500, itemsDone: 0 });
  assert.equal(calculateWindowRate(state, 4000), null);
  state.samples.push({ activeElapsedMs: 3600, bytesDone: 1000, itemsDone: 0 });
  assert.equal(calculateWindowRate(state, 4000)?.bytesPerSecond, 1000);
  state.pausedSince = 3700;
  assert.equal(calculateWindowRate(state, 4000), null);
  assert.equal(deriveProgressPresentation(state, null).estimatedTimeRemaining, 'Paused');
});

test('concurrent transfers stay distinct and the last finished file has bounded history', () => {
  const { transfers } = newRunState(99);
  applyTransferEvent(transfers, transfer);
  applyTransferEvent(transfers, { ...transfer, side: 'source', direction: 'download' });
  applyTransferEvent(transfers, { ...transfer, state: 'complete', path: 'first.wav' });
  applyTransferEvent(transfers, { ...transfer, state: 'complete', path: 'last.wav' });
  assert.equal(transfers.files.has('target/first.wav'), false);
  assert.equal(transfers.files.size, 3);
  // Another worker's next tick must leave the last result open for inspection.
  applyTransferEvent(transfers, { ...transfer, ts_ms: 2250, position: transfer.position + 1, payload: 1 });
  assert.equal(transfers.files.get('target/last.wav')?.latest.state, 'complete');
  assert.equal(transfers.files.get('source/mix/master.wav')?.latest.direction, 'download');
  applyTransferEvent(transfers, { ...transfer, state: 'failed' });
  assert.equal(transfers.files.size, 2);
  assert.equal(transfers.files.has('target/last.wav'), false);
  assert.equal(transfers.files.get('target/mix/master.wav')?.latest.state, 'failed');
  assert.equal(newRunState(100).transfers.files.size, 0);
});
