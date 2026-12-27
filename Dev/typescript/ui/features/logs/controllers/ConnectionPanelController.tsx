import { useCallback } from 'react';
import { connectionTimeline, probeConnections } from '#core/infrastructure/tauri/commands/logs.ts';
import { Incident, Check } from '../components/ConnectionDetails.tsx';
import { formatCount } from '#core/shared/format.ts';
import type { ConnectionCheck } from '#core/types/generated/ConnectionCheck.ts';
import type { InspectionTarget } from '#core/types/generated/InspectionTarget.ts';
import type { RunRecord } from '#core/types/generated/RunRecord.ts';

import { useInspectionPage, useInspectionRequest } from './useInspectionPage.ts';
import { formatLogCount } from '#core/domain/runs/logs.ts';
import { InspectionControls } from '../components/InspectionControls.tsx';

function Timeline({ recordId }: { recordId: string }) {
  const load = useCallback((offset: number) => connectionTimeline(recordId, offset), [recordId]);
  const { data, error, pending, navigation } = useInspectionPage(load);
  return (
    <>
      <div className="inspection-title">
        <strong>Selected run</strong>
        <InspectionControls {...navigation(data?.entries.length ?? 0)} />
      </div>
      <p role="status">{error || (pending ? 'Reading connection events…' : data?.total
        ? formatLogCount(data.interruptions, 'interruption') + ' · ' + formatCount(data.restored) + ' restored'
        : 'No reconnect events recorded for this run.')}</p>
      {!!data?.unreadable_lines && <p>Incomplete or unreadable log lines skipped · {formatCount(data.unreadable_lines)}</p>}
      {data?.entries.map((event, index) => <Incident event={event} key={index} />)}
    </>
  );
}

export function ConnectionPanelController({ target, run }: {
  target: InspectionTarget | null;
  run: RunRecord | undefined;
}) {
  const probe = useInspectionRequest<ConnectionCheck[]>();
  return (
    <div className="inspection" role="region" aria-label="Connection diagnostics">
      <div className="inspection-title">
        <strong>Connection diagnostics</strong>
        {target && <div className="inspection-actions">
          <button className="btn" type="button" disabled={probe.pending}
            onClick={() => { void probe.request(() => probeConnections(target)); }}>Test connection</button>
        </div>}
      </div>
      <p>{target ? 'Test the current job’s SSH folders without writing any files.'
        : 'Select an SSH or SFTP job to test the connection.'}</p>
      <div role="status" aria-busy={probe.pending}>
        {probe.pending ? <p>Connecting…</p> : probe.error ? <p>{probe.error}</p>
          : probe.data?.map(check => <Check key={check.side} check={check} />)}
      </div>
      {run?.artifacts.kind === 'directory' ? <Timeline key={run.record_id} recordId={run.record_id} />
        : <p>{run ? 'This run has no detailed connection history.' : 'No run selected.'}</p>}
    </div>
  );
}
