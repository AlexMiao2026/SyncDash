import { useCallback, useEffect, useRef, useState } from 'react';

import { RequestFence } from '#core/application/coordination/requestFence.ts';
import type { BackgroundStatus } from '#core/types/generated/BackgroundStatus.ts';
import { backgroundStatus, setBackground, controlQueuedJob, onQueueChanged, queueEntries, scheduleJob } from '#core/infrastructure/tauri/commands/queue.ts';
import type { QueueAction } from '#core/types/generated/QueueAction.ts';
import type { QueueControl } from '#core/types/generated/QueueControl.ts';
import type { QueueEntry } from '#core/types/generated/QueueEntry.ts';
import type { QueuePriority } from '#core/types/generated/QueuePriority.ts';
import type { QueueStatus } from '#core/types/generated/QueueStatus.ts';
import type { LogPanelProps } from '../model/logPanel.ts';

const states: Record<QueueStatus, string> = {
  waiting: 'Waiting', running: 'Running', review: 'Needs review', paused: 'Paused', completed: 'Completed',
};
const priorities: Record<QueuePriority, string> = { high: 'High', normal: 'Normal', low: 'Low' };
const limit = 525_600;
const validMinutes = (value: string) => /^\d+$/.test(value) && Number(value) <= limit;

function Priority({ value, disabled, set }: { value: QueuePriority; disabled: boolean; set: (priority: QueuePriority) => void }) {
  return <label>Priority{' '}
    <select value={value} disabled={disabled} onChange={event => set(event.currentTarget.value as QueuePriority)}>
      {Object.entries(priorities).map(([key, label]) => <option value={key} key={key}>{label}</option>)}
    </select>
  </label>;
}

type RowProps = { entry: QueueEntry; saving: boolean; change: (action: QueueControl) => void };

function Row({ entry, saving, change }: RowProps) {
  const running = entry.status === 'running';
  const active = entry.status === 'waiting' || running;
  return <article className="check-result queue-row">
    <div className="inspection-title">
      <strong>{entry.job_name} · Target {entry.target.target_index + 1} · {entry.action === 'sync' ? 'Sync' : 'Compare'}</strong>
      <b>{states[entry.status]}</b>
    </div>
    <p>{entry.detail}</p>
    <p>{entry.status === 'waiting' ? 'Next run ' + new Date(entry.due_ms).toLocaleString() + ' · ' : ''}
      {entry.repeat_minutes ? 'Every ' + entry.repeat_minutes + ' min' : 'Once'}</p>
    <div className="maintenance-form">
      <Priority value={entry.priority} disabled={saving || running} set={priority => change({ kind: 'priority', priority })} />
      {active && <button type="button" className="btn" disabled={saving} onClick={() => change({ kind: 'pause' })}>Pause</button>}
      {entry.status === 'paused' && <button type="button" className="btn" disabled={saving}
        onClick={() => change({ kind: 'resume' })}>Resume</button>}
      {!running && <button type="button" className="btn" disabled={saving}
        onClick={() => change({ kind: 'run_now' })}>Run now</button>}
      {!running && <button type="button" className="btn" disabled={saving}
        onClick={() => change({ kind: 'remove' })}>Remove</button>}
    </div>
  </article>;
}

export function QueuePanelController({ target }: { target: LogPanelProps['storageTarget'] }) {
  const [priority, setPriority] = useState<QueuePriority>('normal');
  const [delay, setDelay] = useState('0');
  const [repeat, setRepeat] = useState('0');
  const [background, setStatus] = useState<BackgroundStatus | null>(null);
  const [entries, setEntries] = useState<QueueEntry[] | null>(null);
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const fence = useRef(new RequestFence());
  const refresh = useCallback(async () => {
    const ticket = fence.current.start('queue');
    try {
      const next = await queueEntries();
      if (fence.current.owns(ticket)) setEntries(next);
      const status = await backgroundStatus();
      if (fence.current.owns(ticket)) setStatus(status);
    } catch (failure) {
      if (fence.current.owns(ticket)) setError(String(failure));
    }
  }, []);
  useEffect(() => {
    let disposed = false;
    let unsubscribe: (() => void) | undefined;
    void onQueueChanged(() => { if (!disposed) void refresh(); }).then(stop => {
      if (disposed) stop();
      else { unsubscribe = stop; void refresh(); }
    }).catch(failure => {
      if (!disposed) { setError(String(failure)); void refresh(); }
    });
    return () => { disposed = true; fence.current.invalidate(); unsubscribe?.(); };
  }, [refresh]);

  async function update(operation: () => Promise<void>) {
    if (saving) return;
    setError('');
    setSaving(true);
    try { await operation(); }
    catch (failure) { setError(String(failure)); }
    finally { await refresh(); setSaving(false); }
  }

  const valid = validMinutes(delay) && validMinutes(repeat);
  const scheduled = entries?.some(entry => entry.status !== 'completed'
    && entry.target.job_id === target?.owner.job_id && entry.target.target_index === target.owner.target_index);
  const disabled = saving || !target || !valid || !entries || scheduled;
  function add(action: QueueAction) {
    if (disabled || !target || (action === 'sync' && !target.autoApply)) return;
    void update(() => scheduleJob({
      target: target.owner, priority, action, delay_minutes: Number(delay), repeat_minutes: Number(repeat),
    }));
  }

  return <div className="inspection" role="region" aria-label="Background queue">
    <div className="inspection-title">
      <strong>Background queue</strong>
      <span>One job at a time · {background?.paused ? 'Queue paused' : 'Offline jobs yield to ready jobs'}</span>
      <button type="button" className="btn" disabled={saving} onClick={() => { setError(''); void refresh(); }}>Refresh</button>
    </div>
    {background && <details>
      <summary>Background sync</summary>
      <div className="maintenance-form">
        <label><input type="checkbox" disabled={saving || background.login || !background.available} checked={background.resident}
          onChange={event => { const enabled = event.currentTarget.checked; void update(() => setBackground('resident', enabled)); }} /> Keep running when the window closes</label>
        <label><input type="checkbox" checked={background.login}
          disabled={saving || (!background.login && (!background.resident || !background.available))}
          onChange={event => { const enabled = event.currentTarget.checked; void update(() => setBackground('login', enabled)); }} /> Start at login</label>
        <button type="button" className="btn" disabled={saving} onClick={() => void update(() => setBackground('paused', !background.paused))}>
          {background.paused ? 'Resume queue' : 'Pause queue'}</button>
      </div>
      <p>{!background.available ? 'Menu bar or system tray unavailable. Keep this window open.'
        : background.resident ? 'Open SyncDash or quit from the menu bar or system tray.' : 'Closing the window will quit SyncDash.'}
        {background.paused && ' The current job can finish. New jobs will wait.'}</p>
    </details>}
    <p>{target ? target.label + ' · Each run starts with a fresh Compare.' : 'Select a saved job with two directly accessible folders.'}</p>
    {target && <div className="maintenance-form">
      <Priority value={priority} set={setPriority} disabled={saving} />
      <label>Start in <input type="number" min={0} max={limit} step={1} className="storage-keep"
        value={delay} disabled={saving} onChange={event => setDelay(event.currentTarget.value)} /> min</label>
      <label>Repeat every <input type="number" min={0} max={limit} step={1} className="storage-keep"
        value={repeat} disabled={saving} onChange={event => setRepeat(event.currentTarget.value)} /> min</label>
      <button type="button" className="btn" disabled={disabled} onClick={() => add('compare')}>Queue Compare</button>
      <button type="button" className="btn" disabled={disabled || !target.autoApply} onClick={() => add('sync')}>Queue Sync</button>
    </div>}
    <p role="status">{error || (!entries ? 'Reading schedules…' : !valid ? 'Enter whole minutes from 0 to 525,600.'
      : scheduled ? 'This target already has a schedule. Use its controls below.'
        : 'Set repeat to 0 to run once. Queue Sync can change files automatically and requires automatic Apply in the saved job.')}</p>
    {entries?.length === 0 && <p>No scheduled jobs.</p>}
    {entries?.map(entry => <Row key={entry.id} entry={entry} saving={saving}
      change={action => { void update(() => controlQueuedJob(entry, action)); }} />)}
  </div>;
}
