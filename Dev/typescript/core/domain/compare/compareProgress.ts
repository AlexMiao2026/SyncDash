import { eventLabel, eventPhase } from '#core/domain/runs/runEvents.ts';
import type { RunEventEnvelope } from '#core/domain/runs/runEvents.ts';

export type CompareProgressEvent = RunEventEnvelope;

export interface CompareStage {
  phase: string;
  label: string;
  itemsDone: number;
  itemsTotal: number;
  bytesDone: number;
  bytesTotal: number;
  rate: number;
  active: boolean;
  done: boolean;
  failed: boolean;
  cancelled: boolean;
}

function createCompareStage(event: CompareProgressEvent): CompareStage {
  return {
    phase: eventPhase(event)!, label: eventLabel(event) ?? '',
    itemsDone: 0, itemsTotal: 0, bytesDone: 0, bytesTotal: 0, rate: 0,
    active: true, done: false, failed: false, cancelled: false,
  };
}

/// Parallel scan phases advance independently.
export function reduceCompareStages(
  previousStages: CompareStage[],
  event: CompareProgressEvent,
  rate = 0,
): CompareStage[] {
  const phase = eventPhase(event);
  if (!phase) return previousStages;
  const current = previousStages.find((stage) => stage.phase === phase) ?? createCompareStage(event);
  let next: CompareStage;
  switch (event.kind) {
    case 'phase_start':
      next = {
        ...current, label: eventLabel(event) ?? current.label,
        itemsDone: 0, itemsTotal: event.items_total ?? 0,
        bytesDone: 0, bytesTotal: event.bytes_total ?? 0, rate: 0,
        active: true, done: false, failed: false, cancelled: false,
      };
      break;
    case 'totals':
      next = {
        ...current,
        itemsDone: event.items_done ?? 0, itemsTotal: event.items_total ?? 0,
        bytesDone: event.bytes_done ?? 0, bytesTotal: event.bytes_total ?? 0, rate: 0,
      };
      break;
    case 'progress':
      next = {
        ...current, label: '',
        itemsDone: Math.max(current.itemsDone, event.items_done ?? 0),
        itemsTotal: Math.max(current.itemsTotal, event.items_total ?? 0),
        bytesDone: Math.max(current.bytesDone, event.bytes_done ?? 0),
        bytesTotal: Math.max(current.bytesTotal, event.bytes_total ?? 0),
        rate: Math.max(0, rate),
      };
      break;
    case 'phase_end':
      next = {
        ...current,
        itemsDone: event.items_done ?? current.itemsDone,
        itemsTotal: event.items_total ?? current.itemsTotal,
        bytesDone: event.bytes_done ?? current.bytesDone,
        bytesTotal: event.bytes_total ?? current.bytesTotal,
        active: false,
        done: event.status === 'completed',
        failed: event.status === 'failed',
        cancelled: event.status === 'cancelled',
      };
      break;
    default:
      return previousStages;
  }
  return previousStages.some((stage) => stage.phase === event.phase)
    ? previousStages.map((stage) => (stage.phase === event.phase ? next : stage))
    : [...previousStages, next];
}

export interface CompareRunFault {
  path: string;
  action: string;
  side: string;
  message: string;
}

/// total includes errors beyond the retained display limit.
export interface CompareRunFaults {
  total: number;
  retained: CompareRunFault[];
}

export const NO_COMPARE_RUN_FAULTS: CompareRunFaults = { total: 0, retained: [] };

const RETAINED_RUN_FAULTS = 50;

/// The plan header covers walk errors. Keep other errors here because only live events name those files.
export function recordCompareFault(
  previous: CompareRunFaults,
  event: CompareProgressEvent,
): CompareRunFaults {
  if (event.kind !== 'error' || event.action === 'walk') return previous;
  const fault: CompareRunFault = {
    path: event.path,
    action: event.action,
    side: event.side,
    message: event.message,
  };
  const known = previous.retained.some((seen) => (
    seen.path === fault.path && seen.action === fault.action && seen.message === fault.message
  ));
  return {
    total: previous.total + 1,
    retained: known || previous.retained.length >= RETAINED_RUN_FAULTS
      ? previous.retained
      : [...previous.retained, fault],
  };
}
