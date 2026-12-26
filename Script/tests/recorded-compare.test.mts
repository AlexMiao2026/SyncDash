import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import { createCompareWorkspace } from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import { buildLayout, flattenLayout, layoutFolderPaths } from '#core/domain/compare/grouping.ts';
import {
  buildReviewedRowDecisions, canReverseOperation, effectiveOperation, rowMetadata,
  type PlanDto, type ResultType,
} from '#core/domain/compare/plan.ts';
import {
  buildRunScopeModel, computeExecutableIndices, computeInScopeIndices, EMPTY_ADVANCED_SCOPE_FILTER,
} from '#core/domain/compare/runScope.ts';
import { summarizeApplyReview } from '#ui/features/apply-review/model/applyReviewTotals.ts';

function recordedWorkspace(name: 'windows-mirror' | 'macos-conflicts') {
  const file = new URL(`../../tests/fixtures/recorded/${name}.json`, import.meta.url);
  const { plan }: { plan: Omit<PlanDto, 'owner'> } = JSON.parse(readFileSync(file, 'utf8'));
  return createCompareWorkspace({
    ...plan,
    owner: {
      job_name: name,
      identity: {
        result_id: (name === 'windows-mirror' ? '1' : '2').repeat(32),
        job_id: name, target_index: 0, config_revision: 'fixture', compare_run_id: 1,
      },
    },
  });
}

function scope(plan: PlanDto, types: ResultType[], reversedRows: boolean[] = []) {
  return computeInScopeIndices({
    plan, reversedRows, selectedResultTypes: new Set(types),
    searchQuery: '', folderScope: null, advancedFilter: EMPTY_ADVANCED_SCOPE_FILTER, excludedByMask: [],
  });
}

test('recorded Windows mirror keeps moves and removals in engine order through sorting and folding', () => {
  const { plan, differences: { rowIncluded, rowReversed } } = recordedWorkspace('windows-mirror');
  const counts = buildRunScopeModel(plan, rowReversed).countByResultType;
  assert.equal(counts.copy, 27);
  assert.equal(counts.move, 2);
  assert.equal(counts.update, 30);
  assert.equal(counts.delete, 21);

  const inScopeIndices = scope(plan, ['move', 'delete']);
  const input = { plan, reversedRows: rowReversed, inScopeIndices };
  const sorted = buildLayout({ ...input, grouped: false, sort: { key: 'action', dir: -1 } });
  assert.equal(plan.ops[sorted.displayOrder[0]].action, 'delete_dir');
  const grouped = buildLayout({ ...input, grouped: true, sort: { key: 't.path', dir: -1 } });
  const folded = flattenLayout(grouped, new Set(layoutFolderPaths(grouped)));
  assert.ok(folded.length > 0 && folded.every((row) => typeof row !== 'number'));

  const indices = computeExecutableIndices(plan, rowReversed, inScopeIndices, rowIncluded);
  const review = buildReviewedRowDecisions(indices, rowReversed);
  assert.deepEqual(review.map(({ index }) => plan.ops[index].action), [
    'move', 'move', ...Array(11).fill('delete'), ...Array(10).fill('delete_dir'),
  ]);
  assert.deepEqual(indices, [...grouped.displayOrder].sort((a, b) => a - b));
  const totals = summarizeApplyReview(plan, indices, rowReversed, rowIncluded);
  assert.equal(totals.checkedOutsideScope, counts.copy + 30);
  assert.equal(totals.deleteCount, 21);
  assert.deepEqual(totals.deletionSides, [
    { side: 'target', deletes: 11, entries: plan.header.target_entries },
    { side: 'source', deletes: 0, entries: plan.header.source_entries },
  ]);
});

test('recorded Windows updates use the destination measurement when reversed in review', () => {
  const { plan, differences: { rowIncluded } } = recordedWorkspace('windows-mirror');
  const reversed = plan.ops.map((op) => op.action === 'update');
  const indices = computeExecutableIndices(plan, reversed, scope(plan, ['update'], reversed), rowIncluded);
  assert.equal(indices.length, 30);
  assert.ok(indices.some((index) => plan.metas[index]?.dst?.size !== plan.ops[index].size));
  let bytes = 0;
  for (const index of indices) {
    const original = plan.metas[index]?.dst;
    assert.ok(original);
    const operation = effectiveOperation(plan, reversed, index);
    assert.equal(operation.side, 'source');
    assert.equal(operation.size, original.size);
    assert.equal(operation.hash, null);
    bytes += original.size;
  }
  const totals = summarizeApplyReview(plan, indices, reversed, rowIncluded);
  assert.equal(totals.reversedCount, 30);
  assert.equal(totals.transferBytes, bytes);
});

test('recorded macOS conflicts stay report-only even with matching measurements and every row checked', () => {
  const { plan, differences: { rowIncluded } } = recordedWorkspace('macos-conflicts');
  const conflicts = scope(plan, ['conflict']);
  assert.equal(conflicts.length, 503);
  assert.equal(conflicts.length, plan.ops.length);
  assert.equal(rowIncluded.some(Boolean), false);
  for (const index of conflicts) {
    const { src, dst } = rowMetadata(plan, index);
    assert.ok(src);
    assert.deepEqual(dst, src);
    assert.equal(canReverseOperation(plan, index), false);
  }
  const checked = plan.ops.map(() => true);
  assert.deepEqual(computeExecutableIndices(plan, [], conflicts, checked), []);
});
