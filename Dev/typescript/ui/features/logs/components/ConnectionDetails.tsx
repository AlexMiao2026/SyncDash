import { SSH_GUIDANCE } from '#core/domain/runs/connections.ts';
import { formatCount, formatLogTimestamp } from '#core/shared/format.ts';
import type { ConnectionCheck } from '#core/types/generated/ConnectionCheck.ts';
import type { ConnectionEntry } from '#core/types/generated/ConnectionEntry.ts';

const outcome = {
  retrying: 'Retrying', restored: 'Reconnected', stopped: 'Reconnect stopped', blocked: 'Reconnect blocked',
};

export function Incident({ event }: { event: ConnectionEntry }) {
  const { attempt, diagnostic, delay_ms } = event;
  const state = diagnostic?.state ?? (delay_ms === null ? 'restored' : 'retrying');
  const guidance = diagnostic && SSH_GUIDANCE[diagnostic.issue];
  return (
    <details>
      <summary>
        <b>{outcome[state]}{guidance && state !== 'restored' && ' · ' + guidance[0]}</b>
        <span>{formatLogTimestamp(event.ts_ms)} · {event.side} · Attempt {formatCount(attempt)}</span>
      </summary>
      <p>{delay_ms !== null && 'Retry after ' + formatCount(delay_ms) + ' ms. '}
        {diagnostic && formatCount(diagnostic.elapsed_ms) + ' ms since retries began.'}</p>
      <p>{state === 'restored' ? 'The SSH connection was restored.' :
        guidance?.[1] ?? 'This run did not record a cause.'}</p>
    </details>
  );
}

export function Check({ check }: { check: ConnectionCheck }) {
  const issue = check.issue && SSH_GUIDANCE[check.issue];
  return (
    <div className="check-result">
      <b>{check.host} · {check.side} · {check.protocol.toUpperCase()} · {issue?.[0] ?? 'Folder available'}</b>
      <p>Connection {formatCount(check.connect_ms)} ms
        {check.folder_ms !== null && ' · Folder check ' + formatCount(check.folder_ms) + ' ms'}</p>
      {check.features && <>
        <p>Hard links {check.features.hardlink ? 'available' : 'unavailable'}
          {' · File flush ' + (check.features.fsync ? 'available' : 'unavailable')}
          {' · Space checks ' + (check.features.space_query ? 'available' : 'unavailable')}</p>
        {!check.features.hardlink && <p>Apply needs hard links to lock both folders.</p>}
        {!check.features.fsync && <p>Shared history and uploads with fsync enabled need file flush support.</p>}
      </>}
      {issue && <p>{issue[1]}</p>}
    </div>
  );
}
