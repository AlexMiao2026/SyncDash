import type { Phase } from '#core/types/generated/Phase.ts';
import type { RunEventDto } from '#core/types/generated/RunEventDto.ts';

/** The generated envelope retains ProgressEvent's kind discriminator for variant-specific fields. */
export type RunEventEnvelope = RunEventDto;

/** The terminal event of a run. Every apply emits exactly one. */
export type RunSummaryEvent = Extract<RunEventDto, { kind: 'summary' }>;

export type RunCountedEvent = Extract<RunEventDto, { items_total: number }>;

export function isCountedEvent(event: RunEventEnvelope): event is RunCountedEvent {
  return event.kind === 'phase_start' || event.kind === 'totals'
    || event.kind === 'progress' || event.kind === 'phase_end';
}

export function eventPhase(event: RunEventEnvelope): Phase | undefined {
  return 'phase' in event ? event.phase : undefined;
}

export function eventLabel(event: RunEventEnvelope): string | null | undefined {
  return 'label' in event ? event.label : undefined;
}
export function mergeRunEventReplay(
  replay: RunEventEnvelope[],
  queued: RunEventEnvelope[],
): RunEventEnvelope[] {
  const ordered = [...replay, ...queued]
    .sort((left, right) => left.sequence - right.sequence);
  return ordered.filter((event, index) => (
    index === 0 || event.sequence !== ordered[index - 1].sequence
  ));
}
