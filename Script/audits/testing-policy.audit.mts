import assert from 'node:assert/strict';
import test from 'node:test';

import { assertCurrent, compileParameters, compilePolicy } from '../../tools/builder/testing/catalog.mts';
import { readChanges } from '../../tools/builder/testing/changes.mts';
import { directSelector, owner, policyFile, readMatrix, replayExamples, select } from '../../tools/builder/testing/selection.mts';
import { repositoryRoot } from './tree.mts';

const matrix = readMatrix();
const { files, tracked, exportSources } = readChanges({ cwd: repositoryRoot });
const rules = Object.values(matrix.rules);

test('generated Builder parameters and native matrix match their source declarations', () => {
  assertCurrent('tools/builder/parameters.json', compileParameters());
  assertCurrent(policyFile, compilePolicy());
});

test('the test matrix assigns an owner to every tracked path in scope', () => {
  assert.ok(tracked.length > 0);
  assert.deepEqual(tracked.filter(path => !owner(matrix, path)), []);
});

test('each owner and additive path pattern matches a live file', () => {
  // New rules and their files can be reviewed together before either reaches the index.
  const patterns = [...rules, ...matrix.additive_checks].flatMap(rule => rule.paths);
  const stale = patterns.filter(pattern => !files.some(path =>
    pattern.endsWith('/') ? path.startsWith(pattern) : path === pattern));
  assert.deepEqual(stale, []);
});

test('named Node selectors refer to existing tests and audits, and each file selects itself', () => {
  const available = new Set<string>();
  for (const path of files) {
    const selector = directSelector(path);
    if (!selector) continue;
    available.add(selector);
    const plan = select(matrix, { paths: [path], stage: 'iterate' });
    assert.ok(plan.checks.includes(selector), path);
  }
  const checks = [
    ...Object.keys(matrix.nodeExecution ?? {}),
    ...Object.entries(matrix.nodeGroups ?? {}).flatMap(([name, members]) => [name, ...members]),
    ...rules.flatMap(rule => [...rule.own, ...rule.also]),
    ...[...matrix.additive_checks, ...Object.values(matrix.flags)].flatMap(rule => rule.add ?? []),
    ...matrix.examples.flatMap(example => [...(example.require ?? []), ...(example.exclude ?? [])]),
  ];
  const named = new Set(checks.filter(check => /^(ui|audit):/.test(check)));
  assert.deepEqual([...named].filter(selector => !available.has(selector)), []);
});

test('new direct Node files route without adding a matrix entry', () => {
  const plan = select(matrix, {
    paths: ['Script/tests/new-case.test.mts', 'Script/audits/new-policy.audit.mts'],
    stage: 'iterate',
  });
  assert.deepEqual(plan.blocked, []);
  assert.deepEqual(plan.checks, ['audit:new-policy', 'ui:new-case']);
});

test('every Rust export source independently requires bindings and typechecking', () => {
  assert.ok(exportSources.length > 0);
  // Omit the dynamic export overlay so it cannot hide a missing rule. Inspect each
  // path before the union, where another source could satisfy its missing checks.
  const plan = select(matrix, { paths: exportSources, stage: 'handoff' });
  assert.equal(plan.rows.length, exportSources.length);
  for (const row of plan.rows) {
    assert.ok(row.checks.includes('bindings'), `Missing bindings check for ${row.path}`);
    assert.ok(row.checks.includes('typecheck'), `Missing typecheck for ${row.path}`);
  }
});

test('the current test policy satisfies its recorded selection examples', () => {
  for (const example of matrix.examples) {
    for (const path of example.files) {
      if (example.blocked === 'unmapped' && !owner(matrix, path)) continue;
      assert.ok(files.includes(path), `Missing example file ${path}`);
    }
  }
  replayExamples(matrix);
});
