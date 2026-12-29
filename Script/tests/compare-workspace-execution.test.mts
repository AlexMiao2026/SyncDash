import assert from 'node:assert/strict';
import test from 'node:test';
import {
  compareResultKey,
  emptyCompareWorkspaceRepository,
  compareScopeFromIdentity,
  compareScopeKey,
  createCompareWorkspace,
  scopeWorkspace,
} from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import {
  deriveWorkspaceExecutionAccess,
  reconcileExecutionStatus,
} from '#core/application/compare-workspace/compareWorkspaceExecution.ts';
import { reduceCompareWorkspaces } from '#core/application/compare-workspace/compareWorkspaceRepository.ts';
import type { CompareScopeExecutionStatusDto } from '#core/types/generated/CompareScopeExecutionStatusDto.ts';
import {
  owner,
  plan,
  scope,
  workspaceByResultKey,
  fresh,
  snapshot,
  dispatch,
  publish,
  identicalRow,
} from './compareWorkspaceFixtures.mts';

test('execution reconciliation is scope-fenced and monotonic by verification epoch', () => {
  const executionScope = scope('job-a', 0, 'rev-a');
  const awaiting: CompareScopeExecutionStatusDto = {
    status: 'awaiting_compare',
    scope: executionScope,
    attempt: { verification_epoch: 2, compare_run_id: null },
  };
  const comparing: CompareScopeExecutionStatusDto = {
    status: 'comparing',
    scope: executionScope,
    attempt: { verification_epoch: 2, compare_run_id: 8 },
  };
  const resultPlan = plan(owner('job-a', 0, 'rev-a', 8));
  const currentFresh = fresh(resultPlan, 2);

  assert.equal(reconcileExecutionStatus(null, awaiting), awaiting);
  assert.equal(reconcileExecutionStatus(awaiting, comparing), comparing);
  assert.equal(reconcileExecutionStatus(comparing, currentFresh), currentFresh);
  assert.equal(reconcileExecutionStatus(currentFresh, comparing), currentFresh);
  assert.equal(
    reconcileExecutionStatus(currentFresh, fresh(plan(owner('job-a', 0, 'rev-a', 7)), 1)),
    currentFresh,
  );
  assert.equal(
    reconcileExecutionStatus(currentFresh, { status: 'unavailable', scope: executionScope }),
    currentFresh,
  );
  const expired: CompareScopeExecutionStatusDto = {
    status: 'expired',
    scope: executionScope,
    attempt: currentFresh.attempt,
    reason: 'application_restarted',
  };
  assert.equal(reconcileExecutionStatus(currentFresh, expired), expired);
  assert.equal(
    reconcileExecutionStatus(expired, fresh(resultPlan, 2)),
    expired,
  );
  assert.equal(
    reconcileExecutionStatus(currentFresh, fresh(plan(owner('job-b', 0, 'rev-b', 9)), 3)),
    currentFresh,
  );
});

test('execution access preserves view-only results and authorizes only the exact fresh identity', () => {
  const olderPlan = plan(owner('job-a', 0, 'rev-a', 1));
  const newerPlan = plan(owner('job-a', 0, 'rev-a', 2));
  const workspace = createCompareWorkspace(olderPlan);
  assert.deepEqual(deriveWorkspaceExecutionAccess(workspace, fresh(olderPlan, 1)), {
    status: 'executable',
    verificationEpoch: 1,
  });
  assert.deepEqual(deriveWorkspaceExecutionAccess(workspace, fresh(newerPlan, 2)), {
    status: 'view_only',
    reason: 'superseded',
    replacement: newerPlan.owner.identity,
  });
  assert.equal(deriveWorkspaceExecutionAccess(workspace, null).status, 'view_only');
  assert.equal(deriveWorkspaceExecutionAccess(workspace, {
    status: 'cancelled',
    scope: compareScopeFromIdentity(olderPlan.owner.identity),
    attempt: { verification_epoch: 2, compare_run_id: 3 },
  }).status, 'view_only');
});

test('execution expiry and an active Compare reject stale row-edit actions in the reducer', () => {
  const resultPlan = plan(owner('job-a', 0, 'rev-a', 1));
  const resultKey = compareResultKey(resultPlan.owner.identity);
  const resultScope = compareScopeFromIdentity(resultPlan.owner.identity);
  let repository = publish(emptyCompareWorkspaceRepository, resultPlan, 1);
  repository = reduceCompareWorkspaces(repository, {
    type: 'execution_status_received',
    execution: {
      status: 'expired',
      scope: resultScope,
      attempt: { verification_epoch: 1, compare_run_id: 1 },
      reason: 'write_started',
    },
  });
  const beforeExpiryEdit = workspaceByResultKey(repository, resultKey)!;
  repository = dispatch(
    repository,
    { type: 'row_inclusion_replaced', resultKey, rowIncluded: [false, false, false] },
    { type: 'row_reversal_replaced', resultKey, rowReversed: [true, false, false] },
  );
  assert.equal(workspaceByResultKey(repository, resultKey), beforeExpiryEdit);

  const newerPlan = plan(owner('job-b', 0, 'rev-b', 2));
  repository = publish(repository, newerPlan, 2);
  const newerKey = compareResultKey(newerPlan.owner.identity);
  repository = reduceCompareWorkspaces(repository, {
    type: 'compare_activity_started',
    scope: compareScopeFromIdentity(newerPlan.owner.identity),
    requestId: 1,
    origin: { kind: 'interactive' },
  });
  const beforeActiveCompareEdit = workspaceByResultKey(repository, newerKey)!;
  repository = reduceCompareWorkspaces(repository, {
    type: 'row_inclusion_replaced',
    resultKey: newerKey,
    rowIncluded: [false, false, false],
  });
  assert.equal(workspaceByResultKey(repository, newerKey), beforeActiveCompareEdit);
});

test('compare activity transitions and async completions are request-fenced', () => {
  const activityScope = scope('job-a', 0, 'rev-a');
  const scopeKey = compareScopeKey(activityScope);
  let repository = reduceCompareWorkspaces(emptyCompareWorkspaceRepository, {
    type: 'compare_activity_started',
    scope: activityScope,
    requestId: 5,
    origin: { kind: 'interactive' },
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'compare_activity_finished', scopeKey, requestId: 4,
  });
  assert.equal(scopeWorkspace(repository, activityScope)?.activity.status, 'comparing');
  repository = dispatch(
    repository,
    { type: 'compare_activity_failed', scopeKey, requestId: 5, error: 'cancel failed' },
  );
  assert.equal(scopeWorkspace(repository, activityScope)?.activity.status, 'failed');
  repository = reduceCompareWorkspaces(repository, {
    type: 'compare_activity_finished', scopeKey, requestId: 5,
  });
  assert.equal(scopeWorkspace(repository, activityScope)?.activity.status, 'idle');
});

test('job revision and deletion expiry preserve evidence while invalidated scopes become view-only', () => {
  const activePlan = plan(owner('job-a', 0, 'rev-old', 1, 'Old'));
  const candidatePlan = plan(owner('job-a', 0, 'rev-old', 2, 'Old'));
  const currentPlan = plan(owner('job-a', 0, 'rev-current', 3, 'Current'));
  const otherPlan = plan(owner('job-b', 0, 'rev-b', 4, 'Other'));
  const activeKey = compareResultKey(activePlan.owner.identity);
  const candidateKey = compareResultKey(candidatePlan.owner.identity);
  const oldScopeIdentity = compareScopeFromIdentity(activePlan.owner.identity);
  const currentScopeIdentity = compareScopeFromIdentity(currentPlan.owner.identity);
  const otherScopeIdentity = compareScopeFromIdentity(otherPlan.owner.identity);
  let repository = publish(emptyCompareWorkspaceRepository, activePlan, 1);
  repository = dispatch(
    repository,
    { type: 'row_inclusion_replaced', resultKey: activeKey, rowIncluded: [false, false, true] },
    { type: 'result_view_changed', resultKey: activeKey, view: 'identical' },
    { type: 'identical_search_draft_changed', resultKey: activeKey, requestId: 1, draft: 'docs' },
    { type: 'identical_search_applied', resultKey: activeKey, requestId: 1, query: 'docs' },
    { type: 'identical_initial_load_started', resultKey: activeKey, requestId: 2, query: 'docs' },
    {
      type: 'identical_page_loaded',
      resultKey: activeKey,
      requestId: 2,
      query: 'docs',
      offset: 0,
      rows: [identicalRow('docs/a.txt')],
      total: 1,
    },
    { type: 'identical_viewport_changed', resultKey: activeKey, viewport: { scrollTop: 91, scrollLeft: 7 } },
    {
      type: 'autoscan_compare_published',
      snapshot: snapshot(candidatePlan, fresh(candidatePlan, 2)),
      generation: 1,
      ticketId: 1,
    },
    { type: 'result_view_changed', resultKey: candidateKey, view: 'identical' },
    { type: 'identical_viewport_changed', resultKey: candidateKey, viewport: { scrollTop: 45, scrollLeft: 6 } },
  );
  repository = publish(repository, currentPlan, 3);
  repository = publish(repository, otherPlan, 4);

  const oldScopeBefore = scopeWorkspace(repository, oldScopeIdentity)!;
  const activeBefore = oldScopeBefore.active!;
  const candidateBefore = oldScopeBefore.candidate!.workspace;
  const currentScopeBefore = scopeWorkspace(repository, currentScopeIdentity)!;
  const otherScopeBefore = scopeWorkspace(repository, otherScopeIdentity)!;
  assert.equal(oldScopeBefore.execution?.status, 'fresh');

  repository = reduceCompareWorkspaces(repository, {
    type: 'job_execution_expired',
    jobId: 'job-a',
    configRevision: 'rev-old',
    reason: 'job_changed',
  });

  const oldScopeAfter = scopeWorkspace(repository, oldScopeIdentity)!;
  assert.equal(oldScopeAfter.active, activeBefore);
  assert.equal(oldScopeAfter.candidate?.workspace, candidateBefore);
  assert.equal(oldScopeAfter.active?.retention.status, 'retained');
  assert.equal(oldScopeAfter.candidate?.workspace.retention.status, 'retained');
  assert.deepEqual(oldScopeAfter.active?.differences.rowIncluded, [false, false, true]);
  assert.equal(oldScopeAfter.active?.selectedView, 'identical');
  assert.deepEqual(oldScopeAfter.active?.identical.viewport, { scrollTop: 91, scrollLeft: 7 });
  assert.equal(oldScopeAfter.active?.identical.pages.status, 'ready');
  assert.equal(oldScopeAfter.candidate?.workspace.selectedView, 'identical');
  assert.deepEqual(oldScopeAfter.candidate?.workspace.identical.viewport, { scrollTop: 45, scrollLeft: 6 });
  assert.deepEqual(oldScopeAfter.execution, {
    status: 'expired',
    scope: oldScopeBefore.execution?.scope,
    attempt: oldScopeBefore.execution?.attempt,
    reason: 'job_changed',
  });
  assert.deepEqual(deriveWorkspaceExecutionAccess(activeBefore, oldScopeAfter.execution), {
    status: 'view_only',
    reason: 'execution_expired',
    replacement: null,
  });
  assert.deepEqual(deriveWorkspaceExecutionAccess(candidateBefore, oldScopeAfter.execution), {
    status: 'view_only',
    reason: 'execution_expired',
    replacement: null,
  });
  assert.equal(scopeWorkspace(repository, currentScopeIdentity), currentScopeBefore);
  assert.equal(scopeWorkspace(repository, otherScopeIdentity), otherScopeBefore);

  const expiredOldScope = oldScopeAfter;
  const currentWorkspace = currentScopeBefore.active!;
  repository = reduceCompareWorkspaces(repository, {
    type: 'job_execution_expired',
    jobId: 'job-a',
    reason: 'job_deleted',
  });

  const deletedOldScope = scopeWorkspace(repository, oldScopeIdentity)!;
  const deletedCurrentScope = scopeWorkspace(repository, currentScopeIdentity)!;
  assert.equal(deletedOldScope, expiredOldScope);
  assert.equal(deletedOldScope.execution?.status, 'expired');
  if (deletedOldScope.execution?.status === 'expired') {
    assert.equal(deletedOldScope.execution.reason, 'job_changed');
  }
  assert.equal(deletedCurrentScope.active, currentWorkspace);
  assert.equal(deletedCurrentScope.execution?.status, 'expired');
  if (deletedCurrentScope.execution?.status === 'expired') {
    assert.equal(deletedCurrentScope.execution.reason, 'job_deleted');
  }
  assert.deepEqual(deriveWorkspaceExecutionAccess(currentWorkspace, deletedCurrentScope.execution), {
    status: 'view_only',
    reason: 'execution_expired',
    replacement: null,
  });
  assert.equal(scopeWorkspace(repository, otherScopeIdentity), otherScopeBefore);
  assert.ok(workspaceByResultKey(repository, activeKey));
  assert.ok(workspaceByResultKey(repository, candidateKey));
  assert.ok(workspaceByResultKey(repository, compareResultKey(currentPlan.owner.identity)));
});
