import { spawnSync } from 'node:child_process';
import { existsSync, writeFileSync } from 'node:fs';
import { readChanges } from './changes.mts';
import { checkpoint, help, options } from './checkpoint.mts';
import { digest, environment, receipt, unchanged } from './evidence.mts';
import { Run, type Step } from '../../../Script/testing/run-history.mjs';
import { discover, execute } from './runner.mts';
import { directSelector, levels, readMatrix } from './selection.mts';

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
  if (!['plan', 'list', 'run', 'changed'].includes(mode)) throw new Error(help);
  const opts = options(args);
  const matrix = readMatrix();
  if (mode === 'list') {
    const modules = Object.keys(matrix.rules).sort();
    if (json) console.log(JSON.stringify(modules));
    else console.log(modules.join('\n'));
    return;
  }
  const preview = mode === 'plan' || opts.stage === 'classify';
  if (mode === 'changed' && !preview && !process.env.CI && process.env.BUILDER_QUEUE_WORKER !== '1'
    && existsSync('../builder_app/tools/project_queue.py')) {
    const [python, ...flags] = process.platform === 'win32' ? ['py', '-3'] : ['python3'];
    const result = spawnSync(python, [...flags, '-B', 'tools/builder/test.py', 'run', ...args], { stdio: 'inherit' });
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 1;
    return;
  }
  const receiptPath = preview ? undefined : process.env.BUILDER_TEST_RECEIPT;
  delete process.env.BUILDER_TEST_RECEIPT;
  function publish(status: string) {
    if (receiptPath) writeFileSync(receiptPath, JSON.stringify({
      status, runId: report.runId, canContinue: ['passed', 'reused', 'skipped'].includes(status),
    }), { flag: 'wx' });
  }
  const changes = readChanges(opts);
  const plan = checkpoint(matrix, changes, opts);
  const { head, base, digest: inputs } = changes;
  const policy = digest(matrix);
  const { checks, level, pending, rows, blocked, required, unverified, lanes } = plan;
  Object.assign(report, { head, base, inputs, policy, node: opts.node, stage: opts.stage, staged: opts.staged,
    flags: opts.flags, ...plan, cost: costs[level] });
  log(opts.stage + ' · L' + level + ' ' + levels[level] + ' · ' + costs[level]);
  log('Revision ' + head.slice(0, 10) + ' · inputs ' + inputs.slice(0, 12));
  for (const row of rows) {
    log('  ' + (row.path || '(requested)') + ' → ' + row.owner + ' · L' + row.level +
      (row.floor > row.level ? ' → L' + row.floor + ' at handoff' : ''));
  }
  for (const lane of lanes) log(lane.status + ' · ' + lane.lane + (lane.evidence ? ' · ' + lane.evidence : ''));
  for (const reason of [...blocked, ...required]) log('  ' + reason);
  if (checks.length) log('Checks · ' + checks.join(', '));
  if (blocked.length || (!preview && required.length)) {
    publish('blocked');
    return finish('BLOCKED', 2);
  }
  const startHistory = () => {
    const run = new Run(process.cwd(), 'syncdash', {
      stage: opts.stage, tier: 'L' + level,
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
  if (!checks.length && !lanes.length) {
    publish('blocked');
    return finish('BLOCKED', 2, 'Specify a changed path or --module');
  }

  if (preview) return finish('PLAN', 0, 'Case discovery and toolchain checks deferred to execution');
  const history = startHistory();
  let preparing = true;
  const steps: Step[] = [];
  function check<T>(name: string, action: () => T) {
    const step: Step = { name, status: 'running' };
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
    }
  }

  try {
    const { inventory, host } = check('Inventory and toolchain', () => {
      const inventory = discover(checks, changes.files, matrix);
      const host = environment(!!inventory.rust.length || checks.some(c =>
        c === 'adapter' || c === 'bindings' || c === 'format' || c.startsWith('lint:')));
      return { inventory, host };
    });
    Object.assign(report, { inventory, host });
    log(inventory.count + ' cases · ' + inventory.rust.length + ' Rust targets · ' +
      inventory.node.length + ' Node files · ' + host.host);

    const cache = opts.task && inventory.count ? receipt(opts.task,
      { head, base, inputs, policy, inventory, checks, host, paths: changes.paths, flags: opts.flags }) : undefined;
    const prior = cache?.read(inventory.count);
    log(prior ? 'Reusing matching task evidence' : 'Running selected checks');
    preparing = false;
    const prepared = steps.length;
    if (prior) steps.push({ name: 'Task receipt', status: 'reused' });
    const result = prior ?? execute(checks, inventory, undefined, check);
    if (checks.includes('adapter') !== (result.adapterPassed > 0)) throw new Error('Missing or unexpected adapter evidence');
    if (result.passed !== inventory.count) throw new Error('Incomplete verification');
    if (!unchanged(changes, readChanges(opts), opts.staged)) {
      history.finish('stale', { steps, exitCode: 2 });
      publish('stale');
      return finish('BLOCKED', 2, 'Inputs changed during verification. Replan before handoff.');
    }
    Object.assign(report, { ...result, reused: !!prior });
    if (result.adapterPassed) log(result.adapterPassed + ' Builder adapter tests passed');
    if (result.passed || !result.adapterPassed) log(result.passed + ' passed · ' + result.bindings + ' generated types checked' +
      (checks.includes('full') ? ' · ' + result.ignored + ' opt-in cases ignored' : ''));
    if (!prior) cache?.store(result);
    const partial = unverified.length > 0 || pending > level;
    const outcome = partial ? 'partial' : prior ? 'reused' : steps.length > prepared ? 'passed' : 'skipped';
    for (const lane of lanes) {
      const name = /^[a-z][a-z0-9-]{0,63}$/.test(lane.lane) ? lane.lane : 'Separate verification';
      steps.push({ name, status: lane.status === 'PASS' ? 'reused'
        : lane.status === 'UNVERIFIED' ? 'pending' : 'skipped' });
    }
    const { passed, bindings, ignored, adapterPassed } = result;
    history.finish(outcome, { steps, exitCode: unverified.length ? 2 : 0,
      results: prior ? { reusedCases: passed + adapterPassed }
        : { passed, bindings, ignored, ...(adapterPassed ? { adapterPassed } : {}) } });
    publish(outcome);
    if (unverified.length) return finish('UNVERIFIED', 2, unverified.join(', '));
    if (opts.stage === 'iterate') return finish('PASS', 0, 'Preliminary only, handoff floor L' + pending);
    return finish('PASS');
  } catch (error) {
    const code = preparing ? 2 : 1;
    history.finish(preparing ? 'blocked' : 'failed', { steps, exitCode: code });
    publish(preparing ? 'blocked' : 'failed');
    finish(preparing ? 'BLOCKED' : 'FAIL', code, error instanceof Error ? error.message : String(error));
  }
}

try {
  main();
} catch (error) {
  finish('BLOCKED', 2, error instanceof Error ? error.message : String(error));
}
