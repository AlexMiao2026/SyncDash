import { suites } from './suites.mts';
import { spawnSync } from 'node:child_process';
import { executeNode, resolveNode, type NodeGroup } from './node.mts';
import { executeRust, parseRustSelector, resolveRust, rustTargets, type RustGroup } from './rust.mts';
import { directSelector, sideChecks, type Matrix } from './selection.mts';

export type Run = (program: string, args: string[]) => string;

export const run: Run = (program, args) => {
  const child = spawnSync(program, args, {
    encoding: 'utf8', maxBuffer: 32 * 1024 * 1024,
    env: { ...process.env, NO_COLOR: '1', FORCE_COLOR: undefined, CARGO_NET_OFFLINE: 'true' },
  });
  if (child.error) throw child.error;
  if (child.status !== 0) {
    const detail = [child.stdout, child.stderr].join('\n').trim().slice(-5000);
    throw new Error(program + ' exited ' + (child.signal ?? child.status) + '\n' + detail);
  }
  return child.stdout;
};

function nodeCheck(check: string) {
  return check.startsWith('ui:') || check.startsWith('audit:');
}

function rustCheck(check: string) {
  return !sideChecks.includes(check) && !nodeCheck(check);
}

export function discover(checks: string[], files: string[], matrix: Matrix, invoke: Run = run) {
  const full = checks.includes('full');
  const nodes = full ? files.map(directSelector).filter((s): s is string => !!s) : checks.filter(nodeCheck);
  const node = resolveNode(nodes);
  // Resolve every prefix even during full regression. Broad matches must never hide stale filters.
  const selectors = checks.filter(rustCheck);
  if (full) {
    const rules = Object.values(matrix.rules).flatMap(rule => [...rule.own, ...rule.also]);
    const additions = [...matrix.additive_checks, ...Object.values(matrix.flags)].flatMap(v => v.add ?? []);
    selectors.push(...[...rules, ...additions].filter(rustCheck));
  }
  const rust = resolveRust(full ? [...selectors, ...rustTargets] : selectors, invoke);
  if (full) {
    const routes = selectors.map(parseRustSelector);
    for (const group of rust) {
      const prefixes = routes.filter(route => route.target === group.target);
      const missing = group.names.find(name => !prefixes.some(route => name.startsWith(route.prefix)));
      if (missing) throw new Error('No module selects ' + group.target + ' ' + missing);
    }
  }
  const count = [...rust, ...node].reduce((n, g) => n + g.names.length, 0);
  if (full && (!node.length || !rust.length)) throw new Error('Incomplete full suite inventory');
  return { node, rust, count };
}

type Inventory = ReturnType<typeof discover>;

function runSuite(script: 'test:all' | 'gen:types:check' | 'typecheck', invoke: Run) {
  return suites[script].map(([, program, ...args]) => invoke(program, args)).join('\n');
}

export function bindingCount(output: string) {
  const result = /^done: (\d+) generated types are current\.\r?$/m.exec(output);
  if (!result || !Number(result[1])) throw new Error('Missing generated binding evidence');
  return Number(result[1]);
}

function compareNames(groups: (NodeGroup | RustGroup)[], actual: string[], label: string) {
  const names = groups.flatMap(g => g.names).sort();
  actual.sort();
  if (names.length !== actual.length || names.some((name, i) => name !== actual[i])) {
    const first = names.find(name => !actual.includes(name));
    throw new Error(label + ' inventory mismatch, expected ' + names.length +
      ', received ' + actual.length + (first ? ', missing ' + first : ''));
  }
}

// The package suite runs unfiltered. Reconcile its output with discovery rather than executing
// the same cases again. Node 22 can emit TAP when stdout is a pipe and newer versions use spec.
export function verifyFull(output: string, inventory: Inventory) {
  const bindings = bindingCount(output);
  const report = output.slice(output.indexOf('generated types are current.'));
  const rust: string[] = [];
  const node: string[] = [];
  for (const line of report.split(/\r?\n/)) {
    const ok = /^test (\S+)(?: - should panic)? \.\.\. ok$/.exec(line);
    if (ok) rust.push(ok[1]);
    const spec = /^✔ (.+?) \([\d.,]+(?:ms|s)\)$/.exec(line);
    const tap = /^ok \d+ - (.+)$/.exec(line);
    if (spec || tap) node.push((spec ?? tap)![1]);
    if (/^(?:#|ℹ) (?:skipped|cancelled|todo|fail) [1-9]/.test(line)) {
      throw new Error('Unexpected Node test outcome ' + line);
    }
  }
  compareNames(inventory.rust, rust, 'Rust');
  compareNames(inventory.node, node, 'Node');
  const ignored = [...report.matchAll(/^test result: ok\. \d+ passed; 0 failed; (\d+) ignored;/gm)]
    .reduce((n, match) => n + Number(match[1]), 0);
  return { passed: node.length + rust.length, bindings, ignored };
}

type Check = <T>(name: string, action: () => T) => T;

export function execute(checks: string[], inventory: Inventory, invoke: Run = run,
  check: Check = (_, action) => action()) {
  let adapterPassed = 0;
  for (const s of checks) {
    if (s === 'adapter') adapterPassed = check(s, () => {
      const output = process.platform === 'win32'
        ? invoke('cmd.exe', ['/d', '/c', 'builder.bat', 'verify'])
        : invoke('./builder.command', ['verify']);
      const totals = [...output.matchAll(/^test result: ok\. (\d+) passed; 0 failed;/gm)];
      const count = totals.reduce((n, item) => n + Number(item[1]), 0);
      if (!Number.isSafeInteger(count) || count < 1) {
        throw new Error('Builder verification reported no passing adapter tests');
      }
      return count;
    });
    if (s === 'format') check(s, () => invoke('cargo', ['fmt', '--all', '--', '--check']));
    if (s === 'lint:core' || s === 'lint:desktop') {
      const crate = s === 'lint:core' ? 'syncdash' : 'syncdash-desktop';
      check(s, () => invoke('cargo', ['clippy', '--locked', '-p', crate, '--all-targets', '--no-deps', '--', '-D', 'warnings']));
    }
  }
  if (checks.includes('typecheck')) check('typecheck', () => runSuite('typecheck', invoke));
  if (checks.includes('full')) {
    return { ...check('full', () => verifyFull(runSuite('test:all', invoke), inventory)), adapterPassed };
  }
  const bindings = checks.includes('bindings') ? check('bindings', () => bindingCount(runSuite('gen:types:check', invoke))) : 0;
  let passed = 0;
  if (inventory.rust.length) passed += check('Rust tests', () => executeRust(inventory.rust, invoke));
  if (inventory.node.length) passed += check('Node tests', () => executeNode(inventory.node, invoke));
  return { passed, bindings, ignored: 0, adapterPassed };
}
