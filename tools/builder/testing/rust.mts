import { unmeasured, type Measure } from './evidence.mts';

// Use compiled libtest names. Paths can differ and Cargo can succeed with zero matched cases.
type Run = (program: string, args: string[]) => string;
export interface RustGroup {
  target: string;
  names: string[];
}

const targets = new Map([
  ['core', ['-p', 'syncdash', '--lib']],
  ['cli', ['-p', 'syncdash', '--bin', 'syncdash']],
  ['desktop', ['-p', 'syncdash-desktop', '--bin', 'syncdash-desktop']],
  ...['apply_ops', 'pack_roundtrip', 'version_restore'].map((name): [string, string[]] =>
    [`integration:${name}`, ['-p', 'syncdash', '--test', name]]),
]);
export const rustTargets = [...targets.keys()];
const testName = /^[A-Za-z_]\w*(?:::[A-Za-z_]\w*)*$/;

export function parseRustSelector(selector: string): { target: string; prefix: string } {
  if (typeof selector !== 'string') throw new Error('Expected a Rust selector string');
  const split = selector.indexOf(selector.startsWith('integration:') ? '#' : ':');
  const target = split < 0 ? selector : selector.slice(0, split);
  const prefix = split < 0 ? '' : selector.slice(split + 1);
  if (!targets.has(target) || (split >= 0 && (target === 'cli' || !testName.test(prefix.replace(/::$/, ''))))) {
    throw new Error(`Invalid Rust selector ${selector}`);
  }
  return { target, prefix };
}

function libtest(target: string, args: string[], run: Run): string[] {
  const flags = targets.get(target);
  if (!flags) throw new Error(`Unknown Rust target ${target}`);
  const output = run('cargo', ['test', '--locked', ...flags, '--', '--color', 'never', '--format', 'pretty', ...args]);
  return output.split(/\r?\n/).filter(Boolean);
}

function inventory(target: string, ignored: boolean, run: Run): Set<string> {
  const lines = libtest(target, ignored ? ['--list', '--ignored'] : ['--list'], run);
  const summary = /^(\d+) tests?, 0 benchmarks?$/.exec(lines.pop() ?? '');
  const names = new Set<string>();
  for (const line of lines) {
    const name = line.slice(0, -': test'.length);
    if (!line.endsWith(': test') || !testName.test(name) || names.has(name)) {
      throw new Error(`Invalid or duplicate test in ${target} inventory`);
    }
    names.add(name);
  }
  if (!summary || Number(summary[1]) !== names.size) throw new Error(`Incomplete ${target} inventory`);
  return names;
}

export function resolveRust(selectors: readonly string[], run: Run, measure: Measure = unmeasured): RustGroup[] {
  if (!Array.isArray(selectors)) throw new Error('Expected an array of Rust selectors');
  const requests = new Map<string, Set<string>>();
  for (const selector of selectors) {
    const { target, prefix } = parseRustSelector(selector);
    const prefixes = requests.get(target) ?? new Set<string>();
    prefixes.add(prefix);
    requests.set(target, prefixes);
  }

  return Array.from(requests, ([target, prefixes]) => {
    const list = (ignored: boolean) => measure(target.replace(':', '_') + (ignored ? 'IgnoredList' : 'List'),
      () => inventory(target, ignored, run));
    const runnable = list(false);
    for (const name of list(true)) {
      if (!runnable.delete(name)) throw new Error(`Inconsistent ignored inventory for ${target}`);
    }
    const selected = new Set<string>();
    for (const prefix of prefixes) {
      const matches = [...runnable].filter((name) => name.startsWith(prefix));
      if (!matches.length) throw new Error(`No runnable tests in ${target} matching "${prefix}"`);
      for (const name of matches) selected.add(name);
    }
    return { target, names: [...selected].sort() };
  });
}

// Leave room for Cargo and the test binary path under Windows' command-line limit.
const maxNameChars = 16_000;
function* batches(names: string[]): Generator<string[]> {
  let start = 0;
  let chars = 0;
  for (const [index, name] of names.entries()) {
    if (index - start === 128 || chars + name.length + 1 > maxNameChars) {
      yield names.slice(start, index);
      start = index;
      chars = 0;
    }
    chars += name.length + 1;
  }
  yield names.slice(start);
}

function verifyBatch(target: string, names: string[], lines: string[]): void {
  const running = /^running (\d+) tests?$/.exec(lines.shift() ?? '');
  const summary = /^test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out; finished in [\d.]+s$/.exec(lines.pop() ?? '');
  const missing = new Set(names);
  for (const line of lines) {
    const passed = /^test (\S+)(?: - should panic)? \.\.\. ok$/.exec(line);
    if (!passed || !missing.delete(passed[1])) {
      throw new Error(`Skipped or unexpected test in ${target}: ${line}`);
    }
  }
  if (missing.size || Number(running?.[1]) !== names.length || Number(summary?.[1]) !== names.length) {
    throw new Error(`Incomplete Rust results for ${target}: verified ${names.length - missing.size} of ${names.length}`);
  }
}

type Around = <T>(target: string, action: () => T) => T;

export function executeRust(groups: readonly RustGroup[], run: Run, around: Around = (_, action) => action()): number {
  const seen = new Set<string>();
  for (const { target, names } of groups) {
    if (!targets.has(target) || seen.has(target) || !Array.isArray(names) || !names.length
      || new Set(names).size !== names.length) throw new Error(`Invalid Rust test group for ${target}`);
    seen.add(target);
    for (const name of names) {
      if (typeof name !== 'string' || !testName.test(name) || name.length >= maxNameChars) {
        throw new Error(`Invalid Rust test name for ${target}`);
      }
    }
  }
  let passed = 0;
  for (const { target, names } of groups) around(target, () => {
    for (const batch of batches(names)) {
      verifyBatch(target, batch, libtest(target, ['--exact', ...batch], run));
      passed += batch.length;
    }
  });
  return passed;
}

// Cargo reports source paths relative to each package, including the desktop package.
const workspaceTargets = new Map([
  ['unittests Dev/src/lib.rs', 'core'],
  ['unittests Dev/src/main.rs', 'cli'],
  ['unittests src/main.rs', 'desktop'],
  ...rustTargets.filter(target => target.startsWith('integration:')).map((target): [string, string] =>
    ['tests/' + target.slice('integration:'.length) + '.rs', target]),
]);

export function verifyWorkspace(groups: RustGroup[], output: string) {
  const remaining = new Map(groups.map(group => [group.target, new Set(group.names)]));
  let target: string | undefined;
  let expected: Set<string> | undefined;
  let passed = 0;
  let ignored = 0;
  let successes = 0;
  let skips = 0;
  for (const line of output.split(/\r?\n/)) {
    const marker = /^\s*Running (.+?) \(.+\)$/.exec(line);
    const docs = /^\s*Doc-tests \S+$/.test(line);
    if (marker || docs) {
      if (expected) throw new Error('Missing Rust summary for ' + target);
      target = docs ? 'doctests' : workspaceTargets.get(marker![1].replaceAll('\\', '/'));
      expected = docs ? new Set<string>() : target ? remaining.get(target) : undefined;
      if (!target || !expected) throw new Error('Unexpected Rust target ' + line);
      remaining.delete(target);
      successes = skips = 0;
      continue;
    }
    const result = /^test (\S+)(?: - should panic)? \.\.\. (ok|ignored(?:, .*)?)$/.exec(line);
    if (result && expected) {
      if (result[2] === 'ok') {
        if (!expected.delete(result[1])) throw new Error('Unexpected Rust case in ' + target + ': ' + line);
        successes++;
      } else skips++;
      continue;
    }
    if (line.startsWith('test result:')) {
      const summary = /^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored; 0 measured; 0 filtered out;/.exec(line);
      if (!summary || !expected || expected.size || successes !== Number(summary[1]) || skips !== Number(summary[2])) {
        throw new Error('Incomplete Rust results for ' + target);
      }
      passed += successes;
      ignored += skips;
      expected = undefined;
    } else if (line.startsWith('test ')) throw new Error('Unexpected Rust result ' + line);
  }
  if (expected || remaining.size) throw new Error('Incomplete Rust workspace results');
  return { passed, ignored };
}
