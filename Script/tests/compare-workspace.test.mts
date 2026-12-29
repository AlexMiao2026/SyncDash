import assert from 'node:assert/strict';
import test from 'node:test';
import {
  activeWorkspace,
  compareResultKey,
  emptyCompareWorkspaceRepository,
  compareScopeForJob,
  compareScopeFromIdentity,
  compareScopeKey,
  createCompareWorkspace,
  preferredTargetIndex,
  sameCompareIdentity,
  scopeWorkspace,
} from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import { reduceCompareWorkspaces } from '#core/application/compare-workspace/compareWorkspaceRepository.ts';
import { buildReviewedRowDecisions } from '#core/domain/compare/plan.ts';
import { computeExecutableIndices } from '#core/domain/compare/runScope.ts';
import { applyReviewKey } from '#core/application/operations/operationReview.ts';
import { summarizeApplyReview } from '#ui/features/apply-review/model/applyReviewTotals.ts';
import {
  identity,
  owner,
  operation,
  plan,
  scope,
  workspaceByResultKey,
  job,
  dispatch,
  publish,
  identicalRow,
} from './compareWorkspaceFixtures.mts';

test('workspace creation validates plan shape and derives executable review defaults', () => {
  const resultPlan = plan(owner('job-a', 0, 'rev-a', 1, 'A'));
  const workspace = createCompareWorkspace(resultPlan);

  assert.deepEqual(workspace.differences.rowIncluded, [true, false, true]);
  assert.deepEqual(workspace.differences.rowReversed, [false, false, false]);
  assert.equal(workspace.plan, resultPlan);
  assert.equal(workspace.differences.pathMode, 'relative');
  assert.throws(
    () => createCompareWorkspace({ ...resultPlan, metas: [] }),
    /exactly one entry per operation/,
  );
});

test('conflict decisions stay bound to exact rows, review totals and the execution scope', () => {
  const result = plan(owner('job-a', 0, 'rev', 14, 'A'));
  result.header.mode = 'sync';
  result.header.conflict_count = 1;
  result.header.conflict_choices = [{
    index: 1,
    keep_source: [operation('update', 'docs/conflict.txt')],
    keep_target: [],
    keep_both: [operation('move', 'kept'), operation('copy', 'kept'), operation('update', 'docs/conflict.txt')],
  }];
  const resultKey = compareResultKey(result.owner.identity);
  let repo = publish(emptyCompareWorkspaceRepository, result);
  const state = () => workspaceByResultKey(repo, resultKey)!.differences;
  const select = (choice: 'keep_both' | 'keep_source' | 'keep_target' | null) => {
    repo = dispatch(repo, { type: 'conflict_reviewed', resultKey, index: 1, choice });
  };
  const selected = (scope: number[]) => computeExecutableIndices(
    result, state().rowReversed, scope, state().rowIncluded, state().resolutions,
  );
  const identity = () => applyReviewKey(result.owner.identity, 'job-a', 'rev', 0, 1, {
    indices: [1], reversedRows: state().rowReversed, resolutions: state().resolutions,
  });
  select('keep_target');
  assert.deepEqual(selected([1]), []);
  select('keep_source');
  const first = identity();
  select('keep_both');
  assert.notEqual(identity(), first);
  assert.deepEqual(selected([0, 2]), [0, 2]);
  assert.deepEqual(selected([0, 1, 2]), [0, 1, 2]);
  const totals = summarizeApplyReview(result, selected([1]), state().rowReversed, state().rowIncluded, state().resolutions);
  assert.deepEqual([totals.copyCount, totals.moveCount, totals.updateCount, totals.transferBytes], [1, 1, 1, 256]);
  assert.equal(totals.skippedConflicts, 0);
  assert.equal(totals.checkedOutsideScope, 2);
  assert.equal(totals.conflictPreviews[0].steps.length, 3);
  assert.deepEqual(buildReviewedRowDecisions([1], state().rowReversed, state().resolutions), [
    { index: 1, direction_reversed: false, resolution: 'keep_both' },
  ]);
  select(null);
  assert.deepEqual(selected([0, 1, 2]), [0, 2]);
  assert.equal(result.ops[1].action, 'conflict');
});

test('switching jobs and targets preserves the complete exact-result workspace', () => {
  const planA = plan(owner('job-a', 1, 'rev-a', 11, 'A'));
  const planB = plan(owner('job-b', 0, 'rev-b', 21, 'B'));
  const keyA = compareResultKey(planA.owner.identity);
  let repository = publish(emptyCompareWorkspaceRepository, planA, 1);
  repository = dispatch(
    repository,
    { type: 'row_inclusion_replaced', resultKey: keyA, rowIncluded: [false, false, true] },
    { type: 'row_reversal_replaced', resultKey: keyA, rowReversed: [true, false, false] },
    { type: 'selected_result_types_changed', resultKey: keyA, resultTypes: new Set(['copy', 'delete']) },
    { type: 'difference_search_draft_changed', resultKey: keyA, requestId: 1, draft: 'docs' },
    { type: 'difference_search_applied', resultKey: keyA, requestId: 1, query: 'docs' },
    { type: 'folder_scope_changed', resultKey: keyA, folderScope: 'docs' },
    {
      type: 'advanced_filter_applied',
      resultKey: keyA,
      appliedFilter: { masks: ['*.tmp'], minimumMiB: 1, maximumMiB: 10, modifiedWithinDays: 7 },
    },
    { type: 'scope_folder_expansion_toggled', resultKey: keyA, folderPath: 'docs' },
    { type: 'scope_panel_collapsed_changed', resultKey: keyA, collapsed: false },
    { type: 'difference_sort_changed', resultKey: keyA, sort: { key: 's.path', dir: -1 } },
    { type: 'difference_grouping_changed', resultKey: keyA, grouped: false },
    { type: 'path_mode_changed', resultKey: keyA, pathMode: 'full' },
    { type: 'difference_folder_fold_toggled', resultKey: keyA, folderPath: 'archive' },
    { type: 'difference_viewport_changed', resultKey: keyA, viewport: { logicalTop: 37, scrollLeft: 18 } },
    { type: 'result_view_changed', resultKey: keyA, view: 'identical' },
    { type: 'identical_search_draft_changed', resultKey: keyA, requestId: 2, draft: 'same' },
    { type: 'identical_search_applied', resultKey: keyA, requestId: 2, query: 'same' },
    { type: 'identical_initial_load_started', resultKey: keyA, requestId: 3, query: 'same' },
    {
      type: 'identical_page_loaded',
      resultKey: keyA,
      requestId: 3,
      query: 'same',
      offset: 0,
      rows: [identicalRow('same.txt')],
      total: 1,
    },
    { type: 'identical_viewport_changed', resultKey: keyA, viewport: { scrollTop: 91, scrollLeft: 7 } },
  );
  repository = publish(repository, planB, 2);
  repository = reduceCompareWorkspaces(repository, {
    type: 'scope_touched',
    scope: compareScopeFromIdentity(planA.owner.identity),
  });

  const restored = activeWorkspace(repository, job('job-a', 'rev-a', ['/a0', '/a1'], 'A'), 1)!;
  assert.deepEqual(restored.differences.rowIncluded, [false, false, true]);
  assert.deepEqual(restored.differences.rowReversed, [true, false, false]);
  assert.deepEqual([...restored.differences.selectedResultTypes], ['copy', 'delete']);
  assert.equal(restored.differences.appliedSearch, 'docs');
  assert.deepEqual(restored.differences.appliedAdvancedFilter.masks, ['*.tmp']);
  assert.deepEqual(restored.differences.viewport, { logicalTop: 37, scrollLeft: 18 });
  assert.equal(restored.selectedView, 'identical');
  assert.deepEqual(restored.identical.viewport, { scrollTop: 91, scrollLeft: 7 });
  assert.equal(restored.identical.pages.status, 'ready');
  assert.ok(restored.reviewRevision > 0);
});

test('repository retains every reviewed scope and target selection follows the newest scope', () => {
  let repository = emptyCompareWorkspaceRepository;
  for (let index = 0; index < 100; index++) {
    repository = publish(repository, plan(owner(`job-${index}`, 0, `rev-${index}`, index + 1)), index + 1);
  }
  repository = reduceCompareWorkspaces(repository, {
    type: 'scope_touched',
    scope: scope('job-0', 0, 'rev-0'),
  });
  repository = publish(repository, plan(owner('job-new', 0, 'rev-new', 99)), 99);

  assert.equal(repository.scopes.length, 101);
  assert.ok(scopeWorkspace(repository, scope('job-0', 0, 'rev-0')));
  assert.ok(scopeWorkspace(repository, scope('job-1', 0, 'rev-1')));

  const multiTarget = job('multi', 'rev-multi', ['/0', '/1', '/2']);
  repository = publish(repository, plan(owner('multi', 2, 'rev-multi', 100)), 100);
  assert.equal(preferredTargetIndex(repository, multiTarget), 2);
  assert.equal(preferredTargetIndex(repository, job('multi', 'other', ['/0', '/1', '/2'])), 0);
});

test('result and scope selectors use stable identity rather than mutable display names', () => {
  const resultPlan = plan(owner('stable-id', 1, 'rev-a', 4, 'Original'));
  const repository = publish(emptyCompareWorkspaceRepository, resultPlan, 1);
  assert.ok(activeWorkspace(repository, job('stable-id', 'rev-a', ['/0', '/1'], 'Renamed'), 1));
  assert.equal(activeWorkspace(repository, job('replacement-id', 'rev-a', ['/0', '/1'], 'Original'), 1), null);
  assert.equal(activeWorkspace(repository, job('stable-id', 'rev-new', ['/0', '/1'], 'Renamed'), 1), null);
  assert.equal(compareScopeKey(compareScopeForJob(job('stable-id', 'rev-a', ['/0', '/1']), 1)), compareScopeKey(scope('stable-id', 1, 'rev-a')));
});

test('result IDs prevent a reused Compare run number from colliding after restart', () => {
  const beforeRestart = identity('stable-id', 1, 'rev-a', 4);
  const afterRestart = {
    ...beforeRestart,
    result_id: 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
  };
  assert.notEqual(compareResultKey(beforeRestart), compareResultKey(afterRestart));
  assert.equal(sameCompareIdentity(beforeRestart, afterRestart), false);
  assert.throws(
    () => compareResultKey({ ...beforeRestart, result_id: 'not-a-result-id' }),
    /canonical 128-bit hexadecimal value/,
  );
});
