import { unmeasured, type Measure } from './evidence.mts';
import { suites } from './suites.mts';
import { executeNode, resolveNode, verifyNode } from './node.mts';
import { executeRust, parseRustSelector, resolveRust, rustTargets, verifyWorkspace } from './rust.mts';
import { directSelector, sideChecks, type Matrix } from './selection.mts';

export type Run = (program: string, args: string[], capture?: 'ordered') => string;

function nodeCheck(check: string) {
  return check.startsWith('ui:') || check.startsWith('audit:');
}

function rustCheck(check: string) {
  return !sideChecks.includes(check) && !nodeCheck(check);
}

interface Phase {
  name: string;
  checks: string[];
}

// The only source of execution order. Phase names are the history steps. A review is never executed.
export function schedule(checks: string[]): Phase[] {
  const each = (...names: string[]) => checks.filter(check => names.includes(check))
    .map(check => ({ name: check, checks: [check] }));
  const together = (name: string, members: string[]) => members.length ? [{ name, checks: members }] : [];
  const first = [...each('adapter', 'format', 'lint:core', 'lint:desktop'), ...each('typecheck')];
  if (checks.includes('full')) return [...first, ...each('full')];
  return [...first, ...each('bindings'), ...together('Rust tests', checks.filter(rustCheck)),
    ...together('Node tests', checks.filter(nodeCheck))];
}

export function ordered(checks: string[]) {
  return schedule(checks).flatMap(phase => phase.checks);
}

export function discover(checks: string[], files: string[], matrix: Matrix, invoke: Run, measure: Measure = unmeasured) {
  const full = checks.includes('full');
  const nodes = full ? files.map(directSelector).filter((s): s is string => !!s) : checks.filter(nodeCheck);
  const node = nodes.length ? measure('nodeParsing', () => resolveNode(nodes)) : [];
  // Resolve every prefix even during full regression. Broad matches must never hide stale filters.
  const selectors = checks.filter(rustCheck);
  if (full) {
    const rules = Object.values(matrix.rules).flatMap(rule => [...rule.own, ...rule.also]);
    const additions = [...matrix.additive_checks, ...Object.values(matrix.flags)].flatMap(v => v.add ?? []);
    selectors.push(...[...rules, ...additions].filter(rustCheck));
  }
  const rust = resolveRust(full ? [...selectors, ...rustTargets] : selectors, invoke, measure);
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

function runSuite(script: 'gen:types:check' | 'typecheck', invoke: Run) {
  return suites[script].map(([, program, ...args]) => invoke(program, args)).join('\n');
}

export function bindingCount(output: string) {
  const result = /^done: (\d+) generated types are current\.\r?$/m.exec(output);
  if (!result || !Number(result[1])) throw new Error('Missing generated binding evidence');
  return Number(result[1]);
}

export function verifyFull(inventory: Inventory, invoke: Run) {
  const reports: string[] = [];
  let bindings = 0;
  let rust;
  for (const [, program, ...args] of suites['test:all']) {
    if (program === 'cargo') {
      rust = verifyWorkspace(inventory.rust, invoke(program, args, 'ordered'));
    } else if (args.includes('--test')) {
      const reporter = '--test-reporter=' + new URL('./node.mts', import.meta.url).href;
      reports.push(invoke(program, [reporter, ...args]));
    } else {
      bindings = bindingCount(invoke(program, args));
    }
  }
  if (!rust || !bindings) throw new Error('Incomplete full suite output');
  const node = verifyNode(inventory.node, reports.join('\n'));
  return { passed: node + rust.passed, bindings, ignored: rust.ignored };
}

function verifyAdapter(invoke: Run) {
  const output = process.platform === 'win32'
    ? invoke('cmd.exe', ['/d', '/c', 'builder.bat', 'verify'])
    : invoke('./builder.command', ['verify']);
  const totals = [...output.matchAll(/^test result: ok\. (\d+) passed; 0 failed;/gm)];
  const count = totals.reduce((n, item) => n + Number(item[1]), 0);
  if (!Number.isSafeInteger(count) || count < 1) {
    throw new Error('Builder verification reported no passing adapter tests');
  }
  return count;
}

type Check = <T>(name: string, action: () => T) => T;
// Wraps one native command with the selected checks that it decides.
export type Track = <T>(checks: string[], action: () => T) => T;

export function execute(checks: string[], inventory: Inventory, invoke: Run,
  check: Check = (_, action) => action(), track: Track = (_, action) => action()) {
  const verify: Check = (name, action) => check(name, () => track([name], action));
  const result = { passed: 0, bindings: 0, ignored: 0, adapterPassed: 0 };
  for (const { name, checks: members } of schedule(checks)) {
    switch (name) {
      case 'adapter':
        result.adapterPassed = verify(name, () => verifyAdapter(invoke));
        break;
      case 'format':
        verify(name, () => invoke('cargo', ['fmt', '--all', '--', '--check']));
        break;
      case 'lint:core': case 'lint:desktop': {
        const crate = name === 'lint:core' ? 'syncdash' : 'syncdash-desktop';
        verify(name, () => invoke('cargo', ['clippy', '--locked', '-p', crate, '--all-targets', '--no-deps', '--', '-D', 'warnings']));
        break;
      }
      case 'typecheck':
        verify(name, () => runSuite(name, invoke));
        break;
      case 'full':
        Object.assign(result, verify(name, () => verifyFull(inventory, invoke)));
        break;
      case 'bindings':
        result.bindings = verify(name, () => bindingCount(runSuite('gen:types:check', invoke)));
        break;
      case 'Rust tests':
        result.passed += check(name, () => executeRust(inventory.rust, invoke, (target, action) =>
          track(members.filter(selector => parseRustSelector(selector).target === target), action)));
        break;
      case 'Node tests':
        result.passed += check(name, () => executeNode(inventory.node, invoke, track));
        break;
      default: throw new Error('No command for ' + name);
    }
  }
  return result;
}
