import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import test from 'node:test';

import { readChanges } from '../../tools/builder/testing/changes.mts';
import { nativeRunner, NativeFailure } from '../../tools/builder/testing/diagnostics.mts';
import { unchanged } from '../../tools/builder/testing/evidence.mts';
import { discover, execute, verifyFull } from '../../tools/builder/testing/runner.mts';
import { removeScratch, scratch } from '../testing/scratch.mjs';
import { suites } from '../../tools/builder/testing/suites.mts';
import { readMatrix } from '../../tools/builder/testing/selection.mts';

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
  const result = execute(['full', 'typecheck'], inventory, (program, args) => {
    if (program === 'cargo') {
      calls.push('cargo');
      return output;
    }
    assert.equal(program, process.execPath);
    calls.push(args.at(-1)!);
    return '';
  });
  assert.equal(result.passed, 2);
  assert.deepEqual(calls, ['--noEmit', '--check', 'cargo', 'Script/tests/*.test.mts', 'Script/audits/*.audit.mts']);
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
  for (const dir of ['tools/builder/testing', 'Script/tests', 'Script/audits']) mkdirSync(join(root, dir), { recursive: true });
  const matrix = {
    schema: 1, examples: [{}], additive_checks: [], requires_impact_review: [],
    rules: {
      example: { paths: ['src/'], own: ['ui:example'], also: [], floor: 1 },
      docs: { paths: ['docs/'], own: ['review'], also: [], floor: 0 },
    },
    flags: { platform: { floor: 1, separate: ['native-host'] } },
  };
  writeFileSync(join(root, 'tools/builder/testing/matrix.json'), JSON.stringify(matrix));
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
    const outcome = join(root, 'outcome-' + seen.size + '.json');
    const result = spawnSync(process.execPath, [
      '--experimental-strip-types', '--import', './git.mjs', resolve('tools/builder/testing/cli.mts'), mode, '--json', ...args,
    ], { cwd: root, encoding: 'utf8', env: { ...process.env, NODE_TEST_CONTEXT: undefined,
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
  const first = invoke('changed', '--task', 'private');
  assert.equal(first.report.status, 'PASS');
  assert.equal(first.record.status, 'passed');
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
