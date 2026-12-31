import { summarizePresets } from '#core/domain/jobs/junk.ts';
import type { Job as JobFull } from '#core/types/generated/Job.ts';
import type { JunkPresetDto } from '#core/types/generated/JunkPresetDto.ts';
import type { PeerLinkDto } from '#core/types/generated/PeerLinkDto.ts';

export interface Pill { key: string; value: string; group: string; title: string }

const formatPercentage = (value: number) => `${Math.round(value * 100)}%`;

/// Manual edits can leave partial presets. Derive their state from exclude.
function filterSummary(job: JobFull, presets: JunkPresetDto[]): string {
  if (!job.exclude.length) return 'nothing excluded';
  if (!presets.length) return `${job.exclude.length} excluded`;
  const summary = summarizePresets(job.exclude, presets);
  const parts = [...summary.on];
  for (const partial of summary.partial) {
    parts.push(`${partial.label} ${partial.present}/${partial.total}`);
  }
  if (summary.custom) parts.push(`${summary.custom} custom`);
  return parts.length ? parts.join(' · ') : `${job.exclude.length} excluded`;
}

/// Pills link to editor groups. Explain values in tooltips to preserve table space.
export function configPills(
  job: JobFull,
  peerLink: PeerLinkDto | null,
  presets: JunkPresetDto[],
): Pill[] {
  const pills: Pill[] = [
    {
      key: 'Filters',
      value: filterSummary(job, presets) + (job.include.length ? ` · ${job.include.length} allowed` : ''),
      group: 'Filters',
      title: 'Which junk presets are on, plus any hand-written rules. Whatever the filter removes is counted in the status bar.',
    },
    {
      key: 'Conflicts',
      value: job.on_conflict + (job.on_conflict === 'copy' ? ` ≤${job.max_conflicts}` : ''),
      group: 'Behavior',
      title: 'What happens when both sides changed since the last run.\nreport = list them and change nothing · copy = keep both sides · newer = the newer file wins',
    },
    {
      key: 'Versioning',
      value: job.versioning ? 'on' : 'off',
      group: 'Behavior',
      title: 'On: replaced and deleted files are kept under .version_syncDash in each root.\nOff: deletes go to the local trash instead.',
    },
    {
      key: 'Gates',
      value: `≤${formatPercentage(job.max_delete_ratio)} del · ≥${formatPercentage(job.min_free_pct)} free${job.require_marker ? ' · marker' : ''}`,
      group: 'Guardrails',
      title: `A side deleting more than ${formatPercentage(job.max_delete_ratio)} of its own entries is flagged in Review & Apply — a notice, not a block; only an unattended AutoScan Apply refuses on it. The panel reuses the same share to mark large overwrites and moves, which is a panel cue rather than an engine rule. A run is blocked when free space cannot cover the writes plus 10% headroom plus the ${formatPercentage(job.min_free_pct)} reserve.`
        + (job.require_marker ? '\nBoth roots must also carry a .syncdash-root marker.' : ''),
    },
    {
      key: 'AutoScan',
      value: job.autoscan_interval_secs ? `${job.autoscan_interval_secs}s${job.autoscan_auto_apply ? ' · auto' : ''}` : 'off',
      group: 'AutoScan',
      title: job.autoscan_interval_secs
        ? `Compares every ${job.autoscan_interval_secs}s${job.autoscan_auto_apply ? ' and runs the result automatically' : ' and waits for you to review'}.`
        : 'No scheduled comparison.',
    },
  ];
  if (job.mode === 'sync') {
    pills.push({
      key: 'History',
      value: job.shared_history ? 'Shared' : job.archive ? 'Local' : 'None',
      group: 'Basics',
      title: job.shared_history
        ? 'Both folders share sync history. Each device keeps its own local archive.'
        : job.archive ? `Last-run table: ${job.archive}`
        : 'Without an archive, sync mode cannot tell a delete from a file that was never there — deletes and moves are not attributed.',
    });
  }
  // Use the router's peer verdict and run::peer_pull_mount. Parsing here would mishandle
  // uppercase schemes, spaced options and empty mounts.
  if (peerLink) {
    const mounted = peerLink.pull_mount !== null;
    pills.push({
      key: 'Peer',
      value: mounted ? 'push + pull' : 'push only',
      group: 'Basics',
      title: mounted
        ? 'The far side runs its own syncdash and applies what this side packs. Source-side (pull) ops write through the declared |mount= path.'
        : 'The far side runs its own syncdash and applies what this side packs. No |mount= is declared, so source-side (pull) ops are skipped — add |mount=<path serving the same tree> to enable them.',
    });
  }
  return pills;
}
