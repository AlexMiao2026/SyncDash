import { useState } from 'react';
import { RepairPanelController } from './RepairPanelController.tsx';
import { CleanupPanelController } from './CleanupPanelController.tsx';

import { formatLogCount } from '#core/domain/runs/logs.ts';
import { inspectStorage, maintainHistory } from '#core/infrastructure/tauri/commands/logs.ts';
import { humanSize } from '#core/shared/format.ts';
import type { FolderUsage } from '#core/types/generated/FolderUsage.ts';
import type { StorageReport } from '#core/types/generated/StorageReport.ts';
import type { LogPanelProps } from '../model/logPanel.ts';
import { useInspectionRequest } from './useInspectionPage.ts';

function Usage({ title, folder }: { title: string; folder: FolderUsage }) {
  return (
    <article className="check-result">
      <strong>{title}</strong>
      <dl>
        <dt>History and undo records</dt><dd>{humanSize(folder.history_bytes)}</dd>
        <dt>Trash in folder</dt><dd>{humanSize(folder.trash_bytes)}</dd>
        <dt>Versions and restored copies</dt><dd>{humanSize(folder.version_bytes)}</dd>
        <dt>Staged · {formatLogCount(folder.stage_count, 'file')}</dt><dd>{humanSize(folder.stage_bytes)}</dd>
      </dl>
      {folder.unmatched_stages > 0 && <details>
        <summary><b>{formatLogCount(folder.unmatched_stages, 'stage')} without a matching local record</b></summary>
        <p>These files may belong to a different device. They will be kept.</p>
        {folder.unmatched_examples.map(path => <code key={path}>{path}</code>)}
      </details>}
    </article>
  );
}

type Preview = { report: StorageReport; keep: number } | { complete: true };

export function StoragePanelController({ target, busy }: { target: LogPanelProps['storageTarget']; busy: boolean }) {
  const [count, setCount] = useState('10');
  const { data, pending, error, request, clear } = useInspectionRequest<Preview>();
  const keep = Number(count);
  const valid = Number.isSafeInteger(keep) && keep >= 2;
  const report = data && 'report' in data && data.keep === keep ? data.report : null;
  const history = report?.history;
  const approval = history?.approval;
  const repair = history?.repair_side;

  function inspect() {
    if (!target || !valid || pending) return;
    void request(async () => ({ report: await inspectStorage(target.owner, keep), keep }));
  }
  function apply() {
    if (!target?.shared || !approval || pending || !valid) return;
    void request(async () => {
      await maintainHistory(target.owner, keep, approval);
      return { complete: true };
    });
  }

  return (
    <div className="inspection" role="region" aria-label="Storage management" aria-busy={pending}>
      <div className="inspection-title">
        <strong>Storage{target ? ' · ' + target.label : ''}</strong>
        {target && <div className="inspection-actions">
          {target.shared && <label>Keep last{' '}
            <input type="number" className="storage-keep" min={2} step={1} disabled={pending}
              aria-label="History versions to keep" value={count} onChange={event => {
                clear();
                setCount(event.target.value);
              }} /> versions
          </label>}
          <button type="button" className="btn" disabled={!valid || pending} onClick={inspect}>Inspect folders</button>
        </div>}
      </div>
      <p role="status">{error || (pending ? 'Checking both folders…'
        : !target ? 'Select a saved job with two directly accessible folders.'
          : !valid ? 'Keep at least two complete versions. Enter a whole number.'
            : data && 'complete' in data ? 'History maintenance complete. Run Compare again before applying file changes.'
              : target.shared ? 'History compaction keeps recovery files and transfers. Manage those separately below.'
                : 'Inspect both folders for file versions, trash and unfinished transfers.')}</p>
      {report && history && <>
        {target?.shared && <article className="check-result storage-preview" aria-live="polite">
          <div>
            <strong>{repair ? 'Restore missing history on the ' + repair
              : formatLogCount(history.eligible, 'older version') + ' · ' + humanSize(history.reclaimable_bytes) + ' reclaimable'}</strong>
            <p>{repair ? 'Both preparation records match. Only the missing history will be written. Synced files stay unchanged.'
              : formatLogCount(history.versions - history.compacted, 'full version') + '. Each compacted version keeps its identifier for offline devices.'}</p>
          </div>
          {approval && <button type="button" className="btn" onClick={apply} disabled={pending}>
            {repair ? 'Apply history repair' : 'Compact history'}
          </button>}
        </article>}
        <div className="storage-grid">
          <Usage title="Source" folder={report.source} />
          <Usage title="Target" folder={report.target} />
        </div>
        <p>Local SyncDash trash across all jobs · {humanSize(report.local_trash_bytes)}</p>
        {report.missing_stages > 0 && <details>
          <summary><b>{formatLogCount(report.missing_stages, 'record')} with {report.missing_stages === 1 ? 'a missing stage' : 'missing stages'}</b></summary>
          {report.missing_examples.map((path, i) => <code key={i}>{path}</code>)}
        </details>}
      </>}
      {target && <RepairPanelController key={JSON.stringify(target.owner)} target={target.owner} busy={busy || pending} onApplied={clear} />}
      {target && <CleanupPanelController target={target.owner} busy={busy || pending} onApplied={clear} />}
    </div>
  );
}
