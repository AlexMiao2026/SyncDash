import { spawnSync } from 'node:child_process';
import { existsSync, writeFileSync } from 'node:fs';
import { readChanges } from './changes.mts';
import { checkpoint, decision, help, noScope, options } from './checkpoint.mts';
import { NativeFailure, nativeRunner, type Transcript } from './diagnostics.mts';
import { digest, environment, preparation, receipt, unchanged } from './evidence.mts';
import { Run, type Step } from '../../../Script/testing/run-history.mjs';
import { discover, execute } from './runner.mts';
import { directSelector, levels, readMatrix } from './selection.mts';
import { record, summarize, tracker, withOutcomes } from './summary.mts';

const costs = [
  'Diff review only', 'Seconds warm, compilation may dominate',
  'Seconds to minutes, possible compiler and disk load', 'Entire local suite, allow minutes cold',
];
const [mode, ...args] = process.argv.slice(2);
const start = performance.now();
const json = args.includes('--json');
const report: Record<string, unknown> = {};
const log = (message: string) => { if (!json) console.log(message); };

function finish(status: string, code = 0, detail?: string) {
  process.exitCode = code;
  const elapsedMs = Math.round(performance.now() - start);
  if (json) console.log(JSON.stringify({ ...report, status, elapsedMs, detail }, null, 2));
  else console.log(status + ' · ' + elapsedMs + ' ms' + (detail ? ' · ' + detail : ''));
}

function main() {
  if (args.includes('--help')) return console.log(help);
  if (!['plan', 'admit', 'list', 'run', 'changed'].includes(mode)) throw new Error(help);
  const opts = options(args);
  const matrix = readMatrix();
  if (mode === 'list') {
    const modules = Object.entries(matrix.rules).map(([id, rule]) => [id, rule.execution] as const);
    const entries = [...modules, ...Object.entries(matrix.nodeExecution ?? {})].sort(([a], [b]) => a.localeCompare(b))
      .map(([id, preference]) => [id, { execution: { ...preference,
        ...decision(preference?.preferredMode ?? 'standard', opts) } }] as const);
    if (json) console.log(JSON.stringify({ modules: Object.fromEntries(entries) }));
    else for (const [id, item] of entries) console.log(id + ' · ' + item.execution.executionMode);
    return;
  }
  // test.py asks to admit a run before queueing it. This is a plan without the public summary,
  // because its output becomes that of the run when the plan is refused.
  const preview = mode === 'plan' || mode === 'admit' || opts.stage === 'classify';
  if (mode === 'changed' && !preview && process.env.BUILDER_QUEUE_WORKER !== '1'
    && existsSync('tools/builder/test.py')) {
    const [python, ...flags] = process.platform === 'win32' ? ['py', '-3'] : ['python3'];
    const result = spawnSync(python, [...flags, '-B', 'tools/builder/test.py', 'run', ...args], { stdio: 'inherit' });
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 1;
    return;
  }
  const receiptPath = preview ? undefined : process.env.BUILDER_TEST_RECEIPT;
  // Only the owner of the receipt reports to Builder. Nested runs must not inherit these paths.
  const selectionPath = receiptPath && process.env.BUILDER_TEST_SELECTION;
  const outcomesPath = process.env.BUILDER_TEST_OUTCOMES;
  for (const name of ['BUILDER_TEST_RECEIPT', 'BUILDER_TEST_SELECTION', 'BUILDER_TEST_OUTCOMES']) delete process.env[name];
  let tracked: ReturnType<typeof tracker> | undefined;
  function publish(status: string) {
    report.verification = status;
    report.canContinue = ['passed', 'reused', 'skipped'].includes(status);
    if (!receiptPath) return;
    const result = { status, runId: report.runId, canContinue: report.canContinue };
    writeFileSync(receiptPath, tracked ? withOutcomes(result, tracked.report(), outcomesPath)
      : JSON.stringify(result), { flag: 'wx' });
  }
  const changes = readChanges(opts);
  const planned = checkpoint(matrix, changes, opts);
  const { obligations, ...plan } = planned;
  const actual = process.env.SYNCDASH_TEST_EXECUTION;
  delete process.env.SYNCDASH_TEST_EXECUTION;
  if (!preview) {
    if (process.env.BUILDER_QUEUE_WORKER === '1') plan.execution.executionMode = 'standard';
    else if (actual === 'quick') {
      if (plan.execution.executionMode !== 'quick') throw new Error('Selection changed before Quick execution. Replan.');
    } else plan.execution.executionMode = 'direct';
  }
  const { head, base, digest: inputs } = changes;
  const policy = digest(matrix);
  const { checks, level, pending, rows, blocked, required, unverified, lanes } = plan;
  Object.assign(report, { head, base, inputs, policy, node: opts.node, stage: opts.stage, staged: opts.staged,
    flags: opts.flags, ...plan, cost: costs[level] });
  if (json && mode === 'plan' && opts.stage !== 'classify') {
    report.selection = summarize(matrix, planned, changes, opts);
  }
  if (selectionPath) {
    const selection = summarize(matrix, planned, changes, opts);
    record(selectionPath, selection);
    tracked = tracker(selection.steps);
  }
  log('Execution ' + plan.execution.executionMode + ' · preferred ' + plan.execution.preferredMode);
  log(opts.stage + ' · L' + level + ' ' + levels[level] + ' · ' + costs[level]);
  log('Revision ' + head.slice(0, 10) + ' · inputs ' + inputs.slice(0, 12));
  for (const row of rows) {
    log('  ' + (row.path || '(requested)') + ' → ' + row.owner + ' · L' + row.level +
      (row.floor > row.level ? ' → L' + row.floor + ' at handoff' : ''));
  }
  for (const lane of lanes) log(lane.status + ' · ' + lane.lane + (lane.evidence ? ' · ' + lane.evidence : ''));
  for (const reason of [...blocked, ...required]) log('  ' + reason);
  if (plan.pendingHandoff) {
    const gap = plan.pendingHandoff;
    log('Preliminary only · handoff L' + gap.level);
    for (const item of gap.paths) log('  Deferred ' + item.path + ' → ' + item.owner);
    for (const item of [...gap.checks, ...gap.blocked, ...gap.required, ...gap.lanes]) log('  Pending ' + item);
  }
  if (checks.length) log('Checks · ' + checks.join(', '));
  if (blocked.length || (!preview && required.length)) {
    publish('blocked');
    return finish('BLOCKED', 2);
  }
  const startHistory = () => {
    const run = new Run(process.cwd(), 'syncdash', {
      ...plan.execution, stage: opts.stage, tier: 'L' + level,
      modules: [...new Set(rows.filter(row => Object.hasOwn(matrix.rules, row.owner) || directSelector(row.path))
        .map(row => row.owner))],
      revision: { commit: head, inputFingerprint: inputs, dirty: changes.dirty },
    });
    report.runId = run.runId;
    log('Run ' + run.runId);
    return run;
  };
  if (!rows.length) {
    if (!preview) startHistory().finish('skipped', { steps: [], exitCode: 0 });
    publish('skipped');
    return finish('NO CHANGES', 0, 'No tests requested');
  }
  if (obligations.unscoped) {
    publish('blocked');
    return finish('BLOCKED', 2, noScope);
  }

  if (preview) return finish('PLAN', 0, 'Case discovery and toolchain checks deferred to execution');
  const history = startHistory();
  let preparing = true;
  let diagnostics: Transcript | undefined;
  const steps: Step[] = [];
  const metrics = preparation();
  const counters: Record<string, number> = {};
  report.preparation = counters;
  function check<T>(name: string, action: () => T, results?: Record<string, number>) {
    const step: Step = { name, status: 'running', ...(results ? { results } : {}) };
    steps.push(step);
    history.update({ steps });
    const started = performance.now();
    try {
      const result = action();
      step.status = 'passed';
      return result;
    } catch (error) {
      step.status = preparing ? 'blocked' : 'failed';
      throw error;
    } finally {
      step.durationMs = Math.floor(performance.now() - started);
      if (results) Object.assign(counters, results);
    }
  }

  function prepare<T>(label: string, key: string, action: () => T): T {
    const { measure, results } = preparation();
    return check(label, () => measure(key, action), results);
  }

  try {
    diagnostics = history.openDiagnostics();
    report.diagnosticRef = diagnostics.ref;
    log('Diagnostics ' + diagnostics.ref);
    const invoke = nativeRunner(diagnostics);
    const { inventory, host } = check('Inventory and toolchain', () => {
      const inventory = discover(checks, changes.files, matrix, invoke, metrics.measure);
      const host = environment(!!inventory.rust.length || checks.some(c =>
        c === 'adapter' || c === 'bindings' || c === 'format' || c.startsWith('lint:')), invoke, metrics.measure);
      return { inventory, host };
    }, metrics.results);
    Object.assign(report, { inventory, host });
    log(inventory.count + ' cases · ' + inventory.rust.length + ' Rust targets · ' +
      inventory.node.length + ' Node files · ' + host.host);

    const task = opts.task;
    const lookup = task && inventory.count ? prepare('Task lookup', 'receiptLookup', () => {
      const cache = receipt(task, { head, base, inputs, policy, inventory, checks, host,
        paths: changes.paths, flags: opts.flags });
      return { cache, prior: cache.read(inventory.count) };
    }) : undefined;
    const prior = lookup?.prior;
    log(prior ? 'Reusing matching task evidence' : 'Running selected checks');
    preparing = false;
    const prepared = steps.length;
    if (prior) steps.push({ name: 'Task receipt', status: 'reused' });
    if (prior) tracked?.settle('reused', prior.reusedFrom);
    const result = prior ?? execute(checks, inventory, invoke, check, tracked?.track);
    if (checks.includes('adapter') !== (result.adapterPassed > 0)) throw new Error('Missing or unexpected adapter evidence');
    if (result.passed !== inventory.count) throw new Error('Incomplete verification');
    const executed = steps.length > prepared;
    if (!prepare('Input recheck', 'inputRecheck', () => unchanged(changes, readChanges(opts), opts.staged))) {
      history.finish('stale', { steps, exitCode: 2 });
      tracked?.settle('stale');
      publish('stale');
      return finish('BLOCKED', 2, 'Inputs changed during verification. Replan before handoff.');
    }
    Object.assign(report, { ...result, reused: !!prior });
    if (result.adapterPassed) log(result.adapterPassed + ' Builder adapter tests passed');
    if (result.passed || !result.adapterPassed) log(result.passed + ' passed · ' + result.bindings + ' generated types checked' +
      (checks.includes('full') ? ' · ' + result.ignored + ' opt-in cases ignored' : ''));
    if (!prior) lookup?.cache.store(result, history.runId);
    const partial = unverified.length > 0 || !!plan.pendingHandoff;
    if (plan.pendingHandoff) steps.push({ name: 'Handoff', status: 'pending' });
    const outcome = partial ? 'partial' : prior ? 'reused' : executed ? 'passed' : 'skipped';
    for (const lane of lanes) {
      const name = /^[a-z][a-z0-9-]{0,63}$/.test(lane.lane) ? lane.lane : 'Separate verification';
      steps.push({ name, status: lane.status === 'PASS' ? 'reused'
        : lane.status === 'UNVERIFIED' ? 'pending' : 'skipped' });
    }
    const { passed, bindings, ignored, adapterPassed } = result;
    history.finish(outcome, { steps, ...(prior ? { reusedFrom: prior.reusedFrom } : {}), exitCode: unverified.length ? 2 : 0,
      results: prior ? { reusedCases: passed + adapterPassed }
        : { passed, bindings, ignored, ...(adapterPassed ? { adapterPassed } : {}) } });
    publish(outcome);
    if (unverified.length) return finish('UNVERIFIED', 2, unverified.join(', '));
    if (opts.stage === 'iterate') return finish('PASS', 0, 'Preliminary only, handoff floor L' + pending);
    return finish('PASS');
  } catch (error) {
    const native = error instanceof NativeFailure ? error : undefined;
    const signal = native?.signal;
    const cancelled = native?.cancelled;
    const status = cancelled ? 'cancelled' : preparing ? 'blocked' : 'failed';
    const exitCode = native?.exitCode ?? (preparing ? 2 : 1);
    const detail = error instanceof Error ? error.message : String(error);
    if (cancelled && steps.length) steps.at(-1)!.status = 'cancelled';
    if (native) Object.assign(report, { exitCode, signal });
    try {
      diagnostics?.write('\n' + (error instanceof Error ? error.stack : detail) + '\n');
    } catch (failure) {
      console.error('Failed to append diagnostics:', failure);
    }
    history.finish(status, { steps, exitCode, ...(signal ? { signal } : {}) });
    // An interrupted preparation decided nothing about any check, so it reports no outcomes.
    if (preparing && cancelled) tracked = undefined;
    else if (preparing) tracked?.settle(status);
    publish(status);
    finish(cancelled ? 'CANCELLED' : preparing ? 'BLOCKED' : 'FAIL', signal ? 128 + signal : exitCode, detail);
  }
}

try {
  main();
} catch (error) {
  finish('BLOCKED', 2, error instanceof Error ? error.message : String(error));
}
