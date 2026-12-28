import { sharedHistory } from '#core/infrastructure/tauri/commands/logs.ts';
import { formatCount, humanSize } from '#core/shared/format.ts';
import type { InspectionTarget } from '#core/types/generated/InspectionTarget.ts';
import type { SharedPage } from '#core/types/generated/SharedPage.ts';

import { formatLogCount } from '#core/domain/runs/logs.ts';
import { InspectionControls } from '../components/InspectionControls.tsx';
import { useInspectionRequest } from './useInspectionPage.ts';

const platform = { macos: 'macOS', windows: 'Windows', linux: 'Linux', other: 'Other system' };

export function SharedHistoryPanelController({ target }: { target: InspectionTarget | null }) {
  const { data, pending, error, request } = useInspectionRequest<{ page: SharedPage; starts: number[] }>();
  const { page, starts } = data ?? { page: null, starts: [0] };
  const offset = starts[starts.length - 1];

  function read(next: number[] = [0], head: string | null = null) {
    if (!target) return;
    void request(async () => ({ page: await sharedHistory(target, next[next.length - 1], head), starts: next }));
  }

  return (
    <div className="inspection" role="region" aria-label="Shared sync history" aria-busy={pending}>
      <div className="inspection-title">
        <strong>Shared sync history</strong>
        {target && (page ? <InspectionControls offset={offset} count={page.versions.length}
          total={page.total} pending={pending} refresh={() => read()}
          previous={() => read(starts.slice(0, -1), page.head)}
          next={() => read([...starts, offset + page.versions.length], page.head)} />
          : <div className="inspection-actions">
            <button className="btn" type="button" disabled={pending}
              onClick={() => read()}>Read both folders</button>
          </div>)}
      </div>
      <p role="status">{error || (pending ? 'Verifying versions in both folders…'
        : !target ? 'To share history, enable “Share sync history across devices” in a two-way job’s Basics settings.'
          : !page ? 'Each version records what both folders agreed on. This check reads the history on both devices.'
            : page.repair_needed ? 'Interrupted publication verified. Apply restores the missing history first. To repair only history, open Storage.'
            : page.total === 0 ? 'No shared versions yet. Review and apply the first differences. If both folders already match, open Pairing and preview a baseline.'
              : 'Both copies verified. A new version is saved when the agreed files change.')}</p>
      {page && page.compacted > 0 && <p>{formatLogCount(page.compacted, 'earlier version')} {page.compacted === 1 ? 'was' : 'were'} compacted. Version identifiers are retained for offline devices.</p>}
      {page?.versions.map(version => (
        <details key={version.generation}>
          <summary>
            <b>Version {formatCount(version.generation)} · {platform[version.platform]}</b>
            <span>{new Date(version.recorded_ms).toLocaleString()} · {formatLogCount(version.files, 'file')}
              {' · '}{humanSize(version.bytes)}</span>
          </summary>
          <p>{version.conflicts === 0 ? 'No conflicts at Compare.'
            : 'Conflicts at Compare · ' + formatCount(version.conflicts) + '. Check the run log on the initiating device.'}</p>
        </details>
      ))}
    </div>
  );
}
