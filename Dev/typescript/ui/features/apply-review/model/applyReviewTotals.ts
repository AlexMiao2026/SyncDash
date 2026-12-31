import { effectiveOperation, resolutionSteps, rowTransferBytes, type PlanDto, type Resolutions } from '#core/domain/compare/plan.ts';
import { deleteRatioEnabled } from '#core/domain/jobs/deleteRatio.ts';

export interface ApplyReviewTotals {
  copyCount: number;
  updateCount: number;
  moveCount: number;
  deleteCount: number;
  transferBytes: number;
  deletionBytes: number;
  reversedCount: number;
  checkedOutsideScope: number;
  conflictPreviews: { path: string; steps: string[] }[];
  skippedConflicts: number;
  /** The target's own entry count, which the overwrite and move shares are measured against. */
  targetEntries: number;
  /** Both sides, in the order the engine checks them. Deletions are judged per side. */
  deletionSides: DeletionSideTotals[];
}

/**
 * Match guard/ratio.rs by counting file deletions against the same side's snapshot entries.
 * The engine records directory removals separately.
 */
export interface DeletionSideTotals {
  side: 'source' | 'target';
  deletes: number;
  entries: number;
}

export function summarizeApplyReview(
  plan: PlanDto,
  executableIndices: number[],
  reversedRows: boolean[],
  includedRows: boolean[],
  resolutions?: Resolutions,
): ApplyReviewTotals {
  const deletesBySide: Record<'source' | 'target', number> = { source: 0, target: 0 };
  const totals: ApplyReviewTotals = {
    copyCount: 0,
    updateCount: 0,
    moveCount: 0,
    deleteCount: 0,
    transferBytes: 0,
    deletionBytes: 0,
    reversedCount: 0,
    checkedOutsideScope: 0,
    conflictPreviews: [],
    skippedConflicts: plan.header.conflict_count,
    targetEntries: plan.header.target_entries,
    deletionSides: [],
  };
  for (const index of executableIndices) {
    const steps = resolutionSteps(plan, index, resolutions?.[index]);
    if (steps) {
      totals.skippedConflicts--;
      totals.conflictPreviews.push({
        path: plan.ops[index].path,
        steps: steps.map(step => step.action + ' on ' + step.side + ' · ' + step.path),
      });
    }
    const count = steps?.length ?? 1;
    for (let step = 0; step < count; step++) {
      const operation = steps?.[step] ?? effectiveOperation(plan, reversedRows, index);
      if (operation.action === 'copy') {
        totals.copyCount++;
        totals.transferBytes += steps ? operation.size ?? 0 : rowTransferBytes(plan, reversedRows, index);
      } else if (operation.action === 'update') {
        totals.updateCount++;
        totals.transferBytes += steps ? operation.size ?? 0 : rowTransferBytes(plan, reversedRows, index);
      } else if (operation.action === 'chmod') {
        totals.updateCount++;
      } else if (operation.action === 'move') {
        totals.moveCount++;
      } else if (operation.action === 'delete' || operation.action === 'delete_dir') {
        totals.deleteCount++;
        totals.deletionBytes += operation.size ?? 0;
        // Reversals have already changed the executing side.
        if (operation.action === 'delete') deletesBySide[operation.side]++;
      }
    }
    if (reversedRows[index]) totals.reversedCount++;
  }
  totals.deletionSides = [
    { side: 'target', deletes: deletesBySide.target, entries: plan.header.target_entries },
    { side: 'source', deletes: deletesBySide.source, entries: plan.header.source_entries },
  ];
  let checked = 0;
  for (const included of includedRows) if (included) checked++;
  totals.checkedOutsideScope = checked - executableIndices.length;
  return totals;
}

/**
 * Measure displaced entries against that side's snapshot. Copies create new names and do not count.
 * Return null when there is no denominator.
 */
export function planShare(count: number, entries: number): number | null {
  if (count <= 0 || entries <= 0) return null;
  return count / entries;
}

/** Thresholds outside (0, 1) disable this advisory highlight. */
export function planShareIsHigh(
  count: number,
  entries: number,
  threshold: number,
): boolean {
  if (!deleteRatioEnabled(threshold)) return false;
  const share = planShare(count, entries);
  return share !== null && share >= threshold;
}

export function formatPlanShare(count: number, targetEntries: number): string {
  const share = planShare(count, targetEntries);
  return share === null ? '' : `${Math.round(share * 100)}% of target`;
}

/** Preserve both findings in engine order when both sides reach the threshold. */
export function flaggedDeletionSides(
  totals: ApplyReviewTotals,
  threshold: number,
): DeletionSideTotals[] {
  return totals.deletionSides.filter((side) =>
    planShareIsHigh(side.deletes, side.entries, threshold)
  );
}

export function formatDeletionShare(side: DeletionSideTotals): string {
  const share = planShare(side.deletes, side.entries);
  return share === null ? '' : `${Math.round(share * 100)}% of ${side.side}`;
}
