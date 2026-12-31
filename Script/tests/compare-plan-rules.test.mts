import assert from 'node:assert/strict';
import test from 'node:test';

import {
  COMPARE_PLAN_RULE_VECTORS,
  MTIME_WINDOW_FLOOR_MS,
  type ComparePlanRuleVector,
} from '#core/types/generated/comparePlanRuleVectors.ts';
import {
  canReverseOperation,
  effectiveOperation,
  rowMetadata,
  sidePaths,
  sortValue,
  type PlanDto,
  type PlanOperation,
} from '#core/domain/compare/plan.ts';

/// Rust rule_vectors.rs supplies the expected previews via npm run gen:types.
/// Apply reconstructs decisions independently, so a preview mismatch could go unnoticed at execution.
/// Use npm run gen:types:check to detect stale vectors.

const OPTIONAL_OPERATION_FIELDS = ['from', 'size', 'mtime_ms', 'hash', 'link', 'mode', 'prior'] as const;

/// Normalize Rust's omitted fields and TypeScript's explicit nulls.
function normalizedOperation(operation: PlanOperation): Record<string, unknown> {
  const normalized: Record<string, unknown> = {
    side: operation.side,
    action: operation.action,
    path: operation.path,
    reason: operation.reason,
  };
  for (const field of OPTIONAL_OPERATION_FIELDS) {
    normalized[field] = operation[field] ?? null;
  }
  return normalized;
}

function singleRowPlan(vector: ComparePlanRuleVector, metas: PlanDto['metas']): PlanDto {
  return {
    owner: {} as PlanDto['owner'],
    header: {} as PlanDto['header'],
    ops: [vector.op],
    metas,
    identical_count: 0,
    identical_bytes: 0,
    mtime_window_ms: MTIME_WINDOW_FLOOR_MS,
  };
}

test('the compare-plan rules the window re-derives answer exactly as the engine does', () => {
  assert.ok(COMPARE_PLAN_RULE_VECTORS.length > 0, 'the generated rule vectors must be present');

  for (const vector of COMPARE_PLAN_RULE_VECTORS) {
    const plan = singleRowPlan(vector, [vector.meta]);

    assert.deepEqual(sidePaths(vector.op), vector.side_paths, `${vector.name}: side paths`);
    assert.deepEqual(
      rowMetadata(singleRowPlan(vector, [null]), 0),
      vector.reconstructed_meta,
      `${vector.name}: metadata reconstructed from an elided entry`,
    );
    assert.equal(
      sortValue(plan, [false], 0, 'action')[1],
      vector.action_rank,
      `${vector.name}: action rank`,
    );
    assert.equal(
      normalizedOperation(effectiveOperation(plan, [false], 0)).path,
      vector.op.path,
      `${vector.name}: an unreversed row is the plan's own row`,
    );
    assert.equal(
      canReverseOperation(plan, 0),
      vector.reversed !== null,
      `${vector.name}: reversibility`,
    );

    if (vector.reversed === null) {
      // Falling back to forward would show the opposite of the requested direction.
      assert.throws(
        () => effectiveOperation(plan, [true], 0),
        /cannot be reversed/,
        `${vector.name}: an unreversible row must refuse rather than answer with the forward row`,
      );
      continue;
    }

    assert.deepEqual(
      normalizedOperation(effectiveOperation(plan, [true], 0)),
      normalizedOperation(vector.reversed),
      `${vector.name}: reversal`,
    );
    assert.deepEqual(
      sidePaths(effectiveOperation(plan, [true], 0)),
      vector.reversed_side_paths,
      `${vector.name}: side paths of the reversed row`,
    );
  }
});

test('the generated vectors still carry the rows that are hard to keep aligned', () => {
  const named = new Map(COMPARE_PLAN_RULE_VECTORS.map((vector) => [vector.name, vector]));
  const required: [string, (vector: ComparePlanRuleVector) => boolean, string][] = [
    // Derive both path spellings from one Op and take the reversed size from its new origin.
    ['update/target/renamed/both_sides', (vector) => vector.reversed?.size === 22, 'reverses onto the measured origin'],
    // Unmeasured writes would bypass the free-space gate.
    ['update/target/renamed/source_only', (vector) => vector.reversed === null, 'refuses an unmeasured origin'],
    ['update/target/measured/both_sides', (vector) => vector.reversed?.prior?.kind === 'file'
      && vector.reversed.prior.hash === vector.op.hash && vector.reversed.hash !== vector.op.hash, 'swaps both file digests'],
    ['update/target/symlink/both_sides', (vector) => vector.reversed?.prior?.kind === 'symlink'
      && vector.reversed.prior.link === vector.op.link && vector.reversed.link !== vector.op.link, 'swaps both link targets'],
    // A link publishes no content and is measured on neither side, so it stays sizeless.
    ['update/source/symlink/unmeasured', (vector) => vector.reversed?.link != null && vector.reversed.size == null, 'keeps the link and no size'],
    ['delete/target/measured/unmeasured', (vector) => vector.reversed?.action === 'copy', 'a delete reverses into a copy'],
    ['copy/source/measured/both_sides', (vector) => !!vector.reversed?.hash && vector.reversed.hash === vector.op.hash
      && vector.reversed.mtime_ms === vector.op.mtime_ms, 'keeps the digest and timestamp for a reversed deletion'],
    ['copy/source/symlink/unmeasured', (vector) => !!vector.reversed?.link && vector.reversed.link === vector.op.link, 'keeps the target of a reversed link deletion'],
    ['conflict/source/measured/both_sides', (vector) => vector.reversed === null, 'a report never reverses'],
    ['copy/target/measured/unmeasured', (vector) => vector.reconstructed_meta.src !== null && vector.reconstructed_meta.dst === null, 'reconstructs its sole side'],
    ['delete_dir/target/folder/unmeasured', (vector) => vector.side_paths[0] === null, 'exists on one side only'],
  ];

  for (const [name, holds, description] of required) {
    const vector = named.get(name);
    assert.ok(vector, `${name} is missing from the generated vectors`);
    assert.ok(holds(vector), `${name} no longer ${description}`);
  }
});
