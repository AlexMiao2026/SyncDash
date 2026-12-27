import assert from 'node:assert/strict';
import test from 'node:test';

import { executeRust, resolveRust } from '../../tools/builder/testing/rust.mts';

function list(names: string[]): string {
  return [...names.map((name) => `${name}: test`), '', `${names.length} tests, 0 benchmarks`, ''].join('\r\n');
}

function results(names: string[]): string {
  const n = names.length;
  return [
    `running ${n} ${n === 1 ? 'test' : 'tests'}`,
    ...names.map((name) => `test ${name} ... ok`),
    '',
    `test result: ok. ${n} passed; 0 failed; 0 ignored; 0 measured; 7 filtered out; finished in 0.01s`,
  ].join('\n');
}

test('Rust discovery subtracts ignored tests and deduplicates overlapping prefixes per target', () => {
  const calls: string[][] = [];
  const groups = resolveRust([
    'core:fs::lock::', 'core:fs::', 'core:fs::', 'desktop:fs::', 'integration:apply_ops#ledger_',
  ], (program, args) => {
    assert.equal(program, 'cargo');
    assert.ok(args.includes('--list'));
    calls.push(args);
    if (args.includes('--test')) {
      assert.equal(args[args.indexOf('--test') + 1], 'apply_ops');
      return args.includes('--ignored') ? list([]) : list(['ledger_a', 'non_ledger_a', 'ledger_b']);
    }
    if (args.includes('--ignored')) return list(['fs::live']);
    return list(['fs::lock::recovery', 'fs::live', 'other::fs::case', 'fs::local']);
  });
  assert.equal(calls.length, 6);
  assert.ok(calls[0].includes('--lib'));
  assert.ok(calls[2].includes('--bin') && calls[2].includes('syncdash-desktop'));
  assert.deepEqual(groups, [
    { target: 'core', names: ['fs::local', 'fs::lock::recovery'] },
    { target: 'desktop', names: ['fs::local', 'fs::lock::recovery'] },
    { target: 'integration:apply_ops', names: ['ledger_a', 'ledger_b'] },
  ]);
});

test('a broad Rust selection cannot hide an empty or ignored-only prefix', () => {
  const run = (_: string, args: string[]) =>
    args.includes('--ignored') ? list(['live::server']) : list(['unit::test', 'live::server']);
  for (const prefix of ['live::', 'removed::']) {
    assert.throws(() => resolveRust(['core', `core:${prefix}`], run), /No runnable tests/);
  }
  assert.deepEqual(resolveRust(['desktop', 'cli', 'integration:pack_roundtrip'], run), [
    { target: 'desktop', names: ['unit::test'] },
    { target: 'cli', names: ['unit::test'] },
    { target: 'integration:pack_roundtrip', names: ['unit::test'] },
  ]);
});

test('Rust discovery rejects truncated, invalid and inconsistent inventories', () => {
  for (const output of ['', 'a: test\n', '2 tests, 0 benchmarks', list(['a', 'a']), list(['--ignored'])]) {
    assert.throws(() => resolveRust(['cli'], () => output), /inventory/);
  }
  assert.throws(() => resolveRust(['cli'], (_, args) =>
    list(args.includes('--ignored') ? ['absent'] : ['present'])), /Inconsistent ignored inventory/);
});

test('only known targets and names can reach Cargo, and non-Rust plans make no calls', () => {
  const noRun = (): never => assert.fail('unexpected Cargo invocation');
  assert.deepEqual(resolveRust([], noRun), []);
  assert.equal(executeRust([], noRun), 0);
  for (const invalid of [
    '', 'ui:history', 'core:', 'desktop:--ignored', 'cli:a', 'core:a;echo', 'core:a:::b',
    'integration:unknown', 'integration:apply_ops#', 'integration:apply_ops#--skip',
  ]) {
    assert.throws(() => resolveRust(['cli', invalid], noRun), /Invalid Rust selector/);
  }
  for (const names of [[], ['--ignored'], ['a', 'a'], ['a b'], ['a'.repeat(32_768)]]) {
    assert.throws(() => executeRust([{ target: 'core', names }], noRun), /Invalid Rust/);
  }
  assert.throws(() => executeRust([{ target: '--workspace', names: ['a'] }], noRun), /Invalid Rust/);
});

test('Rust execution bounds exact batches and accepts completion in any order', () => {
  const names = Array.from({ length: 350 }, (_, index) => `mod_one::${'a'.repeat(150)}_${index}`);
  const actual: string[] = [];
  const count = executeRust([{ target: 'core', names }], (program, args) => {
    assert.equal(program, 'cargo');
    assert.ok(args.includes('--exact') && !args.includes('--ignored'));
    const batch = args.slice(args.indexOf('--exact') + 1);
    assert.ok(batch.length > 0 && batch.length <= 128 && batch.join(' ').length <= 16_000);
    actual.push(...batch);
    return results(batch.reverse());
  });
  assert.equal(count, names.length);
  assert.deepEqual(actual, names);
});

test('a successful exit cannot hide skipped, missing, duplicate or substituted Rust tests', () => {
  const groups = [{ target: 'integration:version_restore', names: ['a', 'b'] }];
  const ok = results(groups[0].names);
  for (const output of [
    '', results([]), results(['a']), results(['a', 'a']), results(['a', 'c']),
    ok.replace('... ok', '... ignored'), ok.replace('0 ignored', '1 ignored'), ok.split('test result')[0],
  ]) {
    assert.throws(() => executeRust(groups, () => output), /Incomplete|unexpected/);
  }
  assert.throws(() => executeRust(groups, () => { throw new Error('cargo failed'); }), /cargo failed/);
});
