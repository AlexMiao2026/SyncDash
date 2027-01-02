import { readFileSync } from 'node:fs';
import { parseRustSelector } from './rust.mts';

export const policyFile = 'tools/builder/testing/matrix.json';
export const stages = ['classify', 'iterate', 'handoff', 'publish', 'milestone'];
export const levels = ['review', 'module', 'integration', 'regression'];
export const sideChecks = ['adapter', 'bindings', 'typecheck', 'review', 'format', 'lint:core', 'lint:desktop', 'full'];

interface Requirement {
  floor: number;
  separate?: string[];
}
export interface Preference {
  preferredMode?: 'quick' | 'standard';
  expectedDurationMs?: number;
}
interface Rule extends Requirement {
  execution?: Preference;
  paths: string[];
  own: string[];
  iterate?: Record<string, string[]>;
  also: string[];
}
interface Overlay extends Requirement {
  add?: string[];
}
interface Example {
  files: string[];
  stage: string;
  flags?: string[];
  level?: number;
  pending?: number;
  require?: string[];
  exclude?: string[];
  separate?: string[];
  blocked?: string;
}
export interface Matrix {
  schema: number;
  requires_impact_review: string[];
  rules: Record<string, Rule>;
  nodeExecution?: Record<string, Preference>;
  nodeGroups?: Record<string, string[]>;
  additive_checks: (Overlay & { paths: string[] })[];
  flags: Record<string, Overlay>;
  // Separate checks that need another host, or a person. Revisions before this key have none.
  lanes?: Record<string, 'host' | 'manual'>;
  examples: Example[];
}

export function directSelector(path: string) {
  const ui = /^Script\/tests\/([\w-]+)\.test\.mts$/.exec(path);
  if (ui) return 'ui:' + ui[1];
  const audit = /^Script\/audits\/([\w-]+)\.audit\.mts$/.exec(path);
  if (audit) return 'audit:' + audit[1];
}

function matches(path: string, pattern: string) {
  return pattern.endsWith('/') ? path.startsWith(pattern) : path === pattern;
}

export function owner(matrix: Matrix, path: string) {
  const self = directSelector(path);
  if (self) return self;
  let found = '';
  let length = 0;
  for (const [key, rule] of Object.entries(matrix.rules)) {
    for (const pattern of rule.paths) {
      if (matches(path, pattern) && pattern.length > length) {
        length = pattern.length;
        found = key;
      }
    }
  }
  return found;
}

function strings(values: unknown, label: string): asserts values is string[] {
  if (!Array.isArray(values) || values.some(v => typeof v !== 'string' || !v)) {
    throw new Error('Invalid matrix list ' + label);
  }
}

function validatePreference(value: Preference) {
  const duration = value?.expectedDurationMs;
  if (!value || typeof value !== 'object' || Array.isArray(value) ||
      Object.keys(value).some(key => !['preferredMode', 'expectedDurationMs'].includes(key)) ||
      (value.preferredMode !== undefined && !['quick', 'standard'].includes(value.preferredMode)) ||
      (duration !== undefined && (!Number.isSafeInteger(duration) || duration < 0))) {
    throw new Error('Invalid execution preference');
  }
}

export function parseMatrix(raw: unknown): Matrix {
  const matrix = raw as Matrix;
  if (matrix?.schema !== 1 || !Array.isArray(matrix.examples) || !matrix.examples.length ||
      !Array.isArray(matrix.additive_checks)) throw new Error('Invalid testing matrix');
  if (matrix.nodeExecution !== undefined) {
    if (!matrix.nodeExecution || typeof matrix.nodeExecution !== 'object' || Array.isArray(matrix.nodeExecution)) {
      throw new Error('Invalid Node execution preferences');
    }
    for (const [name, value] of Object.entries(matrix.nodeExecution)) {
      if (!/^(ui|audit):[\w-]+$/.test(name)) throw new Error('Invalid Node selector ' + name);
      validatePreference(value);
    }
  }
  for (const [name, members] of Object.entries(matrix.nodeGroups ?? {})) {
    strings(members, name);
    if (!members.length || [name, ...members].some(s => !/^ui:[\w-]+$/.test(s)) ||
        members.some(s => Object.hasOwn(matrix.nodeGroups!, s)) || new Set(members).size !== members.length) {
      throw new Error('Invalid Node group ' + name);
    }
  }
  for (const [lane, kind] of Object.entries(matrix.lanes ?? {})) {
    if (!['host', 'manual'].includes(kind)) throw new Error('Invalid lane ' + lane);
  }
  const paths = new Set<string>();
  for (const [key, rule] of Object.entries(matrix.rules)) {
    if (!/^[a-z][\w-]*$/.test(key)) throw new Error('Invalid owner ' + key);
    if (rule.execution !== undefined) validatePreference(rule.execution);
    strings(rule.own, key);
    strings(rule.also, key);
    if (!rule.own.length) throw new Error('Empty owner ' + key);
    for (const [path, subset] of Object.entries(rule.iterate ?? {})) {
      strings(subset, path);
      if (rule.floor !== 1 || !path.endsWith('.ts') || owner(matrix, path) !== key ||
          !subset.length || new Set(subset).size !== subset.length ||
          subset.some(check => !rule.own.includes(check) || !check.startsWith('ui:'))) {
        throw new Error('Invalid iteration subset ' + path);
      }
    }
    for (const pattern of rule.paths) {
      if (paths.has(pattern)) throw new Error('Ambiguous path ' + pattern);
      paths.add(pattern);
    }
  }
  strings(matrix.requires_impact_review, 'impact');
  if (matrix.requires_impact_review.some(k => !Object.hasOwn(matrix.rules, k))) {
    throw new Error('Unknown impact owner');
  }
  for (const rule of [...Object.values(matrix.rules), ...matrix.additive_checks, ...Object.values(matrix.flags)]) {
    if (![0, 1, 2, 3].includes(rule.floor)) throw new Error('Invalid risk floor');
    if ('paths' in rule) {
      strings(rule.paths, 'paths');
      if (!rule.paths.length || rule.paths.some(p => /(^\/|\\|(^|\/)\.\.?(\/|$)|\/\/)/.test(p))) {
        throw new Error('Invalid path pattern');
      }
    }
    if (rule.separate !== undefined) strings(rule.separate, 'separate');
    for (const lane of rule.separate ?? []) {
      if (matrix.lanes && !Object.hasOwn(matrix.lanes, lane)) throw new Error('Undeclared lane ' + lane);
    }
    const checks = 'own' in rule ? [...rule.own, ...rule.also] : rule.add ?? [];
    strings(checks, 'checks');
    for (const s of checks) {
      if (['typecheck', 'review', 'bindings', 'adapter'].includes(s) || /^(ui|audit):[\w-]+$/.test(s)) continue;
      parseRustSelector(s);
    }
  }
  return matrix;
}

export function readMatrix() {
  return parseMatrix(JSON.parse(readFileSync(policyFile, 'utf8')));
}

// A module that uses what changed, named only from the rules that selected a check.
export interface Consumer {
  module: string;
  kind: 'owner' | 'imports' | 'contract';
}

// Modules whose own checks include this one. A direct Node selector is its own module.
// A side check such as typecheck belongs to no module.
function modulesOf(matrix: Matrix, check: string) {
  if (sideChecks.includes(check)) return [];
  const found = Object.entries(matrix.rules).filter(([, rule]) => rule.own.includes(check)).map(([key]) => key);
  return found.length || !/^(ui|audit):/.test(check) ? found : [check];
}

export interface Selection {
  paths: string[];
  deleted?: string[];
  packageOwners?: string[];
  exports?: string[];
  stage: string;
  flags?: string[];
  modules?: string[];
  level?: number;
}

export function select(matrix: Matrix, input: Selection) {
  const { paths, stage, flags = [], modules = [], level = 0 } = input;
  if (!stages.includes(stage) || !Number.isInteger(level) || level < 0 || level > 3) {
    throw new Error('Invalid checkpoint or intensity');
  }
  const intent = flags.map(flag => {
    if (!Object.hasOwn(matrix.flags, flag)) throw new Error('Unknown flag ' + flag);
    return matrix.flags[flag];
  });
  const preliminary = stage === 'iterate';
  const minimum = Math.max(level, stage === 'milestone' ? 3 : 0, ...intent.map(v => v.floor));
  const checks = new Set<string>();
  const blocked: string[] = [];
  const separate = new Set<string>();
  const impact = new Set<string>();
  const rows: {path: string, owner: string, floor: number, level: number, checks: string[]}[] = [];
  const consumers = new Map<string, Map<string, Consumer>>();
  function uses(check: string, found: Consumer) {
    const known = consumers.get(check) ?? new Map<string, Consumer>();
    known.set(found.module + '\0' + found.kind, found);
    consumers.set(check, known);
  }
  let highest = level;
  let pending = minimum;

  function add(path: string, key: string, rule: Rule) {
    const overlays = [...intent, ...matrix.additive_checks.filter(v => v.paths.some(p => matches(path, p)))];
    if (input.exports?.includes(path)) overlays.push({ floor: 2, add: ['bindings', 'typecheck'] });
    const floor = Math.max(minimum, rule.floor, ...overlays.map(v => v.floor));
    const selected = preliminary ? Math.max(level, Math.min(1, rule.floor)) : floor;
    highest = Math.max(highest, selected);
    pending = Math.max(pending, floor);
    const isolated = preliminary && paths.length === 1 && !modules.length && !level &&
      !overlays.length && !input.deleted?.length;
    const local = new Set(isolated && rule.iterate?.[path] ? rule.iterate[path] : rule.own);
    // A module request changes nothing, so nobody uses a change.
    const real = !!path && key !== 'unmapped' && key !== 'requested';
    if (real) for (const s of local) uses(s, { module: key, kind: 'owner' });
    // A path that needs its generated bindings checked is a wire contract for everyone who uses it.
    const kind = overlays.some(v => !intent.includes(v) && v.add?.includes('bindings')) ? 'contract' : 'imports';
    const consume = (checks: string[]) => {
      if (path) for (const s of checks) for (const module of modulesOf(matrix, s)) uses(s, { module, kind });
    };
    if (selected >= 2) {
      for (const s of rule.also) local.add(s);
      consume(rule.also);
    }
    if (!preliminary || selected >= 2) {
      for (const v of overlays) for (const s of v.add ?? []) local.add(s);
      // Path overlays name the other modules that use this file. Change intent names none.
      for (const v of overlays) if (!intent.includes(v)) consume(v.add ?? []);
      if (path.endsWith('.rs') && !path.startsWith('tools/builder/')) {
        local.add('format');
        local.add(path.startsWith('Dev/src-tauri/') ? 'lint:desktop' : 'lint:core');
      }
      if (/^Dev\/typescript\/.*\.tsx?$/.test(path)) local.add('typecheck');
      if (path.endsWith('.tsx')) local.add('audit:frontend-contracts');
      // A forgotten dist refresh has no dist diff of its own.
      if (stage === 'publish' && (path.startsWith('Dev/typescript/') ||
          ['index.html', 'progress.html', 'package.json', 'package-lock.json'].includes(path))) {
        local.add('audit:frontend-dist');
      }
      if (matrix.requires_impact_review.includes(key)) impact.add(key);
      for (const v of [rule, ...overlays]) for (const lane of v.separate ?? []) separate.add(lane);
    }
    for (const s of local) {
      for (const member of matrix.nodeGroups?.[s] ?? []) {
        local.add(member);
        for (const found of consumers.get(s)?.values() ?? []) uses(member, found);
      }
      checks.add(s);
    }
    rows.push({ path, owner: key, floor, level: selected, checks: [...local] });
  }

  for (const key of new Set(modules)) {
    if (!Object.hasOwn(matrix.rules, key)) throw new Error('Unknown module ' + key);
    add('', key, matrix.rules[key]);
  }
  for (const path of paths) {
    if (path === 'package.json' && input.packageOwners?.length) {
      for (const key of input.packageOwners) {
        if (!preliminary || !modules.length || modules.includes(key)) add(path, key, matrix.rules[key]);
      }
      continue;
    }
    const key = owner(matrix, path);
    if (preliminary && modules.length && !modules.includes(key)) continue;
    const self = directSelector(path);
    const removed = input.deleted?.includes(path);
    if (!key) blocked.push('unmapped ' + path);
    if (removed && (self || /(^|\/)tests(\/|\.rs$)/.test(path))) checks.add('review');
    if (key && !self) add(path, key, matrix.rules[key]);
    else add(path, key || 'unmapped', {
      paths: [path], floor: self && !removed ? 1 : 0,
      own: self && !removed ? [self] : ['review'], also: [],
    });
  }
  if (!rows.length && (minimum || intent.length)) {
    add('', 'requested', { paths: [], floor: minimum, own: [], also: [] });
  }
  if (highest === 3) {
    for (const s of checks) {
      if (sideChecks.includes(s) && s !== 'bindings') continue;
      checks.delete(s);
      for (const found of consumers.get(s)?.values() ?? []) uses('full', found);
    }
    checks.add('full');
  }
  const named = [...checks].filter(s => consumers.has(s)).map(s => [s, [...consumers.get(s)!.values()]
    .sort((a, b) => a.module.localeCompare(b.module) || a.kind.localeCompare(b.kind))] as const);
  return { rows, level: highest, pending, blocked, impact: [...impact],
    separate: [...separate].sort(), checks: [...checks].sort(), consumers: Object.fromEntries(named) };
}

// The example counts describe a particular host and revision. The obligations survive new tests.
export function replayExamples(matrix: Matrix, examples = matrix.examples) {
  for (const e of examples) {
    const r = select(matrix, { paths: e.files, stage: e.stage, flags: e.flags });
    // A previous checkpoint can gain an explicitly documented higher floor.
    // Its required checks, exclusions and additional evidence still apply.
    const raised = examples !== matrix.examples && e.level !== undefined && r.level > e.level
      && matrix.examples.some(current => current.stage === e.stage && current.level === r.level
        && JSON.stringify(current.files) === JSON.stringify(e.files)
        && JSON.stringify(current.flags) === JSON.stringify(e.flags));
    if ((e.level !== undefined && e.level !== r.level && !raised) ||
        (e.pending !== undefined && e.pending !== r.pending) ||
        (e.blocked ? !r.blocked.some(b => b.startsWith(e.blocked + ' ')) : r.blocked.length) ||
        e.require?.some(s => !r.checks.includes(s)) || e.exclude?.some(s => r.checks.includes(s)) ||
        e.separate?.some(s => !r.separate.includes(s))) {
      throw new Error('Selection contract changed for ' + e.files.join(', '));
    }
  }
}
