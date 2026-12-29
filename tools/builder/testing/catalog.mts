// Native selectors are derived from the public suite IDs. Only the existing
// selection and runner modules decide how to validate or execute them.
import { lstatSync, readFileSync, readdirSync } from 'node:fs';
import { isDeepStrictEqual } from 'node:util';

const modules = 'tools/testing/modules';
const idPattern = /^[a-z][a-z0-9_-]*$/;
const json = (file: string) => JSON.parse(readFileSync(file, 'utf8'));

export function selector(id: string) {
  if (typeof id !== 'string' || !idPattern.test(id)) throw new Error('Invalid check ID');
  const [kind, ...parts] = id.split('-');
  if (!parts.length) return kind;
  if (kind === 'core' || kind === 'desktop') return kind + ':' + parts.join('::') + '::';
  return kind + ':' + parts.join('-');
}

function suite(id: string) {
  const path = modules + '/' + id + '/suite.json';
  if (!idPattern.test(id) || !lstatSync(modules + '/' + id).isDirectory() || !lstatSync(path).isFile()) {
    throw new Error('Invalid suite directory ' + id);
  }
  const data = json(path);
  if (data.version !== 1 || data.id !== id || !Array.isArray(data.checks)
      || new Set(data.checks).size !== data.checks.length || !Array.isArray(data.paths)) {
    throw new Error('Invalid suite ' + id);
  }
  const paths = data.paths.map((pattern: string) => {
    const path = pattern.endsWith('/**') ? pattern.slice(0, -2) : pattern;
    if (/[?*:\x00-\x1f]/.test(path) || pattern.endsWith('/')) throw new Error('Invalid suite path ' + pattern);
    return path;
  });
  return { paths, floor: data.tier, own: data.checks.map(selector), also: data.also,
    ...(data.execution === undefined ? {} : { execution: data.execution }),
    ...(data.separate === undefined ? {} : { separate: data.separate }) };
}

export function compilePolicy() {
  const policy = json('tools/testing/policy.json');
  const owners = readdirSync(modules).sort();
  if (!owners.length || 'rules' in policy) throw new Error('Expected rules in module directories');
  return { ...policy, rules: Object.fromEntries(owners.map(id => [id, suite(id)])) };
}

export function compileParameters() {
  const { version, targets, defaultTarget } = json('tools/builder/config/targets.json');
  const installTiers: Record<string, string[]> = { macos: [], windows: [] };
  const hosts = new Set<string>();
  const ids = new Set<string>();
  if (version !== 1 || !Array.isArray(targets) || !targets.length) throw new Error('Invalid build targets');
  for (const { id, platforms, installTier = false } of targets) {
    if (typeof installTier !== 'boolean' || (installTier && !['dist', 'max', 'release'].includes(id))) {
      throw new Error('Invalid install tier ' + id);
    }
    if (!idPattern.test(id) || ids.has(id) || !Array.isArray(platforms) || !platforms.length ||
        new Set(platforms).size !== platforms.length) throw new Error('Invalid target ' + id);
    ids.add(id);
    for (const host of platforms) {
      if (!['macos', 'windows'].includes(host)) throw new Error('Unsupported build host ' + host);
      if (installTier) installTiers[host].push(id);
      if (defaultTarget[host] === id) hosts.add(host);
    }
  }
  if (hosts.size !== 2 || Object.keys(defaultTarget).length !== hosts.size) {
    throw new Error('Missing or unsupported default target');
  }
  return { version, project: 'syncdash', defaultTarget, installTiers, test: json('tools/testing/parameters.json') };
}

export function assertCurrent(file: string, expected: unknown) {
  if (!isDeepStrictEqual(json(file), expected)) {
    throw new Error('Stale ' + file + '. Run node --experimental-strip-types tools/builder/generate.mts');
  }
}
