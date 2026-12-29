import assert from 'node:assert/strict';
import test from 'node:test';

import { checkpoint, options, type Changes } from '../../tools/builder/testing/checkpoint.mts';
import { parseMatrix, policyFile, readMatrix, replayExamples, select } from '../../tools/builder/testing/selection.mts';

const matrix = readMatrix();
const logs = 'Dev/typescript/core/domain/runs/logs.ts';
const scope = 'Dev/typescript/core/domain/compare/runScope.ts';
const binding = 'Dev/src/application/run/archive/binding.rs';
const changes: Changes = {
  base: 'base', head: 'head', digest: 'digest', paths: [], files: [], tracked: [], exportSources: [],
  dirty: false, packageOwners: [], exports: [], deleted: [], previousMatrix: null,
};

test('a mixed change preserves each independent floor and deduplicates checks', () => {
  const plan = select(matrix, { paths: [logs, scope], stage: 'handoff' });
  assert.deepEqual(plan.rows.map(row => row.level), [1, 2]);
  assert.ok(plan.checks.includes('ui:log-parsing'));
  assert.ok(plan.checks.includes('ui:execution-safety'));
  assert.ok(!plan.checks.includes('core:run::history::'));
  assert.equal(plan.checks.filter(c => c === 'typecheck').length, 1);
});

test('only iteration can narrow the working set and it keeps the pending floor visible', () => {
  const input = { paths: [logs, scope, binding], modules: ['run-scope'] };
  const preview = select(matrix, { ...input, stage: 'iterate' });
  assert.equal(preview.level, 1);
  assert.equal(preview.pending, 2);
  assert.ok(!preview.checks.includes('ui:log-parsing'));
  const result = select(matrix, { ...input, stage: 'handoff' });
  assert.equal(result.level, 3);
  assert.deepEqual(result.checks, ['format', 'full', 'lint:core', 'typecheck']);
});

test('unmapped paths remain blocked alongside known changes and removed exports', () => {
  const unknown = 'unknown/new.rs';
  const plan = select(matrix, {
    paths: [unknown, logs], stage: 'handoff', deleted: [unknown], exports: [unknown],
  });
  assert.deepEqual(plan.blocked, ['unmapped ' + unknown]);
  assert.ok(plan.checks.includes('ui:log-parsing'));
  assert.ok(plan.checks.includes('bindings'));
  assert.equal(plan.level, 2);
});

test('deleted tests require explicit review and cannot be selected from disk', () => {
  const paths = ['Script/tests/deleted-case.test.mts'];
  const plan = checkpoint(matrix, { ...changes, paths, deleted: paths }, options([]));
  assert.deepEqual(plan.checks, ['review']);
  assert.equal(plan.required.length, 1);
});

test('staging drift, shared impact and full-suite authorization are independent gates', () => {
  const paths = ['package.json'];
  const plan = checkpoint(matrix, { ...changes, paths, dirty: true }, options(['--stage', 'publish']));
  assert.equal(plan.blocked.length, 1);
  assert.equal(plan.required.length, 1);
  const ok = checkpoint(matrix, { ...changes, paths }, options(['--tooling-only', 'test command']));
  assert.deepEqual(ok.required, []);
  const full = checkpoint(matrix, changes, options(['--stage', 'milestone']));
  assert.deepEqual(full.checks, ['full']);
  assert.ok(full.required[0].includes('--allow-full'));
});

test('optional and required host checks keep explicit, nonconflicting decisions', () => {
  const input = { ...changes, paths: ['Dev/src/base/fs/vfs/sftp/resume.rs'] };
  const result = checkpoint(matrix, input, options(['--omit', 'live-sftp=offline replay']));
  assert.deepEqual(result.unverified, ['loopback-ssh']);
  assert.throws(() => checkpoint(matrix, input, options(['--flag', 'platform', '--omit', 'native-host=skip'])));
  const required = checkpoint(matrix, { ...changes, paths: [logs] },
    options(['--flag', 'platform', '--verified', 'native-host=local smoke']));
  assert.deepEqual(required.unverified, []);
  assert.equal(required.lanes[0].status, 'PASS');
});

test('invalid selectors, ambiguous ownership and unrecognized input cannot weaken the plan', () => {
  for (const args of [['--level', '4'], ['--stage', 'deploy'], ['--flag', 'typo'], ['--module', '__proto__']]) {
    assert.throws(() => checkpoint(matrix, changes, options(args)));
  }
  const bad = structuredClone(matrix);
  bad.rules.jobs.own.push('core:--ignored');
  assert.throws(() => parseMatrix(bad));
  const duplicate = structuredClone(matrix);
  duplicate.rules.jobs.paths.push(logs);
  assert.throws(() => parseMatrix(duplicate), /Ambiguous path/);
});

test('changing the matrix cannot silently remove an approved acceptance example', () => {
  const next = structuredClone(matrix);
  next.examples = next.examples.filter(e => !e.files.includes(binding));
  next.additive_checks = next.additive_checks.filter(o => !o.paths.includes(binding));
  replayExamples(next);
  assert.throws(() => checkpoint(next, { ...changes, paths: [policyFile], previousMatrix: matrix },
    options(['--reviewed'])), /Selection contract changed/);
});

test('verification scripts use testing policy while other package changes retain bindings', () => {
  const input = { paths: ['package.json'], stage: 'handoff', packageOwners: ['testing'] };
  const plan = select(matrix, input);
  assert.ok(plan.checks.includes('audit:testing-policy'));
  assert.ok(!plan.checks.includes('bindings'));
  assert.ok(select(matrix, { ...input, packageOwners: [] }).checks.includes('bindings'));
  const combined = select(matrix, { ...input, packageOwners: ['testing', 'frontend-delivery'] });
  assert.deepEqual(combined.separate, ['delivery']);
  assert.ok(combined.checks.includes('audit:testing-policy'));
  assert.ok(!combined.checks.includes('bindings'));
  assert.ok(select(matrix, { ...input, flags: ['wire'] }).checks.includes('bindings'));
});

test('native build recipes keep adapter verification even during full regression', () => {
  for (const path of ['tools/builder/src/windows.rs', 'tools/builder/cleanup.toml', 'builder.command', 'builder.bat']) {
    for (const level of [1, 3]) {
      const result = select(matrix, { stage: 'handoff', paths: [path], level });
      assert.equal(result.level, level);
      assert.ok(result.checks.includes('adapter'), path);
      assert.ok(result.separate.includes('delivery'), path);
    }
  }
});

test('frontend publication checks the generated webviews even when dist was forgotten', () => {
  for (const path of [logs, 'index.html', 'progress.html', 'package-lock.json']) {
    const delivery = select(matrix, { stage: 'publish', paths: [path] });
    assert.ok(delivery.checks.includes('audit:frontend-dist'), path);
  }
  assert.ok(!select(matrix, { stage: 'iterate', paths: [logs] }).checks.includes('audit:frontend-dist'));
});

test('workspace consumers retain all behavior groups and a changed child still selects itself', () => {
  const files = ['candidates', 'execution', 'filters', 'lookup'];
  const selectors = ['ui:compare-workspace', ...files.map(name => 'ui:compare-workspace-' + name)];
  for (const path of ['Script/tests/compare-workspace.test.mts', 'Script/tests/compareWorkspaceFixtures.mts', scope]) {
    const { checks } = select(matrix, { paths: [path], stage: 'handoff' });
    for (const selector of selectors) assert.ok(checks.includes(selector), path + ' requires ' + selector);
  }
  for (const name of files) {
    const paths = ['Script/tests/compare-workspace-' + name + '.test.mts'];
    assert.deepEqual(select(matrix, { paths, stage: 'iterate' }).checks, ['ui:compare-workspace-' + name]);
  }
  const invalid = structuredClone(matrix);
  invalid.nodeGroups = { 'ui:compare-workspace': ['ui:compare-workspace'] };
  assert.throws(() => parseMatrix(invalid), /Invalid Node group/);
});

test('Apply fixtures keep the integration floor and history still selects only the ledger', () => {
  const apply = select(matrix, { paths: ['tests/apply_ops/move_failures.rs'], stage: 'handoff' });
  assert.equal(apply.level, 2);
  assert.ok(apply.checks.includes('integration:apply_ops'));
  const history = select(matrix, { paths: ['Dev/src/application/run/history/migration.rs'], stage: 'handoff' });
  assert.ok(history.checks.includes('integration:apply_ops#ledger_'));
  assert.ok(!history.checks.includes('integration:apply_ops'));
});

test('suite changes require review and preserve the previous acceptance examples', () => {
  const paths = ['tools/testing/modules/testing/suite.json'];
  const plan = checkpoint(matrix, { ...changes, paths, previousMatrix: matrix }, options([]));
  assert.ok(plan.required.some(reason => reason.includes('--reviewed')));
  assert.ok(plan.checks.includes('audit:testing-policy'));
  assert.ok(plan.checks.includes('typecheck'));
});

test('Quick requires only declared checks and overrides never narrow a checkpoint', () => {
  const quick = 'Script/tests/byte-size-format.test.mts';
  const stage = (paths: string[], ...args: string[]) => checkpoint(matrix, { ...changes, paths }, options(args));
  assert.equal(stage([quick, 'Script/tests/test-node.test.mts']).execution.executionMode, 'quick');
  assert.equal(stage([], '--module', 'logs-ui').execution.executionMode, 'quick');
  assert.equal(stage([quick, logs]).execution.executionMode, 'standard');
  assert.equal(stage([quick, 'unknown/path']).execution.executionMode, 'standard');
  assert.equal(stage([quick], '--level', '2').execution.executionMode, 'standard');
  assert.equal(stage([quick], '--flag', 'platform').execution.executionMode, 'standard');
  assert.deepEqual(stage([quick], '--mode', 'direct', '--reason', 'private text').execution,
    { executionMode: 'direct', preferredMode: 'quick', reason: 'other' });
  const { execution, ...overridden } = stage([logs], '--mode=quick');
  assert.deepEqual(execution, { preferredMode: 'standard', executionMode: 'quick' });
  assert.deepEqual({ ...overridden, execution: stage([logs]).execution }, stage([logs]));
  assert.throws(() => options(['--mode=invalid']));
  for (const preference of [{ preferredMode: 'direct' }, { expectedDurationMs: -1 },
    { expectedDurationMs: true }, { bogus: 1 }, null]) {
    assert.throws(() => parseMatrix({ ...matrix, nodeExecution: { 'ui:a': preference } }));
  }
  const changed = structuredClone(matrix);
  changed.rules['logs-ui'].execution = { preferredMode: 'quick', expectedDurationMs: 2300 };
  assert.equal(checkpoint(parseMatrix(changed), changes, options(['--module', 'logs-ui'])).execution.executionMode, 'quick');
});
