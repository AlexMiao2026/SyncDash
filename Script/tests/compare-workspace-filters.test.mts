import assert from 'node:assert/strict';
import test from 'node:test';
import {
  compareResultKey,
  emptyCompareWorkspaceRepository,
} from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import { reduceCompareWorkspaces } from '#core/application/compare-workspace/compareWorkspaceRepository.ts';
import {
  owner,
  plan,
  workspaceByResultKey,
  dispatch,
  publish,
  identicalRow,
} from './compareWorkspaceFixtures.mts';

test('advanced filters publish atomically and reject invalid scope criteria', () => {
  const resultPlan = plan(owner('job-a', 0, 'rev-a', 1));
  const resultKey = compareResultKey(resultPlan.owner.identity);
  const repository = publish(emptyCompareWorkspaceRepository, resultPlan, 1);
  const originalWorkspace = workspaceByResultKey(repository, resultKey)!;

  assert.throws(() => reduceCompareWorkspaces(repository, {
    type: 'advanced_filter_applied',
    resultKey,
    appliedFilter: { masks: ['*.log'], minimumMiB: 8, maximumMiB: 4, modifiedWithinDays: null },
  }), /Advanced filter is invalid/);
  assert.equal(workspaceByResultKey(repository, resultKey), originalWorkspace);

  const applied = reduceCompareWorkspaces(repository, {
    type: 'advanced_filter_applied',
    resultKey,
    appliedFilter: {
      masks: ['  *.log  ', '', '/cache/'],
      minimumMiB: 1,
      maximumMiB: 8,
      modifiedWithinDays: 7,
    },
  });
  const appliedWorkspace = workspaceByResultKey(applied, resultKey)!;
  assert.deepEqual(appliedWorkspace.differences.appliedAdvancedFilter, {
    masks: ['*.log', '/cache/'],
    minimumMiB: 1,
    maximumMiB: 8,
    modifiedWithinDays: 7,
  });
  assert.equal(appliedWorkspace.reviewRevision, originalWorkspace.reviewRevision + 1);
  assert.equal(appliedWorkspace.differences.maskInputRevision, 1);
  assert.deepEqual(appliedWorkspace.differences.maskResolution, {
    status: 'unresolved',
    inputRevision: 1,
  });

  const unchanged = reduceCompareWorkspaces(applied, {
    type: 'advanced_filter_applied',
    resultKey,
    appliedFilter: {
      masks: ['*.log', '/cache/'],
      minimumMiB: 1,
      maximumMiB: 8,
      modifiedWithinDays: 7,
    },
  });
  assert.equal(unchanged, applied);
});

test('mask resolution is fenced by exact result, input revision, request, and row count', () => {
  const resultPlan = plan(owner('job-a', 0, 'rev-a', 1));
  const resultKey = compareResultKey(resultPlan.owner.identity);
  let repository = publish(emptyCompareWorkspaceRepository, resultPlan, 1);
  repository = reduceCompareWorkspaces(repository, {
    type: 'advanced_filter_applied',
    resultKey,
    appliedFilter: { masks: ['*.log'], minimumMiB: null, maximumMiB: null, modifiedWithinDays: null },
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'mask_resolution_started', resultKey, inputRevision: 1, requestId: 7,
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'row_reversal_replaced', resultKey, rowReversed: [true, false, false],
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'mask_resolution_succeeded',
    resultKey,
    inputRevision: 1,
    requestId: 7,
    excludedByRow: [true, false, false],
  });
  assert.equal(workspaceByResultKey(repository, resultKey)?.differences.maskResolution.status, 'unresolved');
  repository = dispatch(
    repository,
    { type: 'mask_resolution_started', resultKey, inputRevision: 2, requestId: 8 },
    {
      type: 'mask_resolution_succeeded',
      resultKey,
      inputRevision: 2,
      requestId: 8,
      excludedByRow: [true],
    },
  );
  assert.equal(workspaceByResultKey(repository, resultKey)?.differences.maskResolution.status, 'pending');
  repository = reduceCompareWorkspaces(repository, {
    type: 'mask_resolution_succeeded',
    resultKey,
    inputRevision: 2,
    requestId: 8,
    excludedByRow: [true, false, false],
  });
  assert.deepEqual(workspaceByResultKey(repository, resultKey)?.differences.maskResolution, {
    status: 'ready',
    inputRevision: 2,
    requestId: 8,
    excludedByRow: [true, false, false],
  });
});

test('Identical pagination unions pages and preserves loaded evidence on load-more failure', () => {
  const resultPlan = plan(owner('job-a', 0, 'rev-a', 1));
  const resultKey = compareResultKey(resultPlan.owner.identity);
  let repository = publish(emptyCompareWorkspaceRepository, resultPlan, 1);
  repository = dispatch(
    repository,
    { type: 'identical_search_draft_changed', resultKey, requestId: 1, draft: 'docs' },
    { type: 'identical_search_applied', resultKey, requestId: 1, query: 'docs' },
    { type: 'identical_initial_load_started', resultKey, requestId: 10, query: 'docs' },
    {
      type: 'identical_page_loaded',
      resultKey,
      requestId: 9,
      query: 'docs',
      offset: 0,
      rows: [identicalRow('stale.txt')],
      total: 2,
    },
    {
      type: 'identical_page_loaded',
      resultKey,
      requestId: 10,
      query: 'docs',
      offset: 0,
      rows: [identicalRow('docs/a.txt')],
      total: 2,
    },
    { type: 'identical_load_more_started', resultKey, requestId: 11, query: 'docs', offset: 1 },
    {
      type: 'identical_page_failed',
      resultKey,
      requestId: 11,
      query: 'docs',
      error: 'offline',
    },
  );
  let pages = workspaceByResultKey(repository, resultKey)?.identical.pages;
  assert.equal(pages?.status, 'load_more_failed');
  if (pages?.status === 'load_more_failed') assert.deepEqual(pages.rows.map((row) => row.path), ['docs/a.txt']);

  repository = dispatch(
    repository,
    { type: 'identical_load_more_started', resultKey, requestId: 12, query: 'docs', offset: 1 },
    {
      type: 'identical_page_loaded',
      resultKey,
      requestId: 12,
      query: 'docs',
      offset: 1,
      rows: [identicalRow('docs/b.txt')],
      total: 2,
    },
  );
  pages = workspaceByResultKey(repository, resultKey)?.identical.pages;
  assert.equal(pages?.status, 'ready');
  if (pages?.status === 'ready') assert.deepEqual(pages.rows.map((row) => row.path), ['docs/a.txt', 'docs/b.txt']);
});
