import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import test from 'node:test';
import type { TestEvent } from 'node:test/reporters';
import ts from 'typescript';

import report, { executeNode, resolveNode } from '../../tools/builder/testing/node.mts';

const ui = 'Script/tests/test-node.test.mts';
const audit = 'Script/audits/source-tree.audit.mts';

test('Node discovery resolves both suites without executing the selected files', () => {
  const groups = resolveNode(['ui:test-node', 'audit:source-tree', 'ui:test-node']);
  assert.deepEqual(groups.map(group => group.file), [ui, audit]);
  assert.ok(groups[0].names.includes('Node discovery resolves both suites without executing the selected files'));
  assert.deepEqual(groups[1].names, ['product source has no generic ownership names']);
});

test('only existing typed Node selectors and unique nonempty groups are allowed', () => {
  const noRun = (): never => assert.fail('unexpected Node invocation');
  assert.deepEqual(resolveNode([]), []);
  assert.equal(executeNode([], noRun), 0);
  for (const invalid of ['', 'ui:', 'audit:test-node', 'ui:../tests/test-node', 'ui:*', 'ui:missing', 'cli']) {
    assert.throws(() => resolveNode(['ui:test-node', invalid]), /Unknown Node test selector/);
  }
  const valid = { file: ui, names: ['a'] };
  for (const group of [
    valid, { file: '--help', names: ['a'] }, { file: audit, names: [] },
    { file: audit, names: ['a', 'a'] }, { file: audit, names: [' '] },
  ]) {
    assert.throws(() => executeNode([valid, group], noRun), /Invalid Node test group/);
  }
});

test('the inventory ignores comments and rejects unknown, nested, empty and duplicate registrations', t => {
  let source = '';
  const original = ts.sys.readFile;
  t.mock.method(ts.sys, 'readFile', (path: string, encoding?: string) =>
    path.endsWith('test-node.test.mts') ? source : original(path, encoding));
  const prefix = "import { test } from 'node:test'; throw new Error('do not execute');";
  const literal = "test(\n 'case', () => {});";
  source = prefix + literal + " // test('comment', () => {});";
  assert.deepEqual(resolveNode(['ui:test-node']), [{ file: ui, names: ['case'] }]);
  for (const body of [
    '', literal + literal, 'test(dynamic, () => {});', 'test("x",',
    'if (ready) test("x", () => {});', 'test.skip("x", () => {});',
    'test("x", () => { test("nested", () => {}); });',
  ]) {
    source = prefix + body;
    assert.throws(() => resolveNode(['ui:test-node']), /test-node\.test\.mts/);
  }
});

test('Node batches reconcile identical titles by declaring file in any completion order', () => {
  const groups = [ui, audit].map(file => ({ file, names: ['same'] }));
  const row = (file: string, name = 'same', passed = true) => JSON.stringify({ file, name, passed }) + '\r\n';
  assert.equal(executeNode(groups, (program, args) => {
    assert.equal(program, process.execPath);
    assert.ok(args.includes('--test'));
    assert.ok(args.some(arg => arg.startsWith('--test-reporter=file:')));
    assert.deepEqual(args.slice(-2), [ui, audit]);
    return row(audit) + row(ui);
  }), 2);
  for (const output of [
    '', row(ui), row(ui) + row(ui), row(ui) + row(audit, 'different'),
    row(ui) + row(audit, 'same', false), row(audit) + row(ui) + row(audit), 'not JSON',
  ]) {
    assert.throws(() => executeNode(groups, () => output));
  }
  assert.throws(() => executeNode(groups, () => { throw new Error('node failed'); }), /node failed/);
});

test('native reporter rejects skips, TODOs and nested results even on a successful exit', async () => {
  async function* events(): AsyncGenerator<TestEvent> {
    const base = {
      file: resolve(ui), name: 'example', testId: 1, testNumber: 1, nesting: 0,
      details: { duration_ms: 1 },
    };
    for (const extra of [{}, { skip: true }, { todo: 'pending' }, { nesting: 1 }]) {
      yield { type: 'test:pass', data: { ...base, ...extra } };
    }
  }
  const results = [];
  for await (const line of report(events())) results.push(JSON.parse(line));
  assert.deepEqual(results.map(row => row.passed), [true, false, false, false]);
  assert.ok(results.every(row => row.file === ui && row.name === 'example'));
});
