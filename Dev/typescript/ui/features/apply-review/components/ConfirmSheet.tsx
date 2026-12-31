import { humanSize } from '#core/shared/format.ts';
import {
  operationReviewCanSubmit,
  operationReviewExpired,
  operationReviewFailed,
  type OperationReviewState,
} from '#core/application/operations/operationReview.ts';
import { OperationReviewDetails } from '#ui/features/operation-review/components/OperationReviewSheet.tsx';
import { Sheet } from '#ui/shared/components/overlays/Sheet.tsx';
import type { JobDto } from '#core/types/generated/JobDto.ts';

import {
  flaggedDeletionSides,
  formatDeletionShare,
  formatPlanShare,
  planShareIsHigh,
  type ApplyReviewTotals,
} from '#ui/features/apply-review/model/applyReviewTotals.ts';

interface ConfirmSheetProps {
  job: JobDto;
  totals: ApplyReviewTotals;
  reviewState: OperationReviewState;
  onCancel: () => void;
  onConfirm: () => void;
  onReviewAgain: () => void;
}

export function ConfirmSheet(props: ConfirmSheetProps) {
  const { job, totals, reviewState, onCancel, onConfirm, onReviewAgain } = props;
  const blocked = reviewState.review?.status === 'blocked';
  // Update and move hints use the target total. The engine checks combined updates and deletes per side.
  // Deletion hints match per-side checks. All highlighting is advisory.
  const updateIsHigh = planShareIsHigh(totals.updateCount, totals.targetEntries, job.max_delete_ratio);
  const moveIsHigh = planShareIsHigh(totals.moveCount, totals.targetEntries, job.max_delete_ratio);
  const flaggedDeletions = flaggedDeletionSides(totals, job.max_delete_ratio);
  const canApply = operationReviewCanSubmit(reviewState);
  const actionLabel = reviewState.phase === 'reviewing'
    ? 'Reviewing…'
    : reviewState.phase === 'approving'
      ? 'Authorizing…'
      : operationReviewExpired(reviewState)
        ? 'Review Again'
        : operationReviewFailed(reviewState)
        ? 'Review failed'
        : 'Apply';

  return (
    <Sheet
      title="Review & Apply"
      width="mid"
      onClose={onCancel}
      footer={
        <>
          <button type="button" className="btn" onClick={onCancel}>
            {blocked || operationReviewFailed(reviewState) ? 'Close' : 'Cancel (Esc)'}
          </button>
          <button
            type="button"
            className="btn accent"
            disabled={!canApply && !operationReviewExpired(reviewState)}
            onClick={operationReviewExpired(reviewState) ? onReviewAgain : onConfirm}
          >
            {actionLabel}
          </button>
        </>
      }
    >
      <div className="mrow">
        <span>Job</span><b>{job.name}</b><span className={'mode ' + job.mode}>{job.mode}</span>
      </div>
      <div className={'mrow' + (updateIsHigh ? ' danger' : '')}>
        <span>Copy / Update</span><b>{totals.copyCount} / {totals.updateCount}</b>
        <span className="dim">{humanSize(totals.transferBytes) || '0 B'}</span>
        {updateIsHigh && (
          <span className="dim">
            {formatPlanShare(totals.updateCount, totals.targetEntries)} overwritten
          </span>
        )}
      </div>
      <div className={'mrow' + (moveIsHigh ? ' danger' : '')}>
        <span>Move (No Re-transfer)</span><b>{totals.moveCount}</b>
        {moveIsHigh && (
          <span className="dim">{formatPlanShare(totals.moveCount, totals.targetEntries)} moved</span>
        )}
      </div>
      {/* The row reddens on any deletion at all, deliberately, and not on the share: in a
          safety-first tool one unexpected deletion is already worth the operator's eye, and a plan
          that removes a single irreplaceable file is under every threshold. What the share adds is
          the captions below — which side is being emptied, and by how much. Do not tie this color
          to `max_delete_ratio` to match the job editor's wording; that number governs the captions,
          which is what the editor describes. */}
      <div className={'mrow' + (totals.deleteCount ? ' danger' : '')}>
        <span>Delete (Into the Trash)</span><b>{totals.deleteCount}</b>
        <span className="dim">{totals.deleteCount ? humanSize(totals.deletionBytes) : ''}</span>
        {flaggedDeletions.map((side) => (
          <span className="dim" key={side.side}>{formatDeletionShare(side)} deleted</span>
        ))}
      </div>
      {totals.conflictPreviews.length > 0 && <details className="review-conflicts" open>
        <summary>{totals.conflictPreviews.length} reviewed conflict decisions</summary>
        {totals.conflictPreviews.map(({ path, steps }) => <div key={path}>
          <strong>{path}</strong>
          {steps.map((step, index) => <p key={index}>{step}</p>)}
        </div>)}
      </details>}
      {totals.skippedConflicts > 0 && (
        <div className="mrow warn"><span>Conflicts left unchanged</span><b>{totals.skippedConflicts}</b></div>
      )}
      {totals.reversedCount > 0 && (
        <div className="mrow warn"><span>Of Those, Reversed</span><b>{totals.reversedCount}</b></div>
      )}
      {totals.checkedOutsideScope > 0 && (
        <div className="mrow warn">
          <span>Included but Outside Run Scope</span><b>{totals.checkedOutsideScope}</b>
          <span className="dim">Only included differences in scope are applied</span>
        </div>
      )}
      <OperationReviewDetails state={reviewState} />
    </Sheet>
  );
}
