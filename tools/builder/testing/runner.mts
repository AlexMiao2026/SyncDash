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

type Check = <T>(name: string, action: () => T) => T;

export function execute(checks: string[], inventory: Inventory, invoke: Run,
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
    return { ...check('full', () => verifyFull(inventory, invoke)), adapterPassed };
  }
  const bindings = checks.includes('bindings') ? check('bindings', () => bindingCount(runSuite('gen:types:check', invoke))) : 0;
  let passed = 0;
  if (inventory.rust.length) passed += check('Rust tests', () => executeRust(inventory.rust, invoke));
  if (inventory.node.length) passed += check('Node tests', () => executeNode(inventory.node, invoke));
  return { passed, bindings, ignored: 0, adapterPassed };
}
