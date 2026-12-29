import { useEffect, useState } from 'react';

import { formatLogCount } from '#core/domain/runs/logs.ts';
import { applyCleanup, cleanupPolicy, disableCleanup, previewCleanup } from '#core/infrastructure/tauri/commands/cleanup.ts';
import { humanSize } from '#core/shared/format.ts';
import type { CleanupPolicy } from '#core/types/generated/CleanupPolicy.ts';
import type { CleanupPreview } from '#core/types/generated/CleanupPreview.ts';
import type { InspectionTarget } from '#core/types/generated/InspectionTarget.ts';
import { useInspectionRequest } from './useInspectionPage.ts';

type Props = { target: InspectionTarget; busy: boolean; onApplied: () => void };
type Result = { complete: boolean; report: CleanupPreview; policy: CleanupPolicy } | { disabled: true };
const validNumber = (value: string, max: number) => /^\d+$/.test(value) && Number(value) <= max;

export function CleanupPanelController({ target, busy, onApplied }: Props) {
  const [days, setDays] = useState('30');
  const [limit, setLimit] = useState('0');
  const [keep, setKeep] = useState('5');
  const [automatic, setAutomatic] = useState(false);
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [loadError, setLoadError] = useState('');
  const { pending, data, request, error, clear } = useInspectionRequest<Result>();
  const { job_id, config_revision, target_index } = target;
  useEffect(() => {
    let disposed = false;
    void cleanupPolicy({ job_id, config_revision, target_index }).then(policy => {
      if (disposed) return;
      setEnabled(Boolean(policy));
      if (policy) {
        setDays(String(policy.days));
        setLimit(String(policy.max_mib));
        setKeep(String(policy.keep_latest));
        setAutomatic(policy.automatic);
      }
    }).catch(failure => {
      if (!disposed) setLoadError(String(failure));
    });
    return () => { disposed = true; };
  }, [job_id, config_revision, target_index]);

  const policy: CleanupPolicy = { days: Number(days), max_mib: Number(limit), keep_latest: Number(keep), automatic };
  const valid = validNumber(days, 36_500) && validNumber(limit, 4_294_967_295) && validNumber(keep, 100_000)
    && policy.keep_latest > 0 && (policy.days > 0 || policy.max_mib > 0);
  const disabled = pending || busy || enabled === null;
  const result = data && 'report' in data ? data : null;
  function preview() {
    if (!valid || disabled) return;
    void request(async () => ({ complete: false, policy, report: await previewCleanup(target, policy) }));
  }
  function apply() {
    if (!result || result.complete || !valid || disabled) return;
    void request(async () => {
      const report = await applyCleanup(target, result.policy, result.report.approval);
      setEnabled(result.policy.automatic);
      onApplied();
      return { complete: true, policy: result.policy, report };
    });
  }
  function disable() {
    void request(async () => {
      await disableCleanup(target);
      setAutomatic(false);
      setEnabled(false);
      setLoadError('');
      return { disabled: true };
    });
  }

  return <details className="cleanup-panel">
    <summary><b>Recovery storage</b>
      <span>{loadError ? 'Policy unavailable' : enabled === null ? 'Reading policy…' : enabled ? 'Automatic cleanup on' : 'Automatic cleanup off'}</span>
    </summary>
    <div className="maintenance-form">
      <label>Keep for <input type="number" min={0} max={36_500} className="storage-keep" value={days}
        disabled={disabled} onChange={event => { clear(); setDays(event.currentTarget.value); }} /> days</label>
      <label>Limit <input type="number" min={0} max={4_294_967_295} className="storage-keep" value={limit}
        disabled={disabled} onChange={event => { clear(); setLimit(event.currentTarget.value); }} /> MiB</label>
      <label>Protect latest <input type="number" min={1} max={100_000} className="storage-keep" value={keep}
        disabled={disabled} onChange={event => { clear(); setKeep(event.currentTarget.value); }} /> runs</label>
      <label><input type="checkbox" checked={automatic} disabled={disabled}
        onChange={event => { clear(); setAutomatic(event.currentTarget.checked); }} /> Automatic cleanup</label>
      <button type="button" className="btn" disabled={disabled || !valid} onClick={preview}>Preview cleanup</button>
      {(enabled || loadError) && <button type="button" className="btn" onClick={disable} disabled={pending}>Turn off automatic cleanup</button>}
    </div>
    <p>Set days or MiB to 0 to turn off that limit. The oldest runs go first when either limit is reached.
      Automatic cleanup runs on this device after successful syncs. Active transfers and interrupted undo records stay protected.</p>
    <p role="status">{error || loadError || (pending ? 'Checking recovery storage…' : !valid
      ? 'Use whole numbers, set at least one limit and keep at least one run.'
      : data && 'disabled' in data ? 'Automatic cleanup disabled.' : '')}</p>
    {result && <article className="check-result storage-preview" aria-live="polite">
      <div>
        <strong>{humanSize(result.report.reclaim_bytes)} {result.complete ? 'freed' : 'reclaimable'}
          {' · '}{humanSize(result.report.managed_bytes)} managed before cleanup</strong>
        <p>{formatLogCount(result.report.undo_runs, 'undo record')} · {formatLogCount(result.report.trash_files, 'trash file')}
          {' · '}{formatLogCount(result.report.versions, 'version')} · {formatLogCount(result.report.stages, 'rejected stage')}
          {' · '}{result.report.protected} protected</p>
        {result.report.limit_reached && <p>Protected files keep usage above your limit.</p>}
        {!result.complete && <p>Removal is permanent. {result.policy.automatic
          ? 'Apply also enables this policy for future successful syncs.'
          : enabled ? 'Apply also turns off automatic cleanup.' : 'This cleanup runs once.'}</p>}
        {result.report.examples.length > 0 && <details>
          <summary><b>Recovery record IDs · up to five</b></summary>
          {result.report.examples.map(id => <code key={id}>{id}</code>)}
        </details>}
      </div>
      {!result.complete && <button type="button" className="btn primary" onClick={apply} disabled={disabled}>
        {result.policy.automatic ? 'Apply and enable cleanup' : 'Apply cleanup'}
      </button>}
    </article>}
  </details>;
}
