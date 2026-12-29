import assert from 'node:assert/strict';
import test from 'node:test';
import {
  compareResultKey,
  emptyCompareWorkspaceRepository,
  compareScopeFromIdentity,
  compareScopeKey,
  scopeWorkspace,
} from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import { reduceCompareWorkspaces } from '#core/application/compare-workspace/compareWorkspaceRepository.ts';
import {
  owner,
  plan,
  scope,
  workspaceByResultKey,
  fresh,
  snapshot,
  found,
  missing,
  dispatch,
  publish,
} from './compareWorkspaceFixtures.mts';

test('exact workspace lookup fences stale responses and preserves review state when evidence is missing', () => {
  const resultPlan = plan(owner('job-a', 0, 'rev-a', 7, 'A'));
  const resultKey = compareResultKey(resultPlan.owner.identity);
  let repository = publish(emptyCompareWorkspaceRepository, resultPlan, 1);
  repository = dispatch(
    repository,
    { type: 'row_inclusion_replaced', resultKey, rowIncluded: [false, false, true] },
    { type: 'workspace_lookup_started', workspace: workspaceByResultKey(repository, resultKey)!, requestId: 10 },
    {
      type: 'workspace_lookup_completed',
      resultKey,
      requestId: 9,
      lookup: missing(compareScopeFromIdentity(resultPlan.owner.identity)),
    },
  );
  assert.equal(workspaceByResultKey(repository, resultKey)?.retention.status, 'checking');
  repository = reduceCompareWorkspaces(repository, {
    type: 'workspace_lookup_completed',
    resultKey,
    requestId: 10,
    lookup: missing(compareScopeFromIdentity(resultPlan.owner.identity), {
      status: 'expired',
      scope: compareScopeFromIdentity(resultPlan.owner.identity),
      attempt: { verification_epoch: 1, compare_run_id: 7 },
      reason: 'application_restarted',
    }),
  });
  const missingWorkspace = workspaceByResultKey(repository, resultKey)!;
  assert.equal(missingWorkspace.retention.status, 'missing');
  assert.equal(scopeWorkspace(repository, compareScopeFromIdentity(resultPlan.owner.identity))?.execution?.status, 'expired');
  assert.deepEqual(missingWorkspace.differences.rowIncluded, [false, false, true]);
  assert.equal(missingWorkspace.plan, resultPlan);

  repository = dispatch(
    repository,
    { type: 'workspace_lookup_started', workspace: workspaceByResultKey(repository, resultKey)!, requestId: 11 },
    {
      type: 'workspace_lookup_completed',
      resultKey,
      requestId: 11,
      lookup: found(snapshot({ ...resultPlan, owner: { ...resultPlan.owner, job_name: 'Renamed' } }, fresh(resultPlan, 1))),
    },
  );
  assert.equal(workspaceByResultKey(repository, resultKey)?.retention.status, 'retained');
  assert.deepEqual(workspaceByResultKey(repository, resultKey)?.differences.rowIncluded, [false, false, true]);
});

test('exact lookup preserves captured review state but never displaces a newer active result', () => {
  const capturedPlan = plan(owner('job-a', 0, 'rev-a', 1));
  const capturedKey = compareResultKey(capturedPlan.owner.identity);
  let repository = publish(emptyCompareWorkspaceRepository, capturedPlan, 1);
  repository = reduceCompareWorkspaces(repository, {
    type: 'row_inclusion_replaced',
    resultKey: capturedKey,
    rowIncluded: [false, false, true],
  });
  const captured = workspaceByResultKey(repository, capturedKey)!;
  assert.ok(workspaceByResultKey(repository, capturedKey));
  repository = dispatch(
    repository,
    { type: 'workspace_lookup_started', workspace: captured, requestId: 10 },
    {
      type: 'workspace_lookup_completed',
      resultKey: capturedKey,
      requestId: 10,
      lookup: found(snapshot(capturedPlan, fresh(capturedPlan, 1))),
    },
  );
  assert.deepEqual(workspaceByResultKey(repository, capturedKey)?.differences.rowIncluded, [false, false, true]);

  const newerPlan = plan(owner('job-a', 0, 'rev-a', 2));
  repository = reduceCompareWorkspaces(repository, {
    type: 'workspace_lookup_started',
    workspace: workspaceByResultKey(repository, capturedKey)!,
    requestId: 11,
  });
  repository = publish(repository, newerPlan, 2);
  repository = reduceCompareWorkspaces(repository, {
    type: 'workspace_lookup_completed',
    resultKey: capturedKey,
    requestId: 11,
    lookup: found(snapshot(capturedPlan, fresh(capturedPlan, 1))),
  });
  assert.equal(
    scopeWorkspace(repository, compareScopeFromIdentity(newerPlan.owner.identity))?.active?.key,
    compareResultKey(newerPlan.owner.identity),
  );
});

test('scope restoration uses exact request and scope fences for found and missing outcomes', () => {
  const restoredPlan = plan(owner('job-a', 0, 'rev-a', 5));
  const restoredScope = compareScopeFromIdentity(restoredPlan.owner.identity);
  const scopeKey = compareScopeKey(restoredScope);
  let repository = dispatch(
    emptyCompareWorkspaceRepository,
    { type: 'scope_restore_started', scope: restoredScope, requestId: 1 },
    { type: 'scope_restore_started', scope: restoredScope, requestId: 2 },
    {
      type: 'scope_restore_completed',
      scopeKey,
      requestId: 1,
      lookup: found(snapshot(restoredPlan, fresh(restoredPlan, 1))),
    },
  );
  assert.equal(scopeWorkspace(repository, restoredScope)?.active, null);
  repository = reduceCompareWorkspaces(repository, {
    type: 'scope_restore_completed',
    scopeKey,
    requestId: 2,
    lookup: found(snapshot(restoredPlan, fresh(restoredPlan, 1))),
  });
  assert.equal(scopeWorkspace(repository, restoredScope)?.active?.key, compareResultKey(restoredPlan.owner.identity));

  repository = dispatch(
    repository,
    { type: 'scope_restore_started', scope: restoredScope, requestId: 3 },
    {
      type: 'scope_restore_completed',
      scopeKey,
      requestId: 3,
      lookup: missing(restoredScope),
    },
  );
  assert.equal(scopeWorkspace(repository, restoredScope)?.active?.retention.status, 'missing');

  const newerPlan = plan(owner('job-a', 0, 'rev-a', 6));
  repository = reduceCompareWorkspaces(repository, {
    type: 'scope_restore_started', scope: restoredScope, requestId: 4,
  });
  repository = publish(repository, newerPlan, 2);
  repository = reduceCompareWorkspaces(repository, {
    type: 'scope_restore_completed',
    scopeKey,
    requestId: 4,
    lookup: missing(restoredScope),
  });
  assert.equal(scopeWorkspace(repository, restoredScope)?.active?.key, compareResultKey(newerPlan.owner.identity));
  assert.equal(scopeWorkspace(repository, restoredScope)?.active?.retention.status, 'retained');
});

test('wrong-scope restoration responses terminate explicitly instead of remaining loading', () => {
  const requestedScope = scope('job-a', 0, 'rev-a');
  const scopeKey = compareScopeKey(requestedScope);
  const wrongScope = scope('job-a', 0, 'rev-b');
  let repository = dispatch(
    emptyCompareWorkspaceRepository,
    { type: 'scope_restore_started', scope: requestedScope, requestId: 1 },
    {
      type: 'scope_restore_completed',
      scopeKey,
      requestId: 1,
      lookup: missing(wrongScope),
    },
  );
  assert.equal(scopeWorkspace(repository, requestedScope)?.restoration.status, 'failed');
  const wrongPlan = plan(owner('job-a', 0, 'rev-b', 3));
  repository = dispatch(
    repository,
    { type: 'scope_restore_started', scope: requestedScope, requestId: 2 },
    {
      type: 'scope_restore_completed',
      scopeKey,
      requestId: 2,
      lookup: found(snapshot(wrongPlan, fresh(wrongPlan, 2))),
    },
  );
  assert.equal(scopeWorkspace(repository, requestedScope)?.restoration.status, 'failed');
});

test('internally inconsistent lookup responses fail closed for restore and exact reconciliation', () => {
  const requestedScope = scope('job-a', 0, 'rev-a');
  const scopeKey = compareScopeKey(requestedScope);
  let repository = dispatch(
    emptyCompareWorkspaceRepository,
    { type: 'scope_restore_started', scope: requestedScope, requestId: 1 },
    {
      type: 'scope_restore_completed',
      scopeKey,
      requestId: 1,
      lookup: missing(requestedScope, {
        status: 'awaiting_compare',
        scope: requestedScope,
        attempt: { verification_epoch: 1, compare_run_id: 9 },
      }),
    },
  );
  assert.equal(scopeWorkspace(repository, requestedScope)?.restoration.status, 'failed');

  const resultPlan = plan(owner('job-a', 0, 'rev-a', 9));
  const resultKey = compareResultKey(resultPlan.owner.identity);
  repository = publish(repository, resultPlan, 1);
  repository = dispatch(
    repository,
    { type: 'workspace_lookup_started', workspace: workspaceByResultKey(repository, resultKey)!, requestId: 2 },
    {
      type: 'workspace_lookup_completed',
      resultKey,
      requestId: 2,
      lookup: found(snapshot(resultPlan, {
        status: 'fresh',
        scope: requestedScope,
        attempt: { verification_epoch: 1, compare_run_id: 11 },
        owner: owner('job-a', 0, 'rev-a', 10),
      })),
    },
  );
  assert.equal(workspaceByResultKey(repository, resultKey)?.retention.status, 'check_failed');
});

test('transient restoration scopes never discard retained evidence', () => {
  let repository = emptyCompareWorkspaceRepository;
  for (let index = 0; index < 100; index += 1) {
    repository = publish(
      repository,
      plan(owner(`job-${index}`, 0, `rev-${index}`, index + 1)),
      index + 1,
    );
  }
  const oldestScope = scope('job-0', 0, 'rev-0');
  const transientScope = scope('no-result', 0, 'rev-none');
  repository = reduceCompareWorkspaces(repository, {
    type: 'scope_restore_started',
    scope: transientScope,
    requestId: 99,
  });
  assert.ok(scopeWorkspace(repository, oldestScope)?.active);
  assert.equal(repository.scopes.filter((entry) => entry.active || entry.candidate).length, 100);
  repository = reduceCompareWorkspaces(repository, {
    type: 'scope_restore_completed',
    scopeKey: compareScopeKey(transientScope),
    requestId: 99,
    lookup: missing(transientScope),
  });
  assert.ok(scopeWorkspace(repository, oldestScope)?.active);
});
