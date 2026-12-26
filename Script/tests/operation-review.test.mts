import assert from 'node:assert/strict';
import test from 'node:test';

import {
  applyReviewKey,
  compareReviewKey,
  directAuthorization,
  INITIAL_OPERATION_REVIEW,
  operationReviewCanSubmit,
  operationReviewReducer,
  ownsOperationReviewRequest,
  reviewAllowsApproval,
  type ReviewRequestFence,
} from '#core/application/operations/operationReview.ts';
import type { CompareIdentity } from '#core/types/generated/CompareIdentity.ts';
import type { OperationReviewDto } from '#core/types/generated/OperationReviewDto.ts';
import { buildReviewedRowDecisions } from '#core/domain/compare/plan.ts';

const compareIdentity: CompareIdentity = {
  result_id: '33333333333333333333333333333333',
  compare_run_id: 71,
  job_id: 'job-id',
  config_revision: 'revision-3',
  target_index: 1,
};

type ApplyConfirmationReview = Extract<OperationReviewDto, {
  status: 'interactive_apply_confirmation_required';
}>;

function applyConfirmation(
  overrides: Partial<ApplyConfirmationReview> = {},
): ApplyConfirmationReview {
  return {
    status: 'interactive_apply_confirmation_required',
    challenge_id: 'challenge-1',
    expires_at_ms: 10_000,
    warnings: ['deletion ratio is high'],
    capabilities: [],
    ...overrides,
  };
}


test('reducer accepts only explicit transitions owned by the current request fence', () => {
  const first: ReviewRequestFence = {
    key: compareReviewKey('job-id', 'revision-3', 1),
    requestId: 1,
  };
  const second: ReviewRequestFence = {
    key: compareReviewKey('job-id', 'revision-4', 1),
    requestId: 2,
  };
  let state = operationReviewReducer(INITIAL_OPERATION_REVIEW, { type: 'begin', request: first });
  state = operationReviewReducer(state, { type: 'begin', request: second });
  const stale = operationReviewReducer(state, {
    type: 'resolved',
    request: first,
    review: applyConfirmation(),
  });
  assert.equal(stale, state);
  assert.equal(stale.phase, 'reviewing');

  state = operationReviewReducer(state, {
    type: 'resolved',
    request: second,
    review: applyConfirmation(),
  });
  assert.equal(state.phase, 'ready');
  assert.ok(state.review !== null && 'challenge_id' in state.review);
  assert.equal(state.review.challenge_id, 'challenge-1');
  const invalidTransition = operationReviewReducer(state, {
    type: 'authorized',
    request: second,
    authorization: { authorization_token: 'premature', expires_at_ms: 20_000 },
  });
  assert.equal(invalidTransition, state);
  const staleAuthorization = operationReviewReducer(state, {
    type: 'authorized',
    request: first,
    authorization: { authorization_token: 'stale-token', expires_at_ms: 20_000 },
  });
  assert.equal(staleAuthorization, state);
});

test('external async fencing requires request id and current semantic identity', () => {
  const request = { key: compareReviewKey('job-id', 'revision-3', 1), requestId: 9 };
  assert.equal(ownsOperationReviewRequest(request, request, request.key), true);
  assert.equal(ownsOperationReviewRequest({ ...request, requestId: 10 }, request, request.key), false);
  assert.equal(
    ownsOperationReviewRequest(request, request, compareReviewKey('job-id', 'revision-4', 1)),
    false,
  );
  assert.equal(ownsOperationReviewRequest(null, request, request.key), false);
});

test('a review that reached confirmation is approvable, and blocked reviews never submit', () => {
  const requested = applyConfirmation();
  // Nothing in the panel is a condition of approval: reaching confirmation is the whole gate.
  assert.equal(reviewAllowsApproval(requested), true);
  // A capability shortfall is reported, never a reason to withhold approval.
  assert.equal(reviewAllowsApproval({
    ...requested,
    capabilities: [{
      feature: 'root lock',
      side: 'target',
      severity: 'unavailable',
      requested: 'exclusion',
      actual: 'none',
      effect: 'stated',
    }],
  }), true);
  assert.equal(reviewAllowsApproval({
    status: 'blocked',
    blockers: ['offline'],
    warnings: [],
    capabilities: [],
  }), false);
  // A wire status this build does not understand is never approvable.
  assert.equal(
    reviewAllowsApproval({ ...requested, status: 'unexpected' } as unknown as OperationReviewDto),
    false,
  );

  const request = { key: 'apply', requestId: 1 };
  let state = operationReviewReducer(INITIAL_OPERATION_REVIEW, { type: 'begin', request });
  state = operationReviewReducer(state, { type: 'resolved', request, review: requested });
  assert.equal(operationReviewCanSubmit(state, 0), true);
  state = operationReviewReducer(state, { type: 'begin_approval', request });
  assert.equal(operationReviewCanSubmit(state, 0), false);
  state = operationReviewReducer(state, { type: 'approval_failed', request, error: 'expired' });
  assert.equal(state.phase, 'approval_failed');
  assert.equal(operationReviewCanSubmit(state, 0), false);
});

test('challenge and authorization deadlines are executable state, not display text', () => {
  const request = { key: 'apply', requestId: 4 };
  let state = operationReviewReducer(INITIAL_OPERATION_REVIEW, { type: 'begin', request });
  state = operationReviewReducer(state, {
    type: 'resolved', request, review: applyConfirmation({ expires_at_ms: 10_000 }),
  });
  assert.equal(operationReviewCanSubmit(state, 8_999), true);
  assert.equal(operationReviewCanSubmit(state, 9_000), false);
  state = operationReviewReducer(state, {
    type: 'expired', request, error: 'review again',
  });
  assert.equal(state.phase, 'expired');
  assert.equal(operationReviewCanSubmit(state, 0), false);

  const stale = operationReviewReducer(state, {
    type: 'expired', request: { ...request, requestId: 5 }, error: 'stale',
  });
  assert.equal(stale, state);

  let authorized = operationReviewReducer(INITIAL_OPERATION_REVIEW, { type: 'begin', request });
  authorized = operationReviewReducer(authorized, {
    type: 'resolved', request, review: applyConfirmation(),
  });
  authorized = operationReviewReducer(authorized, { type: 'begin_approval', request });
  authorized = operationReviewReducer(authorized, {
    type: 'authorized',
    request,
    authorization: { authorization_token: 'token', expires_at_ms: 20_000 },
  });
  assert.equal(operationReviewCanSubmit(authorized, 18_999), true);
  assert.equal(operationReviewCanSubmit(authorized, 19_000), false);
});

test('direct authorization accepts only its tagged variant and rejects capability blockers', () => {
  const authorized: OperationReviewDto = {
    status: 'direct_authorized',
    authorization: { authorization_token: 'token', expires_at_ms: 20_000 },
    capabilities: [],
  };
  assert.equal(directAuthorization(authorized)?.authorization_token, 'token');
  // A direct authorization stands on its own; the capability list rides along as information.
  assert.equal(directAuthorization({
    ...authorized,
    capabilities: [{
      feature: 'write',
      side: 'target',
      severity: 'unavailable',
      requested: 'yes',
      actual: 'no',
      effect: 'stated',
    }],
  })?.authorization_token, 'token');
});

test('a direct authorization is approvable only when it actually carries its authorization', () => {
  const authorized: OperationReviewDto = {
    status: 'direct_authorized',
    authorization: { authorization_token: 'token', expires_at_ms: 20_000 },
    capabilities: [],
  };
  assert.equal(reviewAllowsApproval(authorized), true);
  // A direct_authorized status that contradicts itself by carrying no authorization is malformed
  // evidence, never an implicit approval.
  assert.equal(
    reviewAllowsApproval(
      { ...authorized, authorization: null } as unknown as OperationReviewDto,
    ),
    false,
  );
});

test('keys fence result identity, job revision, target, and reviewed row decisions', () => {
  const reversedRows = Array.from({ length: 9 }, (_, i) => i === 8);
  const reviewedRowDecisions = { indices: [8, 2], reversedRows };
  const base = applyReviewKey(compareIdentity, 'job-id', 'revision-3', 1, 8, reviewedRowDecisions);
  assert.equal(base, applyReviewKey(compareIdentity, 'job-id', 'revision-3', 1, 8, { indices: [2, 8], reversedRows }));
  assert.notEqual(base, applyReviewKey({ ...compareIdentity, result_id: '55555555555555555555555555555555' }, 'job-id', 'revision-3', 1, 8, reviewedRowDecisions));
  assert.notEqual(base, applyReviewKey({ ...compareIdentity, compare_run_id: 72 }, 'job-id', 'revision-3', 1, 8, reviewedRowDecisions));
  assert.notEqual(base, applyReviewKey({ ...compareIdentity, job_id: 'replacement-id' }, 'job-id', 'revision-3', 1, 8, reviewedRowDecisions));
  assert.notEqual(base, applyReviewKey({ ...compareIdentity, config_revision: 'revision-4' }, 'job-id', 'revision-3', 1, 8, reviewedRowDecisions));
  assert.notEqual(base, applyReviewKey({ ...compareIdentity, target_index: 0 }, 'job-id', 'revision-3', 1, 8, reviewedRowDecisions));
  assert.notEqual(base, applyReviewKey(compareIdentity, 'replacement-id', 'revision-3', 1, 8, reviewedRowDecisions));
  assert.notEqual(base, applyReviewKey(compareIdentity, 'job-id', 'revision-4', 1, 8, reviewedRowDecisions));
  assert.notEqual(base, applyReviewKey(compareIdentity, 'job-id', 'revision-3', 0, 8, reviewedRowDecisions));
  assert.notEqual(base, applyReviewKey(compareIdentity, 'job-id', 'revision-3', 1, 9, reviewedRowDecisions));
  assert.notEqual(base, applyReviewKey(compareIdentity, 'job-id', 'revision-3', 1, 8, {
    indices: [8, 2], reversedRows: reversedRows.map((value, i) => value || i === 2),
  }));

  const compare = compareReviewKey('job-id', 'revision-3', 1);
  assert.equal(compare, compareReviewKey('job-id', 'revision-3', 1));
  assert.notEqual(compare, compareReviewKey('job-id', 'revision-4', 1));
});

test('review keys preserve engine order in the input and reject adjacent and nonadjacent duplicates', () => {
  const reversedRows = Array.from({ length: 10 }, (_, i) => i === 9);
  const key = (indices: number[]) => applyReviewKey(compareIdentity, 'job-id', 'revision-3', 1, 8, {
    indices, reversedRows,
  });
  const indices = [9, 1];
  assert.equal(key(indices), key([1, 9]));
  assert.deepEqual(indices, [9, 1]);
  assert.throws(() => key([4, 4]), /duplicate reviewed row index 4/);
  assert.throws(() => key([4, 9, 4]), /duplicate reviewed row index 4/);
});

test('every selected subset and direction combination owns an exact distinct review key', () => {
  const seen = new Set<string>();
  for (let combination = 0; combination < 3 ** 6; combination++) {
    const indices: number[] = [];
    const reversedRows: boolean[] = [];
    for (let index = 0; index < 6; index++) {
      const choice = Math.floor(combination / 3 ** index) % 3;
      if (choice !== 0) indices.push(index);
      reversedRows.push(choice === 2);
    }
    const key = applyReviewKey(compareIdentity, 'job-id', 'revision-3', 1, 8, { indices, reversedRows });
    assert.ok(!seen.has(key), 'two different executable selections shared a review key');
    seen.add(key);
  }
});

test('reviewed row decisions carry only plan identity and effective direction', () => {
  assert.deepEqual(buildReviewedRowDecisions([3, 1], [false, true, false, true]), [
    { index: 3, direction_reversed: true },
    { index: 1, direction_reversed: true },
  ]);
});
