import { newTransfers, type Transfers } from './transfers.ts';
import type { RunSummaryEvent } from '#core/domain/runs/runEvents.ts';
import type { RunEventEnvelope } from '#core/domain/runs/runEvents.ts';
import type { Phase } from '#core/types/generated/Phase.ts';
import type { PhaseStatus } from '#core/types/generated/PhaseStatus.ts';

export type RunPhase = Phase;
export type RunProgressEvent = RunEventEnvelope;

export const PHASE_LABELS: Record<RunPhase, string> = {
  'scan-source': 'Scan source',
  'scan-target': 'Scan target',
  'compare': 'Compare',
  'apply': 'Sync',
  'pack': 'Pack',
  'ship': 'Transfer',
  'refresh': 'Refresh archive',
  'archive': 'Save archive',
};

export interface ProgressRateSample {
  activeElapsedMs: number;
  bytesDone: number;
  itemsDone: number;
}

export interface ProgressStage {
  phase: RunPhase;
  detail: string;
  active: boolean;
  done: boolean;
  failed?: boolean;
  cancelled?: boolean;
}

export interface ProgressIssue {
  path: string;
  action: string;
  side: string;
  message: string;
  warning: boolean;
}

export function startStage(stage: ProgressStage): void {
  stage.active = true;
  stage.done = false;
}

export function endStage(stage: ProgressStage, status: PhaseStatus | undefined): void {
  stage.active = false;
  stage.failed = !!stage.failed || status === 'failed';
  stage.cancelled = !!stage.cancelled || status === 'cancelled';
  stage.done = status === 'completed' && !stage.failed && !stage.cancelled;
}

export interface RunState {
  runId: number;
  running: boolean;
  startedAtMs: number;
  pausedMs: number;
  pausedSince: number;
  phase: RunPhase | null;
  applying: boolean;
  totals: { items: number; bytes: number };
  completed: { items: number; bytes: number };
  samples: ProgressRateSample[];
  rateSinceMs: number;
  transfers: Transfers;
  currentPath: string;
  stages: ProgressStage[];
  errors: ProgressIssue[];
  warningCount: number;
  summary: RunSummaryEvent | null;
  closeAfterStop: boolean;
}

export function newRunState(runId = -1, startedAtMs = 0): RunState {
  return {
    runId,
    running: runId >= 0,
    startedAtMs,
    pausedMs: 0,
    pausedSince: 0,
    phase: null,
    applying: false,
    totals: { items: 0, bytes: 0 },
    completed: { items: 0, bytes: 0 },
    samples: [],
    rateSinceMs: 0,
    transfers: newTransfers(),
    currentPath: '',
    stages: [],
    errors: [],
    warningCount: 0,
    summary: null,
    closeAfterStop: false,
  };
}

export function recordProgressIssue(state: RunState, issue: ProgressIssue): void {
  state.errors.push(issue);
  if (issue.warning) state.warningCount += 1;
}

export function progressClockRunning(state: RunState): boolean {
  return state.running && !state.pausedSince;
}

function eventElapsedMs(state: RunState, timestampMs: number): number {
  const until = state.pausedSince ? Math.min(timestampMs, state.pausedSince) : timestampMs;
  return Math.max(0, until - state.startedAtMs - (state.summary?.paused_ms ?? state.pausedMs));
}

export function activeElapsedMs(state: RunState, timestampMs = Date.now()): number {
  // Rust's elapsed_ms includes preparation before the first event. Keep every chart point on
  // the event timeline, even at Summary. Worker timestamps can arrive out of order.
  const elapsed = eventElapsedMs(state, state.summary?.ts_ms ?? timestampMs);
  return Math.max(elapsed, state.samples.at(-1)?.activeElapsedMs ?? 0);
}

export function reconcileProgressPause(
  state: RunState,
  event: Extract<RunProgressEvent, { kind: 'resumed' | 'summary' }>,
): void {
  state.pausedSince = 0;
  const previous = state.pausedMs;
  state.pausedMs = event.paused_ms;
  if (state.pausedMs <= previous) return;
  // Replay can deliver a cumulative pause total after earlier counters. Drop points beyond
  // the corrected clock because the original pause intervals are unavailable.
  const elapsed = eventElapsedMs(state, event.ts_ms);
  while ((state.samples.at(-1)?.activeElapsedMs ?? 0) > elapsed) state.samples.pop();
}

export function completionPercent(state: RunState): number {
  if (state.summary && !state.summary.cancelled && state.summary.errors === 0) return 100;
  const totalWork = state.totals.bytes + state.totals.items;
  if (totalWork <= 0) return 0;
  const rawPercent = Math.max(
    0,
    (state.completed.bytes + state.completed.items) * 100 / totalWork,
  );
  // Byte transfer can reach its total before seal, sync, verification, preservation, and publish.
  if (state.running && !state.summary) return Math.min(99, Math.floor(rawPercent));
  return Math.min(100, rawPercent);
}

export interface ProgressRate {
  bytesPerSecond: number;
  itemsPerSecond: number;
}

export function calculateWindowRate(state: RunState, windowMs: number): ProgressRate | null {
  const { samples } = state;
  if (samples.length < 2 || state.pausedSince || state.transfers.retries.size) return null;
  const latest = samples[samples.length - 1];
  const windowStartMs = latest.activeElapsedMs - windowMs;
  let baseline = samples[0];
  for (let index = samples.length - 2; index >= 0; index--) {
    if (samples[index].activeElapsedMs < state.rateSinceMs) {
      baseline = samples[index + 1];
      break;
    }
    if (samples[index].activeElapsedMs <= windowStartMs) {
      baseline = samples[index];
      break;
    }
  }
  const elapsedMs = latest.activeElapsedMs - baseline.activeElapsedMs;
  if (elapsedMs < 200) return null;
  return {
    bytesPerSecond: (latest.bytesDone - baseline.bytesDone) * 1000 / elapsedMs,
    itemsPerSecond: (latest.itemsDone - baseline.itemsDone) * 1000 / elapsedMs,
  };
}
