import assert from 'node:assert/strict';
import test from 'node:test';

import {
  flaggedDeletionSides,
  formatDeletionShare,
  summarizeApplyReview,
} from '#ui/features/apply-review/model/applyReviewTotals.ts';
import type { PlanDto, PlanOperation } from '#core/domain/compare/plan.ts';

function operation(
  side: PlanOperation['side'],
  action: PlanOperation['action'],
  path: string,
): PlanOperation {
  return { side, action, path, reason: 'fixture' };
}

function plan(
  operations: PlanOperation[],
  entries: { source: number; target: number },
): PlanDto {
  return {
    owner: {} as PlanDto['owner'],
    header: {
      source_entries: entries.source,
      target_entries: entries.target,
    } as PlanDto['header'],
    ops: operations,
    metas: operations.map(() => null),
    identical_count: 0,
    identical_bytes: 0,
    mtime_window_ms: 2000,
  };
}

function totalsOf(operations: PlanOperation[], entries: { source: number; target: number }) {
  const result = plan(operations, entries);
  const indices = operations.map((_, index) => index);
  return summarizeApplyReview(result, indices, operations.map(() => false), operations.map(() => true));
}

function deletions(side: PlanOperation['side'], count: number) {
  return Array.from({ length: count }, (_, index) => operation(side, 'delete', `${side}/${index}`));
}

test('selected counts and bytes include only scoped actions in their reviewed directions', () => {
  const result = plan([
    { ...operation('target', 'copy', 'copied.txt'), size: 10 },
    { ...operation('target', 'update', 'updated.txt'), size: 20 },
    operation('target', 'chmod', 'executable.sh'),
    { ...operation('target', 'delete', 'restored.txt'), size: 30 },
    { ...operation('target', 'copy', 'outside-scope.txt'), size: 200 },
    operation('target', 'conflict', 'conflict.txt'),
  ], { source: 4, target: 3 });
  result.metas[1] = { src: { size: 20, mtime_ms: 100 }, dst: { size: 15, mtime_ms: 200 } };
  const totals = summarizeApplyReview(
    result, [0, 1, 2, 3], [true, true, false, true, false, false], [true, true, true, true, true, false],
  );
  assert.equal(totals.copyCount, 1);
  assert.equal(totals.updateCount, 2);
  assert.equal(totals.deleteCount, 1);
  assert.equal(totals.deletionBytes, 10);
  assert.equal(totals.transferBytes, 45);
  assert.equal(totals.checkedOutsideScope, 1);
  assert.equal(totals.reversedCount, 3);
});

// The original 900 source deletions appeared as 900% of the untouched target.
test('a deletion share is measured against the entries of the side it deletes from', () => {
  const totals = totalsOf(deletions('source', 9), { source: 10, target: 1 });
  assert.deepEqual(flaggedDeletionSides(totals, 0.5).map(formatDeletionShare), ['90% of source']);
});

test('directory removals count in the row but cannot push the file share over the mark', () => {
  const totals = totalsOf(
    [operation('target', 'delete', 'dir/file'), operation('target', 'delete_dir', 'dir')],
    { source: 3, target: 3 },
  );
  assert.equal(totals.deleteCount, 2);
  assert.deepEqual(flaggedDeletionSides(totals, 0.5), []);
});

test('a side with no entries to judge against reports no share', () => {
  const totals = totalsOf(deletions('target', 1), { source: 1, target: 0 });
  assert.deepEqual(flaggedDeletionSides(totals, 0.5), []);
  assert.equal(formatDeletionShare(totals.deletionSides[0]), '');
});

test('the mark fires at the configured share and the job can switch it off', () => {
  const halfTheTarget = totalsOf(deletions('target', 1), { source: 1, target: 2 });
  assert.deepEqual(flaggedDeletionSides(halfTheTarget, 0.5).map(formatDeletionShare), ['50% of target']);
  assert.deepEqual(flaggedDeletionSides(halfTheTarget, 0.51), []);
  assert.deepEqual(flaggedDeletionSides(halfTheTarget, 0), []);
  assert.deepEqual(flaggedDeletionSides(halfTheTarget, 1), []);
});

test('each side gets its own caption in engine order when it crosses the mark', () => {
  // The engine checks target first, even when the plan starts with source deletions.
  const totals = totalsOf(
    [...deletions('source', 4), ...deletions('target', 9)],
    { source: 5, target: 10 },
  );
  const captions = (threshold: number) => flaggedDeletionSides(totals, threshold).map(formatDeletionShare);
  assert.deepEqual(captions(0.5), ['90% of target', '80% of source']);
  assert.deepEqual(captions(0.85), ['90% of target']);
  assert.deepEqual(captions(0.91), []);
  assert.equal(totals.deleteCount, 13);
});
