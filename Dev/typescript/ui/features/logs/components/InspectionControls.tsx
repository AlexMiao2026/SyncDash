import { formatCount } from '#core/shared/format.ts';

interface ControlsProps {
  offset: number;
  count: number;
  total: number;
  pending: boolean;
  refresh: () => void;
  previous: () => void;
  next: () => void;
}

export function InspectionControls({ offset, count, total, pending, refresh, previous, next }: ControlsProps) {
  const end = offset + count;
  return (
    <div className="inspection-actions">
      <button className="btn" type="button" disabled={pending} onClick={refresh}>Refresh</button>
      {(offset > 0 || end < total) && <>
        {count > 0 && <span>{formatCount(offset + 1)}–{formatCount(end)} of {formatCount(total)}</span>}
        <button className="btn" type="button" disabled={pending || offset === 0} onClick={previous}>Previous</button>
        <button className="btn" type="button" disabled={pending || !count || end >= total} onClick={next}>Next</button>
      </>}
    </div>
  );
}
