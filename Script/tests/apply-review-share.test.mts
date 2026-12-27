import assert from 'node:assert/strict';
import test from 'node:test';

import {
  formatPlanShare,
  planShare,
  planShareIsHigh,
  summarizeApplyReview,
} from '#ui/features/apply-review/model/applyReviewTotals.ts';
import type { PlanDto } from '#core/domain/compare/plan.ts';

test('a share is only meaningful against entries the target actually holds', () => {
  assert.equal(planShare(60, 100), 0.6);
  // Nothing to measure, and nothing measured: neither may become a fabricated 0%.
  assert.equal(planShare(0, 100), null);
  assert.equal(planShare(60, 0), null);
  assert.equal(formatPlanShare(60, 0), '');
  assert.equal(formatPlanShare(60, 100), '60% of target');
});

test('the highlight fires at the configured share and the job can switch it off', () => {
  assert.equal(planShareIsHigh(50, 100, 0.5), true, 'exactly at the mark counts');
  assert.equal(planShareIsHigh(49, 100, 0.5), false);
  // A threshold outside (0, 1) is the job turning the highlight off, matching how the engine reads
  // the same number — not an always-on or always-off highlight.
  assert.equal(planShareIsHigh(100, 100, 0), false);
  assert.equal(planShareIsHigh(100, 100, 1), false);
});

// Counting copies as overwrites once reported 792350% for a first mirror.
test('a first mirror onto a near-empty target reports no displacement', () => {
  const plan: PlanDto = {
    owner: {} as PlanDto['owner'],
    header: { source_entries: 2, target_entries: 1, conflict_count: 0 } as PlanDto['header'],
    ops: [
      { side: 'target', action: 'copy', path: 'a', reason: 'fixture' },
      { side: 'target', action: 'copy', path: 'b', reason: 'fixture' },
    ],
    metas: [null, null],
    identical_count: 0,
    identical_bytes: 0,
    mtime_window_ms: 2000,
  };
  const totals = summarizeApplyReview(plan, [0, 1], [false, false], [true, true]);
  assert.equal(totals.copyCount, 2);
  assert.equal(totals.updateCount, 0);
  assert.equal(planShareIsHigh(totals.updateCount, totals.targetEntries, 0.5), false);
  assert.equal(formatPlanShare(totals.updateCount, totals.targetEntries), '');
});
