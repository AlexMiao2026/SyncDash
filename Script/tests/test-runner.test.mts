import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, unlinkSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import test from 'node:test';
import type { TestContext } from 'node:test';

import { readChanges } from '../../tools/builder/testing/changes.mts';
import { nativeRunner, NativeFailure } from '../../tools/builder/testing/diagnostics.mts';
import { environment, preparation, receipt, unchanged } from '../../tools/builder/testing/evidence.mts';
import { discover, execute, ordered, verifyFull } from '../../tools/builder/testing/runner.mts';
import { removeScratch, scratch } from '../testing/scratch.mjs';
import { suites } from '../../tools/builder/testing/suites.mts';
import { directSelector, readMatrix } from '../../tools/builder/testing/selection.mts';
import { tracker, withOutcomes, type Outcome, type Summary } from '../../tools/builder/testing/summary.mts';

// A fixture run is never the outer queued run, whose worker flag and report paths it would inherit.
const unqueued = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^BUILDER_(TEST|QUEUE)_/.test(key)));

const inventory = {
  rust: ['core', 'desktop'].map(target => ({ target, names: ['pipeline::one'] })),
  node: ['Script/tests/a.test.mts', 'Script/audits/b.audit.mts'].map(file => ({ file, names: ['case two'] })),
  count: 4,
};
const rustOutput = ['Dev/src/lib.rs', 'src/main.rs'].map(path => [
  '     Running unittests ' + path + ' (target/debug/deps/test)',
  'running 2 tests',
  'test pipeline::one ... ok',
  'test pipeline::live ... ignored, needs authorization',
  'test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s',
].join('\n')).join('\n');
const nodeRows = inventory.node.map(({ file }) => JSON.stringify({ file, name: 'case two', passed: true }));
function fullOutput(rust = rustOutput, node = nodeRows, bindings = 'done: 71 generated types are current.') {
  return (program: string, args: string[], capture?: 'ordered') => {
    if (program === 'cargo') {
      assert.equal(capture, 'ordered');
      return rust;
    }
    if (args.includes('--check')) return bindings;
    assert.ok(args.some(arg => arg.startsWith('--test-reporter=file:')));
    return node[args.at(-1)!.includes('audits') ? 1 : 0];
  };
}

test('the SSH fixture previews a small bounded workload and requires an explicit stress budget', () => {
  // No CLI path or Apply authority is supplied, even to the large plan preview.
  const preview = (...args: string[]) => spawnSync(process.execPath,
    ['Script/performance/ssh-files.mjs', '--plan', ...args],
    { encoding: 'utf8', timeout: 3000 });
  const standard = preview();
  assert.equal(standard.status, 0, standard.stderr);
  assert.deepEqual(JSON.parse(standard.stdout), {
    mode: 'smoke', files_per_side: 8, copies: 16, updates: 0, interrupt_after: 0, budget_seconds: 90,
  });
  for (const args of [['--files-per-side', '33'], ['--budget-seconds', '91'], ['--stress', '--files-per-side', '50000']]) {
    const denied = preview(...args);
    assert.equal(denied.status, 1);
    assert.match(denied.stderr, /stress/i);
  }
  const explicit = preview('--stress', '--files-per-side', '50000', '--budget-seconds', '7200');
  assert.equal(explicit.status, 0, explicit.stderr);
  assert.equal(JSON.parse(explicit.stdout).updates, 0);
  assert.ok(!JSON.stringify(suites).includes('ssh-files.mjs'));
});

test('the CLI only previews requested cases and denies unauthorized full execution', () => {
  function invoke(...args: string[]) {
    const result = spawnSync(process.execPath, [
      '--experimental-strip-types', 'tools/builder/testing/cli.mts', ...args, '--json',
    ], { encoding: 'utf8' });
    return { code: result.status, data: JSON.parse(result.stdout) };
  }
  const plan = invoke('plan', '--stage', 'iterate', '--module', 'logs-ui');
  assert.equal(plan.code, 0);
  assert.equal(plan.data.status, 'PLAN');
  assert.equal(plan.data.passed, undefined);
  assert.deepEqual(plan.data.checks, ['ui:log-parsing']);
  assert.deepEqual(plan.data.selection.steps.map((step: { id: string }) => step.id), ['ui:log-parsing']);
  assert.equal(invoke('plan', '--stage', 'classify', '--module', 'logs-ui').data.selection, undefined);
  const blocked = invoke('changed', '--stage', 'milestone', '--reviewed');
  assert.equal(blocked.code, 2);
  assert.equal(blocked.data.status, 'BLOCKED');
  assert.ok(blocked.data.required.some((s: string) => s.includes('--allow-full')));
});

test('full regression reconciles titles within each Rust target and Node file', () => {
  assert.deepEqual(verifyFull(inventory, fullOutput()), { passed: 4, bindings: 71, ignored: 2 });
  for (const broken of [
    fullOutput(rustOutput.replace('src/main.rs', 'Dev/src/lib.rs')),
    fullOutput(rustOutput.replace('pipeline::one', 'pipeline::other')),
    fullOutput(rustOutput.replace('1 ignored', '0 ignored')),
    fullOutput(rustOutput.replace(' ... ok', ' ... FAILED')),
    fullOutput(rustOutput.slice(rustOutput.indexOf('running 2'))),
    fullOutput(rustOutput, [nodeRows[0], nodeRows[0]]),
    fullOutput(rustOutput, [nodeRows[0], nodeRows[1].replace('case two', 'case three')]),
    fullOutput(rustOutput, [nodeRows[0], nodeRows[1].replace('true', 'false')]),
    fullOutput(rustOutput, [nodeRows[0], '']),
    fullOutput(rustOutput, nodeRows, 'stale generated types'),
  ]) assert.throws(() => verifyFull(inventory, broken));
});

test('a full run keeps independent checks and avoids executing selected groups twice', () => {
  const calls: string[] = [];
  const full = fullOutput();
  const result = execute(['adapter', 'format', 'lint:core', 'lint:desktop', 'full', 'typecheck'], inventory,
    (program, args, capture) => {
      if (args.at(-1) === 'verify') {
        calls.push('adapter');
        return 'test result: ok. 3 passed; 0 failed;';
      }
      if (program === 'cargo' && args[0] !== 'test') {
        calls.push(args[0] === 'fmt' ? 'format' : args[args.indexOf('-p') + 1]);
        return '';
      }
      calls.push(program === 'cargo' ? 'cargo' : args.at(-1)!);
      return args.includes('--noEmit') ? '' : full(program, args, capture);
    });
  assert.equal(result.passed, 4);
  assert.equal(result.adapterPassed, 3);
  assert.deepEqual(calls, ['adapter', 'format', 'syncdash', 'syncdash-desktop', '--noEmit', '--check',
    'cargo', 'Script/tests/*.test.mts', 'Script/audits/*.audit.mts']);
});

test('preparation counts overlapping prefixes once per target and lists both inventories before reuse', () => {
  const matrix = readMatrix();
  matrix.rules = { sample: { paths: ['sample'], floor: 1, also: [],
    own: ['core', 'core:unit::', 'cli', 'desktop', 'integration:apply_ops',
      'integration:pack_roundtrip', 'integration:version_restore'] } };
  matrix.additive_checks = [];
  matrix.flags = {};
  for (const checks of [['core', 'core:unit::'], ['full']]) {
    const calls: string[] = [];
    const metrics = preparation();
    const run = (program: string, args: string[]) => {
      calls.push(program);
      if (args.includes('--version')) return 'fixture';
      assert.ok(args.includes('--list'));
      return args.includes('--ignored') ? '0 tests, 0 benchmarks' : 'unit::one: test\n1 test, 0 benchmarks';
    };
    const selected = discover(checks, ['Script/tests/log-parsing.test.mts'], matrix, run, metrics.measure);
    environment(true, run, metrics.measure);
    const targets = checks.includes('full') ? 6 : 1;
    assert.equal(selected.rust.length, targets);
    assert.equal(calls.length, targets * 2 + 2);
    assert.equal(metrics.results.coreListCalls, 1);
    assert.equal(metrics.results.coreIgnoredListCalls, 1);
    assert.equal(metrics.results.cargoVersionCalls, 1);
    assert.equal(metrics.results.rustcVersionCalls, 1);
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

test('receipt identity rejects different inputs and bounds age to the original run', t => {
  const root = scratch('SyncDash', 'receipt-');
  const original = process.cwd();
  const git = Object.entries(process.env).filter(([name]) => name.startsWith('GIT_'));
  t.after(() => {
    process.chdir(original);
    for (const [name, value] of git) process.env[name] = value;
    removeScratch(root);
  });
  for (const [name] of git) delete process.env[name];
  process.chdir(root);
  execFileSync('git', ['init', '-q']);
  mkdirSync('node_modules');
  const lock = 'node_modules/.package-lock.json';
  writeFileSync(lock, 'first');
  const identity = { head: 'commit', host: 'mac', flags: [], checks: ['core'], toolchain: 'A', names: ['one'] };
  const now = Date.now();
  const clock = t.mock.method(Date, 'now', () => now);
  const id = 'run-' + 'a'.repeat(32);
  const task = () => receipt('fixture', identity);
  task().store({ passed: 1, ignored: 0, adapterPassed: 0, bindings: 0 }, id);
  assert.equal(task().read(1)?.reusedFrom, id);
  assert.equal(receipt('different', identity).read(1), undefined);
  for (const update of [{ head: 'new' }, { host: 'win' }, { flags: ['wire'] }, { checks: ['cli'] },
    { toolchain: 'B' }, { names: ['renamed'] }, { names: [] }]) {
    assert.equal(receipt('fixture', { ...identity, ...update }).read(1), undefined, JSON.stringify(update));
  }
  writeFileSync(lock, 'second');
  assert.equal(task().read(1), undefined);
  writeFileSync(lock, 'first');
  mkdirSync('other');
  process.chdir('other');
  assert.equal(task().read(1), undefined);
  process.chdir(root);
  for (const age of [-1, 8 * 3600_000, 8 * 3600_000 + 1]) {
    clock.mock.mockImplementation(() => now + age);
    assert.equal(task().read(1), undefined);
  }
});

// One synthetic checkout whose only test file is discovered through a Git stand-in.
function checkout(t: TestContext, name: string) {
  const root = scratch('SyncDash', name);
  t.after(() => removeScratch(root));
  const input = join(root, 'Script/tests/example.test.mts');
  for (const dir of ['tools/builder/testing', 'Script/tests', 'Script/audits']) mkdirSync(join(root, dir), { recursive: true });
  const matrix = {
    schema: 1, examples: [{}], additive_checks: [], requires_impact_review: [],
    rules: {
      example: { paths: ['src/'], own: ['ui:example'], also: [], floor: 1 },
      docs: { paths: ['docs/'], own: ['review'], also: [], floor: 0 },
      backend: { paths: ['backend/'], own: ['core:unit::'], also: [], floor: 1 },
    },
    flags: { platform: { floor: 1, separate: ['native-host'] } },
    lanes: { 'native-host': 'host' },
  };
  writeFileSync(join(root, 'tools/builder/testing/matrix.json'), JSON.stringify(matrix));
  // Expose just the synthetic input to discovery and keep task receipts in scratch.
  writeFileSync(join(root, 'git.mjs'), `
    import child from 'node:child_process';
    import { appendFileSync, existsSync } from 'node:fs';
    let inventories = 0;
    import { syncBuiltinESMExports } from 'node:module';
    // Every native Cargo command is interrupted.
    const spawn = child.spawnSync;
    child.spawnSync = (command, ...rest) => command === 'cargo' ? { status: 130, signal: null } : spawn(command, ...rest);
    child.execFileSync = (command, args) => {
      if (command !== 'git') throw new Error(command);
      if (args.includes('--absolute-git-dir')) return process.cwd();
      if (args.includes('--show-prefix')) return Buffer.from('\\n');
      if (args.includes('--verify')) return Buffer.from('1'.repeat(40));
      if (args.includes('ls-files') && ++inventories === 2 && existsSync('simulate-drift')) {
        appendFileSync('Script/tests/example.test.mts', ' ');
      }
      if (args.includes('ls-files')) return Buffer.from(existsSync('Script/tests/example.test.mts')
        ? '? Script/tests/example.test.mts\\0' : '');
      if (args.includes('ls-tree') || args.includes('diff')) return Buffer.alloc(0);
      throw new Error('Unexpected Git request');
    };
    syncBuiltinESMExports();
  `);
  return { root, input };
}

test('history follows the verification result independently of receipts and previews', (t) => {
  const { root, input } = checkout(t, 'runner-history-');
  const mirror = join(root, 'mirror');
  const local = join(root, 'tools/testing/running-history');
  const seen = new Set<string>();
  function invoke(mode: string, ...args: string[]) {
    const outcome = join(root, 'outcome-' + seen.size + '.json');
    const result = spawnSync(process.execPath, [
      '--experimental-strip-types', '--import', './git.mjs', resolve('tools/builder/testing/cli.mts'), mode, '--json', ...args,
    ], { cwd: root, encoding: 'utf8', env: { ...unqueued, NODE_TEST_CONTEXT: undefined,
      RUN_HISTORY_DIR: mirror, RUN_HISTORY_PARENT_ID: 'fixture', BUILDER_TEST_RECEIPT: outcome } });
    const report = JSON.parse(result.stdout);
    const files = existsSync(local) ? readdirSync(local, { recursive: true, encoding: 'utf8' })
      .filter(file => file.endsWith('.json') && !seen.has(file)) : [];
    if (!files.length) {
      assert.equal(existsSync(mirror), false);
      assert.equal(existsSync(outcome), false);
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
    assert.deepEqual(JSON.parse(readFileSync(outcome, 'utf8')), {
      runId: record.runId, status: record.status, canContinue: ['passed', 'reused', 'skipped'].includes(record.status),
    });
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
  body("console.warn('private warning'); console.log('private stdout');");
  const preliminary = invoke('changed', '--stage', 'iterate', '--task', 'iteration');
  const hit = invoke('changed', '--stage', 'iterate', '--task', 'iteration');
  for (const { record, report } of [preliminary, hit]) {
    assert.equal(record.status, 'partial');
    assert.equal(record.exitCode, 0);
    assert.equal(record.steps.at(-1).status, 'pending');
    assert.equal(report.canContinue, false);
    assert.equal(report.verification, 'partial');
    assert.equal(report.preparation.nodeParsingCalls, 1);
    assert.equal(report.preparation.receiptLookupCalls, 1);
    assert.equal(report.preparation.inputRecheckCalls, 1);
    assert.deepEqual(Object.assign({}, ...record.steps.map((step: { results: object }) => step.results)),
      report.preparation);
  }
  assert.equal(hit.record.reusedFrom, preliminary.record.runId);
  assert.ok(!hit.record.steps.some((step: { name: string }) => step.name === 'Node tests'));
  const first = invoke('changed', '--task', 'private');
  assert.equal(first.report.status, 'PASS');
  assert.equal(first.record.status, 'passed');
  assert.equal(first.report.canContinue, true);
  assert.equal(first.record.results.passed, 1);
  assert.deepEqual(first.record.modules, ['ui:example']);
  const transcript = (record: {diagnosticRef: string}) =>
    readFileSync(join(mirror, 'syncdash-diagnostics', record.diagnosticRef), 'utf8');
  assert.match(transcript(first.record), /private warning/);
  assert.match(transcript(first.record), /private stdout/);
  const second = invoke('changed', '--task', 'private');
  assert.equal(second.record.reusedFrom, first.record.runId);
  assert.equal(second.report.reusedFrom, first.record.runId);
  assert.equal(second.report.reused, true);
  assert.equal(second.record.status, 'reused');
  assert.deepEqual(second.record.results, { reusedCases: 1 });
  const partial = invoke('changed', '--flag', 'platform');
  assert.equal(partial.report.status, 'UNVERIFIED');
  assert.equal(partial.record.status, 'partial');
  const drift = join(root, 'simulate-drift');
  writeFileSync(drift, '');
  const staleHit = invoke('changed', '--task', 'private');
  assert.equal(staleHit.record.status, 'stale');
  assert.ok(staleHit.record.steps.some((step: { status: string }) => step.status === 'reused'));
  assert.equal(staleHit.report.canContinue, false);
  unlinkSync(drift);
  body("appendFileSync(new URL(import.meta.url), ' ')");
  const stale = invoke('changed', '--task', 'private');
  assert.equal(stale.report.status, 'BLOCKED');
  assert.equal(stale.record.status, 'stale');
  writeFileSync(input, `import test from 'node:test';
    import assert from 'node:assert/strict';
    test('first failure', () => assert.equal('actual-中', 'expected-中'));
    test('last failure', () => { console.error('x'.repeat(9000)); throw new Error('private failure'); });`);
  const failure = invoke('changed');
  assert.equal(failure.report.status, 'FAIL');
  assert.equal(failure.record.status, 'failed');
  assert.equal(failure.record.steps.at(-1).status, 'failed');
  const details = transcript(failure.record);
  for (const marker of ['actual-中', 'expected-中', 'example.test.mts:3:', 'private failure', 'x'.repeat(9000)]) {
    assert.ok(details.includes(marker), marker.slice(0, 40));
  }
  assert.equal(failure.report.diagnosticRef, failure.record.diagnosticRef);
  assert.equal(failure.report.canContinue, false);
});

test('a queued run records its selection first and accounts for every selected check', t => {
  const { root, input } = checkout(t, 'selection-');
  let count = 0;
  function run(args: string[], env: Record<string, string> = {}) {
    const paths = Object.fromEntries(['RECEIPT', 'SELECTION', 'OUTCOMES'].map(name =>
      ['BUILDER_TEST_' + name, join(root, name + '-' + count + '.json')]));
    count++;
    const child = spawnSync(process.execPath, ['--experimental-strip-types', '--import', './git.mjs',
      resolve('tools/builder/testing/cli.mts'), 'run', '--json', ...args], { cwd: root, encoding: 'utf8', env: {
      ...unqueued, NODE_TEST_CONTEXT: undefined, RUN_HISTORY_DIR: join(root, 'mirror'), ...paths, ...env } });
    const read = (name: string) => existsSync(paths['BUILDER_TEST_' + name])
      ? JSON.parse(readFileSync(paths['BUILDER_TEST_' + name], 'utf8')) : undefined;
    const report = JSON.parse(child.stdout);
    assert.equal(report.selection, undefined);
    return { code: child.status, report, selection: read('SELECTION'), receipt: read('RECEIPT') };
  }
  // The comparison Builder documents for its history. Only an exact account is complete.
  interface Result {
    code: number | null;
    selection: Summary;
    receipt: { status: string; outcomes?: Outcome[] };
  }
  const ids = (items: { id: string }[]) => items.map(item => item.id);
  function coverage({ code, selection: { steps, pending }, receipt: { status, outcomes } }: Result) {
    if (!outcomes) return 'unreported';
    const unpassed = outcomes.some(o => !['passed', 'reused'].includes(o.state));
    const claimed = ['passed', 'reused'].includes(status);
    if (unpassed && (claimed || code === 0)) return 'contradictory';
    const unproven = outcomes.some(o => o.state === 'reused' && !o.from);
    if (unpassed || unproven || ids(outcomes).sort().join() !== ids(steps).sort().join()) return 'incomplete';
    const open = pending.length > 0 && (['partial', 'pending', 'deferred', 'skipped'].includes(status) ||
      (status === 'blocked' && !steps.length));
    if (!open && !(status === 'skipped' && !steps.length && code === 0) && !(claimed && code === 0)) return 'contradictory';
    return pending.length ? 'partial' : steps.length ? 'complete' : 'empty';
  }
  const body = (code: string) => writeFileSync(input, `import test from 'node:test';
    import { appendFileSync } from 'node:fs';
    test('case', () => { ${code} });`);

  // A nested run could otherwise claim the paths of its parent.
  body("if (Object.keys(process.env).some(key => /^BUILDER_TEST_/.test(key))) throw new Error('Inherited');");
  const full = run(['--task', 'one']);
  assert.equal(coverage(full), 'complete', full.report.detail);
  assert.deepEqual(full.receipt, { status: 'passed', runId: full.report.runId, canContinue: true,
    outcomes: [{ id: 'ui:example', state: 'passed' }] });
  const reused = run(['--task', 'one']);
  assert.equal(coverage(reused), 'complete');
  assert.deepEqual(reused.receipt.outcomes, [{ id: 'ui:example', state: 'reused', from: full.report.runId }]);

  const alter = (source: Result, outcomes: Outcome[]) =>
    coverage({ ...source, receipt: { ...source.receipt, outcomes } });
  const [outcome] = full.receipt.outcomes;
  for (const outcomes of [[], [outcome, { id: 'ui:other', state: 'passed' }], [{ id: 'ui:other', state: 'passed' }]]) {
    assert.equal(alter(full, outcomes), 'incomplete');
  }
  assert.equal(alter(reused, [{ id: 'ui:example', state: 'reused' }]), 'incomplete');

  // The same passing check leaves an iteration, an unverified host and a confirmation distinguishable.
  const pending = (result: Result) => result.selection.pending.map(p => p.kind + ' ' + p.id);
  const iteration = run(['--stage', 'iterate']);
  assert.equal(iteration.code, 0);
  assert.equal(coverage(iteration), 'partial');
  assert.deepEqual(pending(iteration), ['deferred handoff']);
  assert.notDeepEqual(iteration.selection.steps, full.selection.steps);
  const host = run(['--flag', 'platform']);
  assert.equal(coverage(host), 'partial');
  assert.deepEqual(pending(host), ['host native-host']);
  const confirmed = run(['--flag', 'platform', '--verified', 'native-host=smoke']);
  assert.equal(confirmed.receipt.status, 'passed');
  assert.equal(coverage(confirmed), 'partial');
  assert.deepEqual(pending(confirmed), ['manual native-host']);

  const unmapped = run(['--path', 'elsewhere/new.ts']);
  assert.equal(unmapped.code, 2);
  assert.deepEqual(unmapped.selection.steps, []);
  assert.deepEqual(pending(unmapped), ['unmapped unmapped:elsewhere/new.ts', 'review review']);
  const unreviewed = run(['--module', 'docs']);
  assert.equal(unreviewed.code, 2);
  assert.deepEqual(pending(unreviewed), ['deferred ui:example', 'review review']);
  assert.deepEqual(unreviewed.receipt.outcomes, []);
  const reviewed = run(['--path', 'docs/note.md', '--reviewed']);
  assert.deepEqual(reviewed.selection.steps, []);
  assert.deepEqual(pending(reviewed), ['manual review']);
  assert.equal(reviewed.receipt.status, 'skipped');
  // A refused request without any scope states what it lacks instead of looking like an empty change.
  unlinkSync(input);
  const scopeless = run(['--level', '1']);
  body('');
  assert.equal(scopeless.report.detail, 'Specify a changed path or --module');
  assert.deepEqual(scopeless.selection.steps, []);
  assert.deepEqual(pending(scopeless), ['manual scope']);
  for (const result of [unmapped, unreviewed, scopeless]) {
    assert.equal(result.code, 2);
    assert.equal(result.receipt.status, 'blocked');
  }
  for (const result of [unmapped, unreviewed, scopeless, reviewed]) assert.equal(coverage(result), 'partial');

  writeFileSync(join(root, 'simulate-drift'), '');
  const stale = run([]);
  assert.deepEqual(stale.receipt.outcomes, [{ id: 'ui:example', state: 'stale' }]);
  unlinkSync(join(root, 'simulate-drift'));
  body("throw new Error('broken');");
  const failed = run([]);
  assert.deepEqual(failed.receipt.outcomes, [{ id: 'ui:example', state: 'failed' }]);
  writeFileSync(input, 'not a test');
  const blocked = run([]);
  assert.deepEqual(blocked.receipt.outcomes, [{ id: 'ui:example', state: 'blocked' }]);
  for (const result of [stale, failed, blocked]) assert.equal(coverage(result), 'incomplete');

  // Discovery was interrupted, so there is no outcome that could read as a result.
  const interrupted = run(['--path', 'backend/one.txt']);
  assert.equal(interrupted.report.status, 'CANCELLED');
  assert.deepEqual(ids(interrupted.selection.steps), ['core:unit::']);
  assert.deepEqual(interrupted.receipt, { status: 'cancelled', runId: interrupted.report.runId, canContinue: false });
  assert.equal(coverage(interrupted), 'unreported');

  // Without a recorded selection nothing starts and nothing is claimed.
  const taken = join(root, 'taken.json');
  writeFileSync(taken, 'kept');
  const refusals = [taken, 'relative.json', join(root, 'missing/selection.json')].map(path =>
    run([], { BUILDER_TEST_SELECTION: path }));
  const policy = join(root, 'tools/builder/testing/matrix.json');
  const matrix = JSON.parse(readFileSync(policy, 'utf8'));
  matrix.rules['long' + 'x'.repeat(140_000)] = { paths: ['long/'], own: ['ui:example'], also: [], floor: 1 };
  writeFileSync(policy, JSON.stringify(matrix));
  const oversized = run(['--path', 'long/one.ts']);
  assert.match(oversized.report.detail, /bytes exceed 262144$/);
  for (const refused of [...refusals, oversized]) {
    assert.equal(refused.code, 2);
    assert.match(refused.report.detail, /Cannot record the test selection/);
    assert.equal(refused.report.runId, undefined);
    assert.equal(refused.receipt, undefined);
  }
  assert.equal(readFileSync(taken, 'utf8'), 'kept');
});

test('checks start in the published order and a failure leaves later ones skipped', () => {
  const checks = ['adapter', 'bindings', 'core:a::', 'core:b::', 'desktop:c::', 'format', 'lint:core', 'review',
    'typecheck', 'ui:log-parsing'];
  const names = ['a::one', 'b::two'];
  const group = {
    rust: [{ target: 'core', names }, { target: 'desktop', names: ['c::three'] }],
    node: [{ file: 'Script/tests/log-parsing.test.mts', names: ['case'] }], count: 4,
  };
  const libtest = (cases: string[]) => ['running ' + cases.length + ' tests', ...cases.map(name => `test ${name} ... ok`),
    `test result: ok. ${cases.length} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s`].join('\n');
  function outcomes(broken?: string, error = new Error('broken')) {
    const started: string[] = [];
    const tracked = tracker(ordered(checks).map(id => ({ id })));
    const run = () => execute(checks, group, (program, args) => {
      if (args.includes(broken!)) throw error;
      if (args.at(-1) === 'verify') return 'test result: ok. 3 passed; 0 failed;';
      if (args.includes('--check') && program !== 'cargo') return 'done: 71 generated types are current.';
      if (args.includes('--exact')) return libtest(args.includes('syncdash-desktop') ? ['c::three'] : names);
      return args.includes('--test') ? JSON.stringify({ file: 'Script/tests/log-parsing.test.mts', name: 'case', passed: true }) : '';
    }, undefined, (ids, action) => {
      started.push(...ids);
      return tracked.track(ids, action);
    });
    if (broken) assert.throws(run);
    else run();
    return { started, states: tracked.report() };
  }
  const passed = outcomes();
  assert.deepEqual(passed.started, ['adapter', 'format', 'lint:core', 'typecheck', 'bindings', 'core:a::', 'core:b::',
    'desktop:c::', 'ui:log-parsing']);
  assert.deepEqual(ordered(checks), passed.started);
  assert.ok(passed.states.every(item => item.state === 'passed'));
  // Selectors of one target share its command, so they share its state.
  const states = Object.fromEntries(outcomes('a::one').states.map(item => [item.id, item.state]));
  assert.deepEqual(states, { adapter: 'passed', format: 'passed', 'lint:core': 'passed', typecheck: 'passed',
    bindings: 'passed', 'core:a::': 'failed', 'core:b::': 'failed', 'desktop:c::': 'skipped', 'ui:log-parsing': 'skipped' });
  const cancelled = outcomes('c::three', new NativeFailure('stopped', 130, null)).states;
  assert.deepEqual(cancelled.slice(-2), [{ id: 'desktop:c::', state: 'cancelled' }, { id: 'ui:log-parsing', state: 'skipped' }]);
});

test('Node files share the state of their batch of 32 and keep their order', () => {
  const files = ['Script/audits', 'Script/tests'].flatMap(dir => readdirSync(dir).map(name => dir + '/' + name))
    .filter(file => directSelector(file)).sort();
  assert.ok(files.length > 33 && files.length <= 64);
  const checks = files.map(file => directSelector(file)!);
  const group = { rust: [], node: files.map(file => ({ file, names: ['case'] })), count: files.length };
  for (const broken of [undefined, 0, 1]) {
    const tracked = tracker(ordered(checks).map(id => ({ id })));
    let batch = 0;
    const run = () => execute(checks, group, (_, args) => {
      if (batch++ === broken) throw new NativeFailure('broken', 1, null);
      return args.filter(arg => files.includes(arg)).map(file => JSON.stringify({ file, name: 'case', passed: true })).join('\n');
    }, undefined, tracked.track);
    if (broken === undefined) assert.equal(run().passed, files.length);
    else assert.throws(run);
    const states = broken === undefined ? ['passed', 'passed'] : broken ? ['passed', 'failed'] : ['failed', 'skipped'];
    assert.deepEqual(tracked.report(), checks.map((id, index) => ({ id, state: states[index < 32 ? 0 : 1] })));
  }
});

test('outcomes that do not fit the receipt move to their own new file', t => {
  const root = scratch('SyncDash', 'outcomes-');
  t.after(() => removeScratch(root));
  const path = join(root, 'outcomes.json');
  const result = { status: 'passed', runId: 'run-a', canContinue: true };
  const many = Array.from({ length: 300 }, (_, n) => ({ id: 'ui:case-' + n, state: 'passed' }));
  assert.deepEqual(JSON.parse(withOutcomes(result, many.slice(0, 2), path)), { ...result, outcomes: many.slice(0, 2) });
  assert.equal(existsSync(path), false);
  const text = withOutcomes(result, many, path);
  const data = readFileSync(path);
  assert.deepEqual(JSON.parse(text), { ...result, outcomesRef: {
    sha256: createHash('sha256').update(data).digest('hex'), bytes: data.length } });
  assert.deepEqual(JSON.parse(data.toString()), many);
  // An occupied path loses the outcomes, which Builder reports, and never the receipt.
  assert.deepEqual(JSON.parse(withOutcomes(result, many, path)), result);
});

test('only an explicit admission leaves the summary out, whatever the shell exports', () => {
  const args = ['--json', '--path', 'unknown/new.ts'];
  const env = { ...process.env, SYNCDASH_TEST_ADMISSION: '1', BUILDER_QUEUE_WORKER: undefined, RUN_HISTORY_SOURCE: 'cli' };
  const native = (output: string) => {
    const { elapsedMs, selection, ...report } = JSON.parse(output);
    assert.equal(typeof elapsedMs, 'number');
    return { selection, report };
  };
  const [python, ...flags] = process.platform === 'win32' ? ['py', '-3'] : ['python3'];
  const entry = (mode: string) => {
    const child = spawnSync(python, [...flags, '-B', 'tools/builder/test.py', mode, ...args], { encoding: 'utf8', env });
    assert.equal(child.status, 2, child.stderr);
    return native(child.stdout);
  };
  const plan = entry('plan');
  const refused = entry('run');
  assert.deepEqual(plan.selection.pending.map((item: { id: string }) => item.id), ['unmapped:unknown/new.ts', 'review']);
  assert.equal(refused.selection, undefined);
  assert.deepEqual(refused.report, plan.report);
});

test('named paths keep commit and push focused and defer Rust discovery even at release', () => {
  for (const node of ['edit', 'commit', 'push', 'release']) {
    const result = spawnSync(process.execPath, [
      '--experimental-strip-types', 'tools/builder/testing/cli.mts', 'plan', '--node', node,
      '--path', 'Dev/src/workflow/pipeline/compare/matching.rs', '--json',
    ], { encoding: 'utf8' });
    const plan = JSON.parse(result.stdout);
    assert.equal(result.status, 0, plan.detail);
    assert.equal(plan.rows.length, 1);
    assert.equal(plan.inventory, undefined);
    assert.equal(plan.level, node === 'release' ? 3 : 2);
    assert.equal(plan.checks.includes('full'), node === 'release');
  }
});

test('npm verification scripts use one recorder and plan without running a command', (t) => {
  const root = scratch('SyncDash', 'npm-history-');
  t.after(() => removeScratch(root));
  const mirror = join(root, 'mirror');
  const local = join(root, 'tools/testing/running-history');
  const entry = 'tools/builder/testing/npm-test.mjs';
  const scripts = JSON.parse(readFileSync('package.json', 'utf8')).scripts;
  for (const alias of Object.keys(suites)) {
    if (alias === 'gen:types' || alias === 'gen:types:check') {
      assert.equal(scripts[alias], ['node', ...suites[alias][0].slice(2)].join(' '));
    } else {
      assert.equal(scripts[alias], 'node --experimental-strip-types ' + entry);
    }
  }
  for (const dir of ['tools/builder/testing', 'Script/testing', 'node_modules/typescript/bin']) {
    mkdirSync(join(root, dir), { recursive: true });
  }
  for (const file of [entry, 'tools/builder/testing/suites.mts', 'Script/testing/test-alias.mjs',
    'Script/testing/run-history.mjs']) copyFileSync(file, join(root, file));
  const invoke = (alias: string, ...args: string[]) => spawnSync(process.execPath,
    ['--experimental-strip-types', entry, ...args], { cwd: root, encoding: 'utf8', env: {
      ...process.env, RUN_HISTORY_DIR: mirror, npm_execpath: 'fixture', npm_lifecycle_event: alias,
    } });
  const preview = invoke('test:all', '--plan');
  assert.equal(preview.status, 0, preview.stderr);
  assert.deepEqual(preview.stdout.trim().split(/\r?\n/), suites['test:all'].map(([name]) => name));
  assert.equal(existsSync(mirror), false);
  writeFileSync(join(root, 'node_modules/typescript/bin/tsc'), "process.exitCode = process.argv[2] === '--noEmit' ? 0 : 1;");
  const result = invoke('typecheck');
  assert.equal(result.status, 0, result.stderr);
  const files = readdirSync(mirror, { recursive: true, encoding: 'utf8' }).filter(f => f.endsWith('.json'));
  assert.equal(files.length, 1);
  const text = readFileSync(join(mirror, files[0]), 'utf8');
  assert.equal(text, readFileSync(join(local, files[0]), 'utf8'));
  assert.equal(JSON.parse(text).status, 'passed');
});

test('Linux workflow records each shell step and propagates failure', (t) => {
  if (process.platform === 'win32') return;
  const root = scratch('SyncDash', 'ci-history-');
  t.after(() => removeScratch(root));
  const workflow = readFileSync('.github/workflows/builder.yml', 'utf8');
  const mirror = join(root, 'mirror');
  const script = join(root, 'fixture.sh');
  for (const stage of ['build', 'smoke', 'package']) {
    assert.ok(workflow.includes('shell: node tools/builder/ci.mjs ' + stage + ' {0}'));
    const fails = stage === 'smoke';
    writeFileSync(script, fails ? 'false | true\nexit 0\n' : 'exit 0\n');
    const result = spawnSync(process.execPath, [resolve('tools/builder/ci.mjs'), stage, script], {
      cwd: root, encoding: 'utf8', env: { ...process.env, RUN_HISTORY_DIR: mirror, GITHUB_SHA: 'a'.repeat(40) },
    });
    assert.equal(result.status, fails ? 1 : 0, result.stderr);
  }
  const files = readdirSync(mirror, { recursive: true, encoding: 'utf8' }).filter(f => f.endsWith('.json'));
  assert.equal(files.length, 3);
  const records = files.map(f => JSON.parse(readFileSync(join(mirror, f), 'utf8')));
  assert.deepEqual(records.map(r => [r.stage, r.kind, r.status]).sort(),
    [['build', 'build', 'passed'], ['package', 'build', 'passed'], ['smoke', 'test', 'failed']]);
});

test('frontend builds and dev preserve Vite arguments and inherit Builder history', (t) => {
  const root = scratch('SyncDash', 'frontend-history-');
  t.after(() => removeScratch(root));
  const mirror = join(root, 'mirror');
  const entry = 'tools/builder/frontend.mjs';
  const scripts = JSON.parse(readFileSync('package.json', 'utf8')).scripts;
  mkdirSync(join(root, 'node_modules/vite/bin'), { recursive: true });
  writeFileSync(join(root, 'node_modules/vite/bin/vite.js'), `
    console.log(JSON.stringify(process.argv.slice(2)));
    if (process.argv.includes('fail')) process.exitCode = 7;
  `);
  function invoke(stage: string, parent: string | undefined, ...args: string[]) {
    assert.equal(scripts[stage], 'node ' + entry + ' ' + stage);
    return spawnSync(process.execPath, [resolve(entry), stage, ...args], { cwd: root, encoding: 'utf8',
      env: { ...process.env, RUN_HISTORY_DIR: mirror, RUN_HISTORY_PARENT_ID: parent } });
  }
  for (const parent of [undefined, 'builder']) {
    for (const flag of ['--version', '-v']) {
      assert.equal(invoke('build', parent, '--mode', 'qa', flag).stdout.trim(), '["--version"]');
      assert.equal(invoke('dev', parent, 'build', flag).stdout.trim(), '["--version"]');
    }
    assert.equal(invoke('build', parent, '--', '-h').stdout.trim(), '["build","--help"]');
    assert.equal(invoke('build', parent, '--plan').stdout.trim(), 'Vite frontend build');
  }
  assert.equal(invoke('dev', 'builder', '--port', '5173').stdout.trim(), '["--port","5173"]');
  assert.equal(invoke('build', 'builder', '--mode', 'qa').stdout.trim(), '["build","--mode","qa"]');
  assert.equal(existsSync(mirror), false);
  assert.equal(invoke('build', undefined).status, 0);
  assert.equal(invoke('dev', undefined, 'fail').status, 7);
  const files = readdirSync(mirror, { recursive: true, encoding: 'utf8' }).filter(f => f.endsWith('.json'));
  assert.equal(files.length, 2);
  const records = files.map(f => {
    const text = readFileSync(join(mirror, f), 'utf8');
    assert.equal(text, readFileSync(join(root, 'tools/builder/running-history', f), 'utf8'));
    return JSON.parse(text);
  });
  assert.deepEqual(records.map(r => [r.stage, r.kind, r.status]).sort(),
    [['build', 'build', 'passed'], ['dev', 'build', 'failed']]);
});

test('binding generation previews skip Cargo and standalone checks and builds record once', (t) => {
  const root = scratch('SyncDash', 'bindings-history-');
  t.after(() => removeScratch(root));
  const mirror = join(root, 'mirror');
  mkdirSync(join(root, 'Script/testing'), { recursive: true });
  for (const file of ['Script/gen-types.mjs', 'Script/testing/run-history.mjs', 'Script/testing/scratch.mjs']) {
    copyFileSync(file, join(root, file));
  }
  writeFileSync(join(root, 'cargo.mjs'), `
    import child from 'node:child_process';
    import { mkdirSync, writeFileSync } from 'node:fs';
    import { join } from 'node:path';
    import { syncBuiltinESMExports } from 'node:module';
    child.execFileSync = (program, args, options) => {
      if (program !== 'cargo' || !args.includes('export_bindings')) throw new Error(program);
      writeFileSync('invoked', 'yes');
      const dir = join(options.env.TS_RS_EXPORT_DIR, '../Dev/typescript/core/types/generated');
      mkdirSync(dir, { recursive: true });
      writeFileSync(join(dir, 'Demo.ts'), 'export type Demo = string;');
    };
    syncBuiltinESMExports();
  `);
  function invoke(parent: string | undefined, ...args: string[]) {
    const result = spawnSync(process.execPath, ['--import', './cargo.mjs', 'Script/gen-types.mjs', ...args], {
      cwd: root, encoding: 'utf8', env: { ...process.env, RUN_HISTORY_DIR: mirror, RUN_HISTORY_PARENT_ID: parent },
    });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout;
  }
  for (const flag of ['--help', '--plan', '--version', '--dry-run']) {
    assert.match(invoke(undefined, flag), /Usage:/);
    assert.match(invoke('parent', '--check', flag), /Usage:/);
  }
  assert.equal(existsSync(join(root, 'invoked')), false);
  assert.equal(existsSync(mirror), false);
  assert.match(invoke(undefined), /done: 1 types/);
  assert.match(invoke(undefined, '--check'), /1 generated types are current/);
  invoke('parent');
  invoke('parent', '--check');
  const files = readdirSync(mirror, { recursive: true, encoding: 'utf8' }).filter(f => f.endsWith('.json'));
  assert.equal(files.length, 2);
  const records = files.map(f => JSON.parse(readFileSync(join(mirror, f), 'utf8')));
  assert.deepEqual(records.map(r => [r.stage, r.kind, r.status]).sort(),
    [['gen:types', 'build', 'passed'], ['gen:types:check', 'test', 'passed']]);
});

test('native adapter verification rejects empty or zero-case runs', () => {
  const empty = { rust: [], node: [], count: 0 };
  for (const output of ['', 'test result: ok. 0 passed; 0 failed; 0 ignored;', 'test result: ok. 4 passed; 1 failed; 0 ignored;']) {
    assert.throws(() => execute(['adapter'], empty, () => output), /no passing adapter tests/);
  }
  let verified = false;
  const result = execute(['adapter'], empty, (program, args) => {
    assert.equal(program, process.platform === 'win32' ? 'cmd.exe' : './builder.command');
    assert.equal(args.at(-1), 'verify');
    verified = true;
    return 'test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;';
  });
  assert.ok(verified);
  assert.equal(result.adapterPassed, 11);
  assert.equal(result.passed, 0);
});

test('native output survives parser overflow and abnormal termination', () => {
  const chunks: Buffer[] = [];
  const run = nativeRunner({ ref: 'fixture.log', write: chunk => chunks.push(Buffer.from(chunk)) }, 8192);
  const output = () => Buffer.concat(chunks).toString('utf8');
  assert.equal(run(process.execPath, ['-e',
    "const fs = require('node:fs'); fs.writeSync(2, 'target'); fs.writeSync(1, 'case')"], 'ordered'), 'targetcase');
  assert.throws(() => run(process.execPath, ['-e', "console.log('early' + '中'.repeat(30000) + 'late')"]),
    /parser limit/);
  assert.ok(output().includes('early' + '中'.repeat(30000) + 'late'));
  assert.throws(() => run(process.execPath, ['-e', "console.error('warning'); process.exitCode = 7"]),
    (e: unknown) => e instanceof NativeFailure && e.exitCode === 7 && !e.signal);
  assert.match(output(), /warning/);
  for (const code of [130, 143, 0xC000013A, -1073741510]) {
    const error = new NativeFailure('interrupted', code, null);
    assert.ok(error.cancelled);
    assert.equal(error.signal, undefined);
    assert.equal(error.exitCode, code);
  }
  assert.equal(new NativeFailure('failed', 7, null).cancelled, false);
  if (process.platform !== 'win32') {
    assert.throws(() => run(process.execPath, ['-e', "process.kill(process.pid, 'SIGTERM')"]),
      (e: unknown) => e instanceof NativeFailure && e.cancelled && e.exitCode === -15 && e.signal === 15);
  }
});

test('cross-target gaps are partial and a compiler failure takes priority', t => {
  const root = scratch('SyncDash', 'cross-history-');
  t.after(() => removeScratch(root));
  const mirror = join(root, 'mirror');
  const entry = 'tools/builder/testing/npm-test.mjs';
  for (const dir of ['tools/builder/testing', 'Script/testing']) mkdirSync(join(root, dir), { recursive: true });
  for (const file of [entry, 'tools/builder/testing/suites.mts', 'Script/testing/test-alias.mjs',
    'Script/testing/run-history.mjs']) copyFileSync(file, join(root, file));
  writeFileSync(join(root, 'Script/check-cross.mjs'), `
    import child from 'node:child_process';
    import { syncBuiltinESMExports } from 'node:module';
    child.spawnSync = command => {
      if (command === 'rustc') return { stdout: 'host: aarch64-apple-darwin', status: 0 };
      if (command === 'rustup') return { stdout: 'x86_64-pc-windows-msvc', status: 0 };
      if (command === 'cargo') return { status: 1, stderr: process.env.FAKE_ERROR };
      throw new Error('Unexpected command');
    };
    syncBuiltinESMExports();
    await import(${JSON.stringify(new URL('../check-cross.mjs', import.meta.url).href)});
  `);
  for (const [error, code, status] of [['failed to find tool', 2, 'partial'], ['compile error', 1, 'failed']] as const) {
    const result = spawnSync(process.execPath, ['--experimental-strip-types', entry], {
      cwd: root, encoding: 'utf8', env: { ...process.env, npm_execpath: 'fixture', npm_lifecycle_event: 'check:cross',
        FAKE_ERROR: error, RUN_HISTORY_DIR: mirror },
    });
    assert.equal(result.status, code, result.stderr);
    assert.match(result.stderr, /UNVERIFIED/);
    assert.ok(result.stderr.includes(error));
    const records = readdirSync(mirror, { recursive: true, encoding: 'utf8' })
      .filter(file => file.endsWith('.json')).map(file => JSON.parse(readFileSync(join(mirror, file), 'utf8')));
    const record = records.find(r => r.exitCode === code);
    assert.equal(record.status, status);
    assert.equal(record.steps[0].status, status);
  }
});

test('all project routes reject missing callers even after an earlier classify flag', () => {
  const [python, ...flags] = process.platform === 'win32' ? ['py', '-3'] : ['python3'];
  for (const mode of ['quick', 'standard', 'direct']) {
    for (const source of [undefined, 'unknown']) {
      const child = spawnSync(python, [...flags, '-B', 'tools/builder/test.py', 'run',
        '--stage=classify', '--stage', 'iterate', '--mode', mode, '--paths', 'Script/tests/byte-size-format.test.mts',
        '--json'], { encoding: 'utf8', env: { ...process.env, RUN_HISTORY_SOURCE: source } });
      assert.equal(child.status, 2, child.stderr);
      assert.match(JSON.parse(child.stdout).error, /RUN_HISTORY_SOURCE/);
    }
  }
});
