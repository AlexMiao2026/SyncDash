import { humanSize } from '#core/shared/format.ts';
import type { RecoveryItem } from '#core/types/generated/RecoveryItem.ts';

import type { RecoveryAction } from '../model/logPanel.ts';

const STATUS = {
  checkpoint: 'Checkpoint', rejected: 'Needs review', legacy: 'Older checkpoint', unreadable: 'Unreadable',
};

export function Receipt({ item, action }: { item: RecoveryItem; action: RecoveryAction | null }) {
  const { confirmed, size, staged_bytes } = item;
  return (
    <details>
      <summary>
        <b>{item.path || item.receipt}</b>
        <span>
          {STATUS[item.status]}
          {confirmed !== null && ' · ' + humanSize(confirmed)}
          {size !== null && ' of ' + humanSize(size)}
          {confirmed !== null && ' confirmed'}
          {staged_bytes !== null && ' · ' + humanSize(staged_bytes) + ' staged'}
        </span>
      </summary>
      <p>{[item.job, item.side && 'To ' + item.side, item.destination,
        item.updated_ms > 0 && new Date(item.updated_ms).toLocaleString()].filter(Boolean).join(' · ')}</p>
      {item.status === 'rejected' && <p>This checkpoint was rejected. Inspect the partial file before removing it.</p>}
      {item.status === 'legacy' && <p>This older receipt has no file label. Apply will check whether it can be reused.</p>}
      {item.note && <p>{item.note}</p>}
      {item.stage && <code>{item.stage}</code>}
      {action && <div className="inspection-actions">
        <button type="button" className="btn" onClick={action.open}>Open job · {action.label}</button>
      </div>}
    </details>
  );
}
