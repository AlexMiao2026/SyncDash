import { recoveryTransfers } from '#core/infrastructure/tauri/commands/logs.ts';
import { formatLogCount } from '#core/domain/runs/logs.ts';
import type { LogPanelProps } from '../model/logPanel.ts';
import { Receipt } from '../components/Receipt.tsx';

import { useInspectionPage } from './useInspectionPage.ts';
import { InspectionControls } from '../components/InspectionControls.tsx';

export function RecoveryPanelController({ target, recoveryAction }: Pick<LogPanelProps, 'target' | 'recoveryAction'>) {
  const page = useInspectionPage(recoveryTransfers);
  const rows = page.data?.items ?? [];
  return (
    <div className="inspection" role="region" aria-label="Transfer recovery" aria-busy={page.pending}>
      <div className="inspection-title">
        <strong>Transfer recovery</strong>
        <div className="inspection-actions">
          <InspectionControls {...page.navigation(rows.length)} />
          {target && <button className="btn" type="button" disabled={page.pending || !rows.length}
            title="Connect to the selected job and check the staged sizes on this page"
            onClick={() => page.read(target)}>Check sizes</button>}
        </div>
      </div>
      <p role="status">{page.error || (page.pending ? 'Checking transfers…'
        : 'All jobs on this device · ' + formatLogCount(page.data?.total ?? 0, 'record'))}</p>
      {page.data && (!page.data.total
        ? <p>No saved SSH transfers on this device.</p>
        : <p>Keep partial files in place. On the original device, run Compare, review the changes
          and choose Apply. SyncDash verifies the bytes before resuming.</p>)}
      {page.data && page.data.total > 0 && !target && <p>Select an SSH or SFTP job to check staged sizes.</p>}
      {rows.map((item) => <Receipt key={item.receipt} item={item} action={recoveryAction(item)} />)}
    </div>
  );
}
