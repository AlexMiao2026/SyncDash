import { createHash, randomUUID } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { existsSync, lstatSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { hostname, release } from 'node:os';
import { join } from 'node:path';
import type { Changes } from './checkpoint.mts';
import type { Run, execute } from './runner.mts';

export function digest(value: unknown) {
  return createHash('sha256').update(JSON.stringify(value)).digest('hex');
}

// Names come only from fixed operations and validated Rust targets. Keep raw command data private.
export function preparation() {
  const results: Record<string, number> = {};
  function measure<T>(name: string, action: () => T): T {
    const start = performance.now();
    try {
      return action();
    } finally {
      const count = name + 'Calls';
      const elapsed = name + 'Ms';
      results[count] = (results[count] ?? 0) + 1;
      results[elapsed] = (results[elapsed] ?? 0) + Math.round(performance.now() - start);
    }
  }
  return { results, measure };
}

export type Measure = ReturnType<typeof preparation>['measure'];
export const unmeasured: Measure = (_, action) => action();

export function environment(rust: boolean, run: Run, measure: Measure = unmeasured) {
  return {
    host: process.platform + '-' + process.arch, os: release(), node: process.version,
    npm: process.env.npm_config_user_agent?.split(' ')[0],
    cargo: rust ? measure('cargoVersion', () => run('cargo', ['--version']).trim()) : undefined,
    rustc: rust ? measure('rustcVersion', () => run('rustc', ['--version']).trim()) : undefined,
    target: process.env.CARGO_BUILD_TARGET ?? 'native', features: 'default',
  };
}

export function unchanged(before: Changes, after: Changes, staged: boolean) {
  return before.head === after.head && before.base === after.base && before.digest === after.digest &&
    digest([before.paths, before.exports]) === digest([after.paths, after.exports]) && !(staged && after.dirty);
}

// Reuse is explicit and bounded to the same task, checkout and local toolchain. Persist only a
// fingerprint, source run ID and verified totals. Paths, command output and user-supplied reasons stay in memory.
export function receipt(task: string, inputs: unknown) {
  const dir = join(execFileSync('git', ['rev-parse', '--absolute-git-dir'], { encoding: 'utf8' }).trim(),
    'syncdash-tests');
  if (!existsSync(dir)) mkdirSync(dir, { mode: 0o700 });
  if (!lstatSync(dir).isDirectory()) throw new Error('Invalid evidence directory');
  const path = join(dir, digest(task) + '.json');
  const settings = Object.entries(process.env).filter(([k]) =>
    /^(CARGO|RUST|NODE_|CC$|CXX$|PATH$|SDKROOT$|DEVELOPER_DIR$|LANG$|LC_|TZ$)/.test(k)).sort();
  const dependencies = 'node_modules/.package-lock.json';
  const key = digest([inputs, hostname(), process.cwd(), process.umask(), settings,
    existsSync(dependencies) ? readFileSync(dependencies, 'utf8') : null]);
  return {
    read(count: number) {
      if (!existsSync(path) || !lstatSync(path).isFile()) return;
      const record = JSON.parse(readFileSync(path, 'utf8'));
      if (typeof record.runId !== 'string' || !/^run-[a-f0-9]{32}$/.test(record.runId)) return;
      const age = Date.now() - record.at;
      if (record.key !== key || !(age >= 0 && age < 8 * 3600_000) || record.result?.passed !== count) return;
      const { passed, bindings, ignored, adapterPassed } = record.result;
      if ([passed, bindings, ignored, adapterPassed].every(v => Number.isSafeInteger(v) && v >= 0)) {
        return { passed, bindings, ignored, adapterPassed, reusedFrom: record.runId as string };
      }
    },
    store(result: ReturnType<typeof execute>, runId: string) {
      const temp = join(dir, randomUUID());
      writeFileSync(temp, JSON.stringify({ key, runId, result, at: Date.now() }), { flag: 'wx', mode: 0o600 });
      renameSync(temp, path);
    },
  };
}
