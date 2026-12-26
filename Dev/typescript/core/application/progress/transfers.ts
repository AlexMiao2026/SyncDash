import type { RunEventEnvelope } from '#core/domain/runs/runEvents.ts';

type Snapshot = Extract<RunEventEnvelope, { kind: 'transfer' }>;
type Retry = Extract<RunEventEnvelope, { kind: 'ssh_reconnect' }>;

export interface FileTransfer {
  latest: Snapshot;
  samples: Snapshot[];
}

export interface Transfers {
  files: Map<string, FileTransfer>;
  retries: Map<Retry['side'], Retry>;
}

export function newTransfers(): Transfers {
  return { files: new Map(), retries: new Map() };
}

export function terminalTransfer(state: Snapshot['state']): boolean {
  return state === 'complete' || state === 'failed' || state === 'stopped';
}

export function resetTransferRates(transfers: Transfers) {
  for (const file of transfers.files.values()) file.samples = [];
}

/** A new checkpoint or retry also invalidates the aggregate rate baseline. */
export function applyTransferEvent(transfers: Transfers, event: Snapshot | Retry): boolean {
  const { files, retries } = transfers;
  if (event.kind === 'ssh_reconnect') {
    if (event.delay_ms === null) retries.delete(event.side);
    else retries.set(event.side, event);
    resetTransferRates(transfers);
    return true;
  }

  // Match the desktop replay buffer. One recent result remains inspectable,
  // even for a run with thousands of completed files.
  if (terminalTransfer(event.state)) {
    for (const [key, file] of files) {
      if (terminalTransfer(file.latest.state)) files.delete(key);
    }
  }
  const key = event.side + '/' + event.path;
  const file = files.get(key);
  const previous = file?.latest;
  const samples = file?.samples ?? [];
  if (event.state !== 'transferring' || retries.size) {
    samples.length = 0;
  } else {
    if (previous && (previous.resumed_at !== event.resumed_at
      || previous.ts_ms > event.ts_ms || previous.position > event.position
      || previous.payload > event.payload || event.ts_ms - previous.ts_ms > 4000)) {
      samples.length = 0;
    }
    samples.push(event);
    while (samples.length > 24 || samples[0].ts_ms < event.ts_ms - 4000) samples.shift();
  }
  files.set(key, { latest: event, samples });
  return event.resumed_at !== null && event.resumed_at !== previous?.resumed_at;
}

export function transferRate({ latest, samples }: FileTransfer, nowMs: number) {
  const first = samples[0];
  if (!first || nowMs - latest.ts_ms > 4000 || latest.position >= latest.size) return null;
  const elapsedMs = latest.ts_ms - first.ts_ms;
  const advanced = latest.position - first.position;
  if (elapsedMs < 200 || advanced <= 0) return null;

  // Network speed counts new file bytes only. Local block reuse advances
  // the file's ETA, and a checkpoint contributes to neither rate.
  return {
    bytesPerSecond: Math.round((latest.payload - first.payload) * 1000 / elapsedMs),
    remainingMs: Math.ceil((latest.size - latest.position) * elapsedMs / advanced),
  };
}
