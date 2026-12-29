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
  fresh,
  snapshot,
  publish,
} from './compareWorkspaceFixtures.mts';

test('AutoScan stages newer candidates without replacing active review state', () => {
  const first = plan(owner('job-a', 0, 'rev-a', 1));
  const second = plan(owner('job-a', 0, 'rev-a', 2));
  const third = plan(owner('job-a', 0, 'rev-a', 3));
  let repository = publish(emptyCompareWorkspaceRepository, first, 1);
  const firstKey = compareResultKey(first.owner.identity);
  repository = reduceCompareWorkspaces(repository, {
    type: 'row_inclusion_replaced',
    resultKey: firstKey,
    rowIncluded: [false, false, true],
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(second, fresh(second, 2)),
    generation: 4,
    ticketId: 20,
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(third, fresh(third, 3)),
    generation: 5,
    ticketId: 21,
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(second, fresh(second, 2)),
    generation: 4,
    ticketId: 19,
  });

  const retainedScope = scopeWorkspace(repository, compareScopeFromIdentity(first.owner.identity))!;
  assert.equal(retainedScope.active?.key, firstKey);
  assert.deepEqual(retainedScope.active?.differences.rowIncluded, [false, false, true]);
  assert.equal(retainedScope.candidate?.workspace.key, compareResultKey(third.owner.identity));
  assert.deepEqual(retainedScope.candidate?.origin, { kind: 'auto_scan', generation: 5, ticketId: 21 });
});

test('candidate adoption and dismissal are exact-result fenced', () => {
  const first = plan(owner('job-a', 0, 'rev-a', 1));
  const second = plan(owner('job-a', 0, 'rev-a', 2));
  const third = plan(owner('job-a', 0, 'rev-a', 3));
  let repository = publish(emptyCompareWorkspaceRepository, first, 1);
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(second, fresh(second, 2)),
    generation: 1,
    ticketId: 1,
  });
  const scopeKey = compareScopeKey(compareScopeFromIdentity(first.owner.identity));
  repository = reduceCompareWorkspaces(repository, {
    type: 'candidate_discarded',
    scopeKey,
    expectedResultKey: compareResultKey(third.owner.identity),
  });
  assert.ok(scopeWorkspace(repository, compareScopeFromIdentity(first.owner.identity))?.candidate);
  repository = reduceCompareWorkspaces(repository, {
    type: 'candidate_discarded',
    scopeKey,
    expectedResultKey: compareResultKey(second.owner.identity),
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(second, fresh(second, 2)),
    generation: 1,
    ticketId: 1,
  });
  assert.equal(scopeWorkspace(repository, compareScopeFromIdentity(first.owner.identity))?.candidate, null);
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(third, fresh(third, 3)),
    generation: 2,
    ticketId: 2,
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'candidate_adopted',
    scopeKey,
    expectedResultKey: compareResultKey(third.owner.identity),
  });
  assert.equal(
    scopeWorkspace(repository, compareScopeFromIdentity(first.owner.identity))?.active?.key,
    compareResultKey(third.owner.identity),
  );
});

test('AutoScan publication ordering survives candidate adoption, dismissal, and manual replacement', () => {
  const first = plan(owner('job-a', 0, 'rev-a', 1));
  const adopted = plan(owner('job-a', 0, 'rev-a', 3));
  const delayed = plan(owner('job-a', 0, 'rev-a', 4));
  const scopeKey = compareScopeKey(compareScopeFromIdentity(first.owner.identity));
  let repository = publish(emptyCompareWorkspaceRepository, first, 1);
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(adopted, fresh(adopted, 3)),
    generation: 5,
    ticketId: 21,
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'candidate_adopted',
    scopeKey,
    expectedResultKey: compareResultKey(adopted.owner.identity),
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(delayed, fresh(delayed, 4)),
    generation: 4,
    ticketId: 20,
  });
  let retainedScope = scopeWorkspace(repository, compareScopeFromIdentity(first.owner.identity))!;
  assert.equal(retainedScope.active?.key, compareResultKey(adopted.owner.identity));
  assert.equal(retainedScope.candidate, null);
  assert.deepEqual(retainedScope.latestAutoScanPublication, {
    generation: 5,
    ticketId: 21,
    resultKey: compareResultKey(adopted.owner.identity),
  });

  const manual = plan(owner('job-a', 0, 'rev-a', 5));
  repository = publish(repository, manual, 5);
  const contradictory = plan(owner('job-a', 0, 'rev-a', 6));
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(contradictory, fresh(contradictory, 6)),
    generation: 5,
    ticketId: 21,
  });
  retainedScope = scopeWorkspace(repository, compareScopeFromIdentity(first.owner.identity))!;
  assert.equal(retainedScope.active?.key, compareResultKey(manual.owner.identity));
  assert.equal(retainedScope.candidate, null);

  const dismissed = plan(owner('job-a', 0, 'rev-a', 7));
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(dismissed, fresh(dismissed, 7)),
    generation: 6,
    ticketId: 22,
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'candidate_discarded',
    scopeKey,
    expectedResultKey: compareResultKey(dismissed.owner.identity),
  });
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: snapshot(delayed, fresh(delayed, 8)),
    generation: 5,
    ticketId: 20,
  });
  retainedScope = scopeWorkspace(repository, compareScopeFromIdentity(first.owner.identity))!;
  assert.equal(retainedScope.candidate, null);
  assert.equal(retainedScope.latestAutoScanPublication?.ticketId, 22);
});

test('successful publication requires one exact fresh plan and execution identity', () => {
  const first = plan(owner('job-a', 0, 'rev-a', 1));
  const second = plan(owner('job-a', 0, 'rev-a', 2));
  const mismatchedSnapshot = snapshot(first, fresh(second, 2));
  let repository = reduceCompareWorkspaces(emptyCompareWorkspaceRepository, {
    type: 'manual_compare_published',
    snapshot: mismatchedSnapshot,
  });
  assert.equal(repository, emptyCompareWorkspaceRepository);
  repository = reduceCompareWorkspaces(repository, {
    type: 'autoscan_compare_published',
    snapshot: {
      plan: first,
      execution_status: {
        status: 'failed',
        scope: compareScopeFromIdentity(first.owner.identity),
        attempt: { verification_epoch: 1, compare_run_id: 1 },
        message: 'failed',
      },
    },
    generation: 1,
    ticketId: 1,
  });
  assert.equal(repository, emptyCompareWorkspaceRepository);
});

test('queued results preserve an active review and cannot displace a newer verification', () => {
  const first = plan(owner('job-a', 0, 'rev-a', 1));
  const second = plan(owner('job-a', 0, 'rev-a', 2));
  const scopeId = compareScopeFromIdentity(first.owner.identity);
  let repository = publish(emptyCompareWorkspaceRepository, first, 1);
  repository = reduceCompareWorkspaces(repository, {
    type: 'row_inclusion_replaced',
    resultKey: compareResultKey(first.owner.identity),
    rowIncluded: [false, false, true],
  });
  const before = scopeWorkspace(repository, scopeId)?.active;
  repository = reduceCompareWorkspaces(repository, {
    type: 'queue_compare_published', snapshot: snapshot(second, fresh(second, 2)),
  });
  const scope = scopeWorkspace(repository, scopeId);
  assert.equal(scope?.active, before);
  assert.equal(scope?.candidate?.origin.kind, 'queue');
  assert.equal(scope?.candidate?.workspace.key, compareResultKey(second.owner.identity));
  assert.equal(scope?.latestAutoScanPublication, null);
  const stale = reduceCompareWorkspaces(repository, {
    type: 'queue_compare_published', snapshot: snapshot(first, fresh(first, 1)),
  });
  assert.equal(stale, repository);
});
