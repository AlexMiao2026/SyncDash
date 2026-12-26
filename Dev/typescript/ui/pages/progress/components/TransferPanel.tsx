import type { RunState } from '#core/application/progress/runstate.ts';
import {
  type FileTransfer,
  terminalTransfer,
  transferRate,
} from '#core/application/progress/transfers.ts';
import { formatCount, humanByteRate, humanDuration, humanSize } from '#core/shared/format.ts';
import type { TransferState } from '#core/types/generated/TransferState.ts';

const states: Record<TransferState, string> = {
  preparing: 'Preparing',
  matching: 'Matching blocks',
  transferring: 'Transferring',
  verifying: 'Verifying',
  publishing: 'Publishing',
  complete: 'Complete',
  failed: 'Failed',
  stopped: 'Stopped',
};
const directions = { upload: '↑ Upload', download: '↓ Download', relay: '↔ Relay' };
const payloads = { upload: 'Sent', download: 'Received', relay: 'Relayed' };

function TransferRow({ file, run, now }: { file: FileTransfer; run: RunState; now: number }) {
  const { latest } = file;
  const { path, side, direction, state, size, position, resumed_at: offset } = latest;
  const remote = direction === 'upload' ? side : side === 'target' ? 'source' : 'target';
  const active = !terminalTransfer(state) && run.running;
  const disconnected = active && (direction === 'relay'
    ? run.transfers.retries.size > 0
    : run.transfers.retries.has(remote));
  const paused = active && !!run.pausedSince;
  const waiting = disconnected || paused;
  const rate = !waiting && active ? transferRate(file, now) : null;
  const resumeText = offset === null ? '' : 'Resumed at byte ' + formatCount(offset);

  return (
    <details className={'transfer ' + (waiting ? 'waiting' : state)}>
      <summary>
        <span className="transfer-title">
          <strong className="transfer-direction">{directions[direction]}</strong>
          <bdi className="transfer-path" dir="rtl" title={path}>{'\u200e' + path}</bdi>
          <span className="transfer-state">
            {paused ? 'Paused' : disconnected ? 'Reconnecting' : states[state]}
          </span>
        </span>
        <progress aria-label={'File progress for ' + path} value={position} max={size} />
        <span className="transfer-metrics">
          <span className="transfer-amount">{humanSize(position)} / {humanSize(size)}</span>
          {offset !== null && (
            <span className="transfer-resume" title={resumeText}>Resumed at {humanSize(offset)}</span>
          )}
          {rate && (
            <span className="transfer-speed" title="New file data per second and estimated file time left">
              {humanByteRate(rate.bytesPerSecond)} · {humanDuration(Math.max(1000, rate.remainingMs))} left
            </span>
          )}
        </span>
      </summary>
      <div className="transfer-detail">
        <bdi className="transfer-fullpath">{path}</bdi>
        <span className="transfer-payload" title="New file data this run, excluding retries and protocol overhead">
          {payloads[direction]} {humanSize(latest.payload)}
        </span>
        <span className="transfer-reused">Reused {humanSize(latest.reused)}</span>
        {resumeText && <span className="transfer-offset">{resumeText}</span>}
      </div>
    </details>
  );
}

export function TransferPanel({ run }: { run: RunState }) {
  const { files, retries } = run.transfers;
  if (!files.size && !retries.size) return null;
  const now = Date.now();
  return (
    <section className="transfers" aria-label="SSH transfers">
      {Array.from(retries.values(), (retry) => {
        const delay = Math.ceil((retry.ts_ms + (retry.delay_ms ?? 0) - now) / 1000);
        return (
          <div className="reconnect-note" key={retry.side} role="status">
            SSH disconnected ({retry.side}) · Retry {retry.attempt}
            {delay > 0 ? ' in ' + delay + 's' : ' in progress…'}
          </div>
        );
      })}
      {Array.from(files, ([key, file]) => (
        <TransferRow key={key} file={file} run={run} now={now} />
      ))}
    </section>
  );
}
