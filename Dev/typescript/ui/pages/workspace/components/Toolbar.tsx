import {
  ArrowLeftRight,
  ClipboardCheck,
  PanelLeftClose,
  PanelLeftOpen,
  RefreshCw,
  ScrollText,
  Sigma,
  Timer,
} from 'lucide-react';
import { MODE_SUMMARIES, RIGOR_SUMMARIES } from '#core/domain/jobs/formSchema.ts';
import { formatCount, humanSize } from '#core/shared/format.ts';
import { RESULT_TYPE_ICON } from '#ui/shared/icons/compareIcons.tsx';
import type { ReactNode } from 'react';
import type { JobDto } from '#core/types/generated/JobDto.ts';
import type { AutoScanStatusDto } from '#core/types/generated/AutoScanStatusDto.ts';
import type { PlanHeader } from '#core/types/generated/PlanHeader.ts';
import type { CompareRunFaults } from '#core/domain/compare/compareProgress.ts';
import { autoScanButtonLabel } from '#core/application/autoscan/autoscan.ts';
import { ScanFaultIndicator } from '#ui/features/compare-results/components/ScanFaultIndicator.tsx';
import type { ApplyReviewTotals } from '#ui/features/apply-review/model/applyReviewTotals.ts';

interface ToolbarProps {
  job: JobDto | null;
  jobsOpen: boolean;
  onToggleJobs: () => void;
  logOpen: boolean;
  hasPlan: boolean;
  /// The current plan's header, for the scan-fault mark. Null before the first compare, and the
  /// mark renders nothing when the scan saw both trees whole.
  planHeader: PlanHeader | null;
  /// Errors the run in progress has reported. Live, so the mark appears mid-scan rather than only
  /// once a plan exists — and survives, unlike the status line that first announced them.
  runFaults: CompareRunFaults;
  executableCount: number;
  stats: ApplyReviewTotals | null;
  busy: boolean;
  canSync: boolean;
  applyBlockedMessage: string | null;
  /// Global backend monitor. It deliberately does not follow `job`: switching the selected view must
  /// not silently stop or relabel work that remains armed for another job.
  autoScanStatus: AutoScanStatusDto | null;
  autoScanControlPending: 'start' | 'stop' | null;
  onCompare: () => void;
  onSync: () => void;
  onToggleLog: () => void;
  onToggleAutoScan: () => void;
}

/// Zero values remain readable because absence is meaningful result data.
function RunStat(props: { className?: string; icon: ReactNode; value: number | string; title: string }) {
  const { className, icon, value, title } = props;
  const zero = value === 0 || value === '0 B';
  return (
    <span className={'st' + (className ? ` ${className}` : '') + (zero ? ' zero' : '')} title={title}>
      {icon}<span className="sr-only">{title} </span><b>{typeof value === 'number' ? formatCount(value) : value}</b>
    </span>
  );
}

export function Toolbar(props: ToolbarProps) {
  const {
    job,
    jobsOpen,
    onToggleJobs,
    logOpen,
    hasPlan,
    planHeader,
    runFaults,
    executableCount,
    stats,
    busy,
    canSync,
    applyBlockedMessage,
    autoScanStatus,
    autoScanControlPending,
    onCompare,
    onSync,
    onToggleLog,
    onToggleAutoScan,
  } = props;
  const autoScanActive = autoScanStatus?.active === true;
  const autoScanMode = autoScanActive ? autoScanStatus.mode : null;
  const autoScanLabel = autoScanButtonLabel(autoScanStatus, autoScanControlPending);

  const rigorSummary = job ? RIGOR_SUMMARIES[job.rigor] : undefined;
  const compareConfigurationLabel = job
    ? (rigorSummary ? `${job.rigor} · ${rigorSummary}` : job.rigor)
    : 'Select a job';

  return (
    <header className="toolbar">
      <div className="tb-run">
        <button
          type="button"
          className="icon-btn"
          aria-controls="workspace-jobs"
          aria-expanded={jobsOpen}
          aria-label={jobsOpen ? 'Hide jobs' : 'Show jobs'}
          title={jobsOpen ? 'Hide jobs' : 'Show jobs'}
          onClick={onToggleJobs}
        >{jobsOpen ? <PanelLeftClose size={16} /> : <PanelLeftOpen size={16} />}</button>
        <strong className="tb-job" title={job?.name}>{job?.name ?? 'Workspace'}</strong>
        <button
          type="button"
          className="btn accent"
          disabled={busy || !job}
          title={job ? `Walk both roots and build a plan (F5).\nRigor: ${compareConfigurationLabel}` : 'Select a job first'}
          onClick={onCompare}
        ><RefreshCw size={13} /> Compare</button>

        <button
          type="button"
          className="btn primary mode-btn"
          disabled={busy || !canSync}
          title={job
            ? `${job.mode}: ${MODE_SUMMARIES[job.mode] ?? ''}${job.versioning ? ' · versioning on' : ''}`
              + `${hasPlan
                ? canSync
                  ? `\nReview ${executableCount} selected actions before Apply (F9)`
                  : `\nUnavailable: ${applyBlockedMessage ?? 'review the current result'}`
                : '\nCompare first'}`
            : undefined}
          onClick={onSync}
        ><ClipboardCheck size={14} /> {job ? `Review ${job.mode}` : 'Review'}</button>

        {busy && <span className="spinner" />}
      </div>

      {stats && (
        <span className="stats" role="group" aria-label="Selected actions">
          <RunStat className="result-type-copy" icon={RESULT_TYPE_ICON.copy} value={stats.copyCount} title="Copy" />
          <RunStat className="result-type-update" icon={RESULT_TYPE_ICON.update} value={stats.updateCount} title="Update" />
          <RunStat className="result-type-move" icon={RESULT_TYPE_ICON.move} value={stats.moveCount} title="Move without transferring again" />
          <RunStat className="result-type-delete" icon={RESULT_TYPE_ICON.delete} value={stats.deleteCount} title="Delete" />
          <RunStat icon={<Sigma size={12} />} value={humanSize(stats.transferBytes) || '0 B'} title="Bytes to transfer" />
          {stats.reversedCount > 0 && (
            <RunStat icon={<ArrowLeftRight size={12} />} value={stats.reversedCount} title="Reversed direction" />
          )}
        </span>
      )}

      <div className="tb-side">
        <ScanFaultIndicator header={planHeader} runFaults={runFaults} />

        <button type="button" className={logOpen ? 'btn on' : 'btn'} aria-pressed={logOpen}
          title={logOpen ? 'Hide the run log' : 'Show run logs, history, undo, device pairing, recovery, storage and connections'} onClick={onToggleLog}>
          <ScrollText size={13} /> Log
        </button>

        <button
          type="button"
          className={'btn autoscan-btn' + (autoScanActive ? ' on-solid' : '')}
          title={!autoScanActive
            ? "Compare automatically while SyncDash is open"
            : autoScanMode === 'native_journal' || autoScanMode === 'ssh_journal'
              ? `Watching '${autoScanStatus?.job_name ?? 'the monitored job'}' target ${(autoScanStatus?.target_index ?? 0) + 1} with ${autoScanMode === 'ssh_journal' ? 'SSH change events' : 'filesystem events'} and periodic full verification`
              : autoScanMode === 'polling'
                ? `Polling '${autoScanStatus?.job_name ?? 'the monitored job'}' target ${(autoScanStatus?.target_index ?? 0) + 1} every ${autoScanStatus?.interval_secs ?? '?'}s while SyncDash is open`
                : `Preparing backend-owned change detection for '${autoScanStatus?.job_name ?? 'the monitored job'}' target ${(autoScanStatus?.target_index ?? 0) + 1}`}
          aria-pressed={autoScanActive}
          aria-label={autoScanActive
            ? `Stop AutoScan for ${autoScanStatus?.job_name ?? 'the monitored job'}, target ${(autoScanStatus?.target_index ?? 0) + 1}`
            : 'Start AutoScan for the selected job and target'}
          disabled={autoScanControlPending !== null || (!autoScanActive && (!job || busy))}
          onClick={onToggleAutoScan}
        >
          <Timer size={13} />
          <span className="autoscan-label">{autoScanLabel}</span>
        </button>
      </div>
    </header>
  );
}
