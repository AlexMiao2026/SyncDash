import { useState } from 'react';
import { applyUndo, previewUndo, undoRuns } from '#core/infrastructure/tauri/commands/maintenance.ts';
import { formatCount, humanSize } from '#core/shared/format.ts';
import type { UndoPreview } from '#core/types/generated/UndoPreview.ts';
import type { UndoRun } from '#core/types/generated/UndoRun.ts';
import type { LogPanelProps } from '../model/logPanel.ts';
import { useInspectionRequest } from './useInspectionPage.ts';
import { InspectionControls } from '../components/InspectionControls.tsx';

type Review = { report: UndoPreview; offset: number } | { complete: number };

export function UndoPanelController({ target, busy }: { target: LogPanelProps['storageTarget']; busy: boolean }) {
  const list = useInspectionRequest<{ runs: UndoRun[]; offset: number }>();
  const review = useInspectionRequest<Review>();
  const [selected, setSelected] = useState('');
  const [path, setPath] = useState('');
  const pending = list.pending || review.pending;
  const disabled = pending || busy;
  const runs = list.data?.runs ?? [];
  const run = runs.find(row => row.id === selected);
  const report = review.data && 'report' in review.data ? review.data.report : null;
  const offset = review.data && 'offset' in review.data ? review.data.offset : 0;
  const scope = path || null;

  function read(start = 0) {
    if (!target || disabled) return;
    review.clear();
    setSelected('');
    void list.request(async () => {
      const page = await undoRuns(target.owner, start);
      setSelected(page.find(row => row.complete)?.id ?? '');
      return { runs: page, offset: start };
    });
  }
  function preview(start = 0) {
    if (!target || !run?.complete || disabled) return;
    void review.request(async () => ({
      report: await previewUndo(target.owner, run.id, scope, start), offset: start,
    }));
  }
  function apply() {
    const approval = report?.approval;
    if (!target || !run || !report || !approval || disabled || report.run !== run.id || report.path !== scope) return;
    void review.request(async () => ({
      complete: await applyUndo(target.owner, run.id, scope, approval),
    }));
  }

  return (
    <div className="inspection" role="region" aria-label="Undo a sync" aria-busy={pending}>
      <div className="inspection-title">
        <strong>Undo a sync{target ? ' · ' + target.label : ''}</strong>
        {target && <div className="inspection-actions">
          {!!list.data?.offset && <button type="button" className="btn" disabled={disabled} onClick={() => read(Math.max(0, (list.data?.offset ?? 0) - 100))}>Newer</button>}
          {runs.length === 100 && <button type="button" className="btn" disabled={disabled} onClick={() => read((list.data?.offset ?? 0) + runs.length)}>Older</button>}
          <button type="button" className="btn" disabled={disabled} onClick={() => read()}>Read runs</button>
        </div>}
      </div>
      <p role="status">{list.error || review.error || (pending ? 'Checking both folders and retained files…'
        : !target ? 'Select a saved job with directly accessible folders.'
          : review.data && 'complete' in review.data ? `Undid ${formatCount(review.data.complete)} changes. Run Compare before syncing again.`
            : list.data && !runs.length ? 'No undo records here. Only runs that recorded completed changes can be undone.'
              : 'Choose a run. Leave the path blank for all changes or enter an exact relative file or folder. Later edits are protected.')}</p>
      {runs.length > 0 && <div className="maintenance-form">
        <select aria-label="Sync run to undo" value={selected} disabled={pending} onChange={event => {
          review.clear(); setPath(''); setSelected(event.target.value);
        }}>
          {!selected && <option value="">No complete records</option>}
          {runs.map(item => <option value={item.id} disabled={!item.complete} key={item.id}>
            {new Date(item.recorded_ms).toLocaleString()} · {formatCount(item.changes)} changes{item.interrupted ? ' · Recovered after interruption' : item.complete ? '' : ' · Incomplete'}
          </option>)}
        </select>
        <input type="text" disabled={pending} aria-label="Relative file or folder" placeholder="Whole run"
          value={path} spellCheck={false} onChange={event => { review.clear(); setPath(event.target.value); }} />
        <button type="button" className="btn" disabled={!run || disabled} onClick={() => preview()}>Preview undo</button>
      </div>}
      {report && <>
        <article className="check-result storage-preview">
          <div>
            <strong>{formatCount(report.ready)} ready · {formatCount(report.protected)} protected · {formatCount(report.unchanged)} already undone · {humanSize(report.bytes)}</strong>
            <p>{report.protected ? 'No changes will be made. Narrow the path or resolve the protected items first.'
              : report.ready ? 'Apply covers all preview pages. It stops AutoScan for this job and retains displaced files under .syncdash/restore/.'
                : 'This selection needs no changes.'}</p>
            {report.warnings.map(warning => <p key={warning}>{warning}</p>)}
          </div>
          {report.approval && <button type="button" className="btn primary" disabled={disabled} onClick={apply}>
            Apply undo · {formatCount(report.ready)}
          </button>}
        </article>
        <InspectionControls offset={offset} count={report.rows.length} total={report.ready + report.protected + report.unchanged}
          pending={disabled} refresh={() => preview()} previous={() => preview(Math.max(0, offset - 100))}
          next={() => preview(offset + report.rows.length)} />
        {report.rows.map(row => <div className="undo-row" key={row.side + '/' + row.path}>
          <strong>{row.side === 'source' ? 'Source' : 'Target'} · {row.path}</strong>
          <span>{row.protected ? 'Protected · ' + row.protected : row.unchanged ? 'Already undone' : row.action}</span>
        </div>)}
      </>}
    </div>
  );
}
