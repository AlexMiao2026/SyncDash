import { readChanges } from './changes.mts';
import { checkpoint, help, options } from './checkpoint.mts';
import { digest, environment, receipt, unchanged } from './evidence.mts';
import { discover, execute } from './runner.mts';
import { levels, readMatrix } from './selection.mts';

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
  if (!['plan', 'changed'].includes(mode)) throw new Error(help);
  const opts = options(args);
  const preview = mode === 'plan' || opts.stage === 'classify';
  const changes = readChanges(opts);
  const matrix = readMatrix();
  const plan = checkpoint(matrix, changes, opts);
  const { head, base, digest: inputs } = changes;
  const policy = digest(matrix);
  const { checks, level, pending, rows, blocked, required, unverified, lanes } = plan;
  Object.assign(report, { head, base, inputs, policy, stage: opts.stage, staged: opts.staged,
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
  if (blocked.length || (!preview && required.length)) return finish('BLOCKED', 2);
  if (!rows.length) return finish('NO CHANGES', 0, 'No tests requested');
  if (!checks.length && !lanes.length) return finish('BLOCKED', 2, 'Specify a changed path or --module');

  const inventory = discover(checks, changes.files, matrix);
  const host = environment(!!inventory.rust.length || checks.some(c =>
    c === 'bindings' || c === 'format' || c.startsWith('lint:')));
  Object.assign(report, { inventory, host });
  log(inventory.count + ' cases · ' + inventory.rust.length + ' Rust targets · ' +
    inventory.node.length + ' Node files · ' + host.host);
  if (preview) return finish('PLAN', 0, 'No test bodies executed');

  const cache = opts.task && inventory.count ? receipt(opts.task,
    { head, base, inputs, policy, inventory, checks, host, paths: changes.paths, flags: opts.flags }) : undefined;
  const prior = cache?.read(inventory.count);
  log(prior ? 'Reusing matching task evidence' : 'Running selected checks');
  try {
    const result = prior ?? execute(checks, inventory);
    if (result.passed !== inventory.count) throw new Error('Incomplete verification');
    if (!unchanged(changes, readChanges(opts), opts.staged)) {
      return finish('BLOCKED', 2, 'Inputs changed during verification. Replan before handoff.');
    }
    Object.assign(report, { ...result, reused: !!prior });
    log(result.passed + ' passed · ' + result.bindings + ' generated types checked' +
      (checks.includes('full') ? ' · ' + result.ignored + ' opt-in cases ignored' : ''));
    if (!prior) cache?.store(result);
    if (unverified.length) return finish('UNVERIFIED', 2, unverified.join(', '));
    if (opts.stage === 'iterate') return finish('PASS', 0, 'Preliminary only, handoff floor L' + pending);
    return finish('PASS');
  } catch (error) {
    finish('FAIL', 1, error instanceof Error ? error.message : String(error));
  }
}

try {
  main();
} catch (error) {
  finish('BLOCKED', 2, error instanceof Error ? error.message : String(error));
}
