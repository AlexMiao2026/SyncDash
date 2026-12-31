import { useState } from 'react';
import { deleteRatioLabel } from '#core/domain/jobs/deleteRatio.ts';
import { applyBaseline, exportPair, importPair, previewBaseline, previewPair } from '#core/infrastructure/tauri/commands/maintenance.ts';
import { formatCount, humanSize } from '#core/shared/format.ts';
import type { BaselinePreview } from '#core/types/generated/BaselinePreview.ts';
import type { PairPreview } from '#core/types/generated/PairPreview.ts';
import type { LogPanelProps } from '../model/logPanel.ts';
import { useInspectionRequest } from './useInspectionPage.ts';

type Result = { baseline: BaselinePreview } | { pairing: PairPreview } | { code: string } | { message: string };

export function PairingPanelController({ target, busy, onPaired }: {
  target: LogPanelProps['sharedTarget'];
  busy: boolean;
  onPaired: LogPanelProps['onPaired'];
}) {
  const [name, setName] = useState('');
  const [host, setHost] = useState('');
  const [code, setCode] = useState('');
  const { data, pending, error, request, clear } = useInspectionRequest<Result>();
  const baseline = data && 'baseline' in data ? data.baseline : null;
  const pairing = data && 'pairing' in data ? data.pairing : null;
  const blocked = pending || busy;
  const details = pairing?.job;
  const inputs = [code.trim(), name.trim(), host.trim()] as const;

  function create() {
    if (!pairing || blocked) return;
    void request(async () => {
      const result = await importPair(...inputs, pairing.approval);
      await onPaired(result.name);
      setCode('');
      return { message: `Created “${result.name}”. Select it and run Compare before syncing.` };
    });
  }
  function establish() {
    if (!target || !baseline || blocked) return;
    void request(async () => {
      await applyBaseline(target, baseline.approval);
      return { message: 'Shared baseline saved. No files were synced. You can now show the pairing code.' };
    });
  }
  return (
    <div className="inspection" role="region" aria-label="Paired devices" aria-busy={pending}>
      <div className="inspection-title">
        <strong>Paired devices</strong>
        {target && <div className="inspection-actions">
          <button type="button" className="btn" disabled={blocked}
            onClick={() => void request(async () => ({ code: await exportPair(target) }))}>Show pairing code</button>
          <button type="button" className="btn" disabled={blocked}
            onClick={() => void request(async () => ({ baseline: await previewBaseline(target) }))}>Preview baseline</button>
        </div>}
      </div>
      <p role="status">{error || (pending ? 'Processing the selected request…'
        : data && 'message' in data ? data.message
          : target ? 'Share the current job after its first sync. For matching folders you can create a baseline without copying files.'
            : 'To send a job, select a Sync job with shared history. You can receive a job below.')}</p>
      {data && 'code' in data && <article className="check-result">
        <strong>Copy this code to the other device</strong>
        <p>It contains folder names, sync rules and the shared version. Only share it with a trusted device.</p>
        <textarea className="pair-code" readOnly aria-label="Exported pairing code" rows={3} value={data.code}
          onFocus={event => event.currentTarget.select()} />
      </article>}
      {baseline && <article className="check-result storage-preview">
        <div>
          <strong>{formatCount(baseline.files)} matching files · {humanSize(baseline.bytes)} · {formatCount(baseline.excluded)} excluded entries</strong>
          <p>Write only the shared history and local archive. This stops AutoScan for the job and expires its previous Compare.</p>
        </div>
        <button type="button" className="btn primary" disabled={blocked} onClick={establish}>Apply baseline</button>
      </article>}
      <strong>Receive a job</strong>
      <p>Paste a code from a trusted device. Enter the SSH alias for connecting back to that device. Review is offline.</p>
      <div className="maintenance-form">
        <textarea rows={2} placeholder="Pairing code" aria-label="Pairing code" value={code} disabled={pending}
          spellCheck={false} onChange={event => { clear(); setCode(event.target.value); }} />
        <input placeholder="New job name" aria-label="New job name" value={name} disabled={pending}
          onChange={event => { clear(); setName(event.target.value); }} />
        <input placeholder="ssh://mac" aria-label="Return SSH host" value={host} disabled={pending}
          spellCheck={false} onChange={event => { clear(); setHost(event.target.value); }} />
        <button type="button" className="btn" disabled={blocked || inputs.some(value => !value)}
          onClick={() => void request(async () => ({ pairing: await previewPair(...inputs) }))}>Review job</button>
      </div>
      {pairing && details && <article className="check-result">
        <div className="inspection-title">
          <strong>{pairing.name} · Two-way sync · Report conflicts</strong>
          <button type="button" className="btn primary" disabled={blocked} onClick={create}>Create job</button>
        </div>
        <code>{details.source} → {details.targets[0]}</code>
        <p>Shared version · {pairing.head}</p>
        <p>Creation checks both folder identities and the shared version{pairing.helper ? ', including SSH helper compatibility' : ''}. AutoScan and automatic Apply stay off.</p>
        <details open>
          <summary><b>Rules and local archive</b></summary>
          <p>Include · {details.include.join(', ') || '*'}</p>
          <p>Exclude · {details.exclude.join(', ') || 'None'}</p>
          <p>Removable exclusions · {details.deletable.join(', ') || 'None'}</p>
          <p>Case {details.case_sensitive ? 'sensitive' : 'insensitive'} · Links {details.symlinks} · Permissions {details.sync_mode ? 'on' : 'off'} · Versioning {details.versioning ? 'on' : 'off'}</p>
          <p>Folder markers {details.require_marker ? 'required' : 'optional'} · Write verification {details.verify_writes ? 'on' : 'off'} · Flush {details.fsync ? 'on' : 'off'} · Delta {details.delta ? 'on' : 'off'}</p>
          <p>Free space reserve {details.min_free_pct * 100}% · Deletion warning {deleteRatioLabel(details.max_delete_ratio)}</p>
          <code>{details.archive}</code>
        </details>
      </article>}
    </div>
  );
}
