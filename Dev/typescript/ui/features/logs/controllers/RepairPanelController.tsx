import { applyRepair, previewRepair } from '#core/infrastructure/tauri/commands/cleanup.ts';
import type { InspectionTarget } from '#core/types/generated/InspectionTarget.ts';
import type { RepairPreview } from '#core/types/generated/RepairPreview.ts';
import { useInspectionRequest } from './useInspectionPage.ts';

type Props = { target: InspectionTarget; busy: boolean; onApplied: () => void };

export function RepairPanelController({ target, busy, onApplied }: Props) {
  const { data, pending, error, request } = useInspectionRequest<{ report: RepairPreview; applied: boolean }>();
  const report = data?.report;
  const disabled = busy || pending;
  function inspect() {
    void request(async () => ({ report: await previewRepair(target), applied: false }));
  }
  function apply() {
    const approval = report?.approval;
    if (disabled || !approval || data?.applied) return;
    void request(async () => {
      const result = await applyRepair(target, approval);
      onApplied();
      return { report: result, applied: true };
    });
  }

  return <details className="cleanup-panel">
    <summary><b>Repair recovery storage</b></summary>
    <p>Check version indexes and retained files. Only verified local indexes can be repaired.
      Unreferenced backups may belong to other jobs and will stay in place.</p>
    <div className="maintenance-form">
      <button className="btn" type="button" disabled={disabled} onClick={inspect}>Inspect recovery files</button>
      {report?.approval && !data?.applied && <button className="btn" type="button" disabled={disabled} onClick={apply}>
        {report.interrupted_cleanup ? 'Apply repair and archive cleanup record' : 'Apply index repair'}</button>}
    </div>
    <p role="status">{error || (pending ? 'Checking recovery files…' : data?.applied ? 'Repair complete. Backup files were preserved.' : '')}</p>
    {report && <div className="check-result">
      <p>{report.indexes} index entries {data?.applied ? 'repaired' : 'to repair'} · {report.unreferenced} unreferenced groups · {report.protected} protected</p>
      {report.interrupted_cleanup && <p>{data?.applied ? 'Cleanup record archived.' : 'An interrupted cleanup record will be archived. No deletion will resume.'}</p>}
      {report.examples.map(path => <code key={path}>{path}</code>)}
    </div>}
  </details>;
}
