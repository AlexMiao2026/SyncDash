import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import test from 'node:test';

import { readChanges } from '../testing/changes.mts';
import { unchanged } from '../testing/evidence.mts';
import { discover, execute, verifyFull } from '../testing/runner.mts';
import { readMatrix } from '../testing/selection.mts';

const inventory = {
  rust: [{ target: 'core', names: ['pipeline::one'] }],
  node: [{ file: 'Script/tests/a.test.mts', names: ['case two'] }],
  count: 2,
};
const output = [
  'done: 71 generated types are current.',
  'test pipeline::one ... ok',
  'test result: ok. 1 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.01s',
  '✔ case two (4.32ms)',
  'ℹ skipped 0',
].join('\n');

test('the CLI only previews requested cases and denies unauthorized full execution', () => {
  function invoke(...args: string[]) {
    const result = spawnSync(process.execPath, [
      '--experimental-strip-types', 'Script/testing/cli.mts', ...args, '--json',
    ], { encoding: 'utf8' });
    return { code: result.status, data: JSON.parse(result.stdout) };
  }
  const plan = invoke('plan', '--stage', 'iterate', '--module', 'logs-ui');
  assert.equal(plan.code, 0);
  assert.equal(plan.data.status, 'PLAN');
  assert.equal(plan.data.passed, undefined);
  assert.deepEqual(plan.data.checks, ['ui:log-parsing']);
  const blocked = invoke('changed', '--stage', 'milestone', '--reviewed');
  assert.equal(blocked.code, 2);
  assert.equal(blocked.data.status, 'BLOCKED');
  assert.ok(blocked.data.required.some((s: string) => s.includes('--allow-full')));
});

test('full regression checks exact Rust and Node names and rejects missing evidence', () => {
  const expected = { passed: 2, bindings: 71, ignored: 2 };
  assert.deepEqual(verifyFull(output, inventory), expected);
  assert.deepEqual(verifyFull(output.replace('✔ case two (4.32ms)', 'ok 1 - case two'), inventory), expected);
  for (const broken of [
    output.replace('case two', 'case three'), output.replace('one', 'other'),
    output.replace('71', '0'), output.replace('skipped 0', 'skipped 1'),
  ]) assert.throws(() => verifyFull(broken, inventory));
});

test('a full run keeps typechecking and avoids executing selected groups twice', () => {
  const calls: string[] = [];
  const original = process.env.npm_execpath;
  try {
    process.env.npm_execpath = 'npm-cli.js';
    const result = execute(['full', 'typecheck'], inventory, (program, args) => {
      assert.equal(program, process.execPath);
      calls.push(args.at(-1)!);
      return output;
    });
    assert.equal(result.passed, 2);
    assert.deepEqual(calls, ['typecheck', 'test:all']);
  } finally {
    if (original === undefined) delete process.env.npm_execpath;
    else process.env.npm_execpath = original;
  }
});

test('log parsing discovery stays local and never starts Cargo', () => {
  const group = discover(['ui:log-parsing', 'typecheck'], [], readMatrix(), () => assert.fail('Unexpected process'));
  assert.equal(group.node.length, 1);
  assert.ok(group.count > 0);
  assert.equal(group.node[0].file, 'Script/tests/log-parsing.test.mts');
  assert.deepEqual(group.rust, []);
});

test('evidence is invalidated by changed bytes, revision, paths or staged drift', () => {
  const snapshot = readChanges();
  assert.ok(unchanged(snapshot, snapshot, false));
  for (const update of [{ head: 'changed' }, { digest: 'different' }, { paths: ['elsewhere'] }]) {
    assert.ok(!unchanged(snapshot, { ...snapshot, ...update }, false));
  }
  assert.ok(!unchanged(snapshot, { ...snapshot, dirty: true }, true));
});
