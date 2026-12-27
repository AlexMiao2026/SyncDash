import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import test from 'node:test';

import { readChanges } from '../testing/changes.mts';
import { unchanged } from '../testing/evidence.mts';
import { discover, execute, verifyFull } from '../testing/runner.mts';
import { removeScratch, scratch } from '../testing/scratch.mjs';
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

test('history follows the verification result independently of receipts and previews', (t) => {
  const root = scratch('SyncDash', 'runner-history-');
  t.after(() => removeScratch(root));
  const mirror = join(root, 'mirror');
  const local = join(root, 'tools/testing/running-history');
  const input = join(root, 'Script/tests/example.test.mts');
  for (const dir of ['docs', 'Script/tests', 'Script/audits']) mkdirSync(join(root, dir), { recursive: true });
  const matrix = {
    schema: 1, examples: [{}], additive_checks: [], requires_impact_review: [],
    rules: {
      example: { paths: ['src/'], own: ['ui:example'], also: [], floor: 1 },
      docs: { paths: ['docs/'], own: ['review'], also: [], floor: 0 },
    },
    flags: { platform: { floor: 1, separate: ['native-host'] } },
  };
  writeFileSync(join(root, 'docs/testing-matrix.json'), JSON.stringify(matrix));
  // Expose just the synthetic input to discovery and keep task receipts in scratch.
  writeFileSync(join(root, 'git.mjs'), `
    import child from 'node:child_process';
    import { existsSync } from 'node:fs';
    import { syncBuiltinESMExports } from 'node:module';
    child.execFileSync = (command, args) => {
      if (command !== 'git') throw new Error(command);
      if (args.includes('--absolute-git-dir')) return process.cwd();
      if (args.includes('--show-prefix')) return Buffer.from('\\n');
      if (args.includes('--verify')) return Buffer.from('1'.repeat(40));
      if (args.includes('ls-files')) return Buffer.from(existsSync('Script/tests/example.test.mts')
        ? '? Script/tests/example.test.mts\\0' : '');
      if (args.includes('ls-tree') || args.includes('diff')) return Buffer.alloc(0);
      throw new Error('Unexpected Git request');
    };
    syncBuiltinESMExports();
  `);
  const seen = new Set<string>();
  function invoke(mode: string, ...args: string[]) {
    const result = spawnSync(process.execPath, [
      '--experimental-strip-types', '--import', './git.mjs', resolve('Script/testing/cli.mts'), mode, '--json', ...args,
    ], { cwd: root, encoding: 'utf8', env: { ...process.env, NODE_TEST_CONTEXT: undefined,
      RUN_HISTORY_DIR: mirror, RUN_HISTORY_PARENT_ID: 'fixture' } });
    const report = JSON.parse(result.stdout);
    const files = existsSync(local) ? readdirSync(local, { recursive: true, encoding: 'utf8' })
      .filter(file => file.endsWith('.json') && !seen.has(file)) : [];
    if (!files.length) {
      assert.equal(existsSync(mirror), false);
      return { report, record: undefined };
    }
    assert.equal(files.length, 1);
    seen.add(files[0]);
    const text = readFileSync(join(local, files[0]), 'utf8');
    assert.equal(text, readFileSync(join(mirror, files[0]), 'utf8'));
    assert.doesNotMatch(text, /example\.test|private|\.mts|--task/);
    const record = JSON.parse(text);
    assert.equal(record.project, 'syncdash');
    assert.equal(record.parentRunId, 'fixture');
    assert.equal(record.exitCode, result.status);
    assert.equal(record.resources, undefined);
    return { report, record };
  }
  for (const preview of [invoke('plan', '--module', 'docs'), invoke('changed', '--stage', 'classify', '--module', 'docs')]) {
    assert.equal(preview.report.status, 'PLAN');
    assert.equal(preview.record, undefined);
  }
  assert.equal(invoke('changed').record.status, 'skipped');
  assert.equal(invoke('changed', '--module', 'docs', '--reviewed').record.status, 'skipped');
  const missing = invoke('changed', '--module', 'example');
  assert.equal(missing.report.status, 'BLOCKED');
  assert.equal(missing.record.status, 'blocked');
  assert.equal(missing.record.steps[0].status, 'blocked');
  const body = (code: string) => writeFileSync(input, `import test from 'node:test';
    import { appendFileSync } from 'node:fs';
    test('private case', () => { ${code} });`);
  body('');
  const first = invoke('changed', '--task', 'private');
  assert.equal(first.report.status, 'PASS');
  assert.equal(first.record.status, 'passed');
  assert.equal(first.record.results.passed, 1);
  const second = invoke('changed', '--task', 'private');
  assert.equal(second.report.reused, true);
  assert.equal(second.record.status, 'reused');
  assert.deepEqual(second.record.results, { reusedCases: 1 });
  const partial = invoke('changed', '--flag', 'platform');
  assert.equal(partial.report.status, 'UNVERIFIED');
  assert.equal(partial.record.status, 'partial');
  body("appendFileSync(new URL(import.meta.url), ' ')");
  const stale = invoke('changed', '--task', 'private');
  assert.equal(stale.report.status, 'BLOCKED');
  assert.equal(stale.record.status, 'stale');
  body("throw new Error('private failure')");
  const failure = invoke('changed');
  assert.equal(failure.report.status, 'FAIL');
  assert.equal(failure.record.status, 'failed');
  assert.equal(failure.record.steps.at(-1).status, 'failed');
});
