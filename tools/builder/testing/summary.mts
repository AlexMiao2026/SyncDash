// Describe a native plan to Builder and report what became of each selected check.
//
//   plan --json --> selection ---------------------------+
//   run --> BUILDER_TEST_SELECTION (before execution) ---+--> Builder compares step IDs
//       --> receipt outcomes, or BUILDER_TEST_OUTCOMES --+
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { isAbsolute } from 'node:path';
import type { Changes, checkpoint, Obligation, Options } from './checkpoint.mts';
import { NativeFailure } from './diagnostics.mts';
import { digest } from './evidence.mts';
import { ordered } from './runner.mts';
import { parseRustSelector } from './rust.mts';
import { sideChecks, type Consumer, type Matrix } from './selection.mts';

const maxReceipt = 8192;
const maxReport = 262_144;
const maxConsumers = 512;

interface Step {
  id: string;
  kind: string;
  host: 'any';
  target: string;
  filters: string[];
  needs: string[];
  covers: string[];
  reasons: string[];
  consumers?: Consumer[];
}
export interface Summary {
  version: 1;
  project: 'syncdash';
  root: '.';
  source: { kind: string; paths: string[]; base: string | null; head: string };
  selector: string;
  steps: Step[];
  pending: Obligation[];
}
export interface Outcome {
  id: string;
  state: string;
  from?: string;
}
type Plan = ReturnType<typeof checkpoint>;
type Rows = Plan['rows'];

// Builder's label rule: printable, not blank, at most 1,024 characters.
function isLabel(text: string) {
  return !!text.trim() && [...text].length <= 1024 && !/\p{Cc}/u.test(text);
}

// Both hosts must agree, so checkout line endings cannot take part.
function identity(matrix: Matrix) {
  const hash = createHash('sha256').update(digest(matrix));
  const files = readdirSync(new URL('.', import.meta.url)).filter(name => /^\w.*\.mts$/.test(name)).sort();
  for (const file of [...files, '../test.py']) {
    const text = readFileSync(new URL(file, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
    hash.update(JSON.stringify([file, text]));
  }
  return hash.digest('hex');
}

function ownersOf(check: string, rows: Rows) {
  return rows.filter(row => !['unmapped', 'requested'].includes(row.owner) &&
    (check === 'full' || row.checks.includes(check)));
}

function describe(check: string, plan: Plan, stage: string): Step {
  const [kind, ...rest] = check.split(':');
  const rust = !sideChecks.includes(check) && !['ui', 'audit'].includes(kind)
    ? parseRustSelector(check) : undefined;
  const rows = ownersOf(check, plan.rows);
  const reasons = rows.map(row => row.owner + ': ' + stage + ' L' + row.level);
  const consumers = plan.obligations.consumers[check] ?? [];
  if (consumers.some(c => !isLabel(c.module))) throw new Error('Invalid consumer module for ' + check);
  // Builder accepts 512. A longer list would have to drop someone, so it stays with covers and reasons.
  return {
    id: check, kind, host: 'any', target: rust?.target ?? rest.join(':'),
    filters: rust?.prefix ? [rust.prefix] : [], needs: [],
    covers: [...new Set(rows.map(row => row.owner))],
    reasons: reasons.length ? [...new Set(reasons)] : [stage + ' L' + plan.level],
    ...(consumers.length && consumers.length <= maxConsumers ? { consumers } : {}),
  };
}

function source(changes: Changes, opts: Options): Summary['source'] {
  const kind = opts.path ? 'paths' : opts.staged ? 'staged' : opts.base !== 'HEAD' ? 'base'
    : opts.modules.length ? 'module' : 'worktree';
  return { kind, paths: changes.paths, base: kind === 'base' ? changes.base : null, head: changes.head };
}

export function summarize(matrix: Matrix, plan: Plan, changes: Changes, opts: Options): Summary {
  const { obligations, pendingHandoff: gap } = plan;
  const pending: Obligation[] = [];
  const defer = (id: string, reason: string) => {
    const covers = [...new Set(ownersOf(id, obligations.rows).map(row => row.owner))];
    pending.push({ id, kind: 'deferred', reason, ...(covers.length ? { covers } : {}) });
  };
  const selected = ordered(plan.checks);
  // The run stops at these gates before it starts a check.
  const held = plan.blocked.length > 0 || plan.required.length > 0;
  if (held) for (const check of selected) defer(check, 'Not started while the checkpoint is blocked');
  if (gap) {
    for (const check of ordered(gap.checks)) defer(check, 'Deferred to handoff');
    for (const { path, owner } of gap.paths) {
      if (owner !== 'unmapped') pending.push({ id: 'path:' + owner + ':' + path, kind: 'deferred',
        reason: 'Outside this iteration', paths: [path], covers: [owner] });
    }
    pending.push({ id: 'handoff', kind: 'deferred', reason: 'Preliminary iteration. Handoff requires L' + gap.level });
  }
  pending.push(...obligations.duties);
  for (const { lane, status } of obligations.lanes) {
    const kind = matrix.lanes?.[lane];
    if (!kind) throw new Error('Undeclared lane ' + lane);
    // Someone else's evidence never counts as a result of this run.
    if (status === 'PASS') pending.push({ id: lane, kind: 'manual', reason: 'Confirmed by the caller with --verified' });
    else pending.push({ id: lane, kind, reason: status === 'UNVERIFIED'
      ? 'Requires separate verification' : 'Excluded by the caller with --omit' });
  }
  return {
    version: 1, project: 'syncdash', root: '.', source: source(changes, opts), selector: identity(matrix),
    steps: held ? [] : selected.map(check => describe(check, plan, opts.stage)), pending,
  };
}

// A run that cannot say what it will attempt must not start.
export function record(path: string, summary: Summary) {
  const data = Buffer.from(JSON.stringify(summary));
  try {
    if (!isAbsolute(path)) throw new Error('expected an absolute path');
    if (data.length > maxReport) throw new Error(data.length + ' bytes exceed ' + maxReport);
    writeFileSync(path, data, { flag: 'wx' });
  } catch (error) {
    throw new Error('Cannot record the test selection: ' + (error instanceof Error ? error.message : error));
  }
}

// Checks that share one native command share its state. Anything never started stays skipped.
export function tracker(steps: readonly { id: string }[]) {
  const outcomes = new Map<string, Outcome>(steps.map(({ id }) => [id, { id, state: 'skipped' }]));
  const mark = (ids: Iterable<string>, state: string, from?: string) => {
    for (const id of ids) outcomes.set(id, { id, state, ...(from ? { from } : {}) });
  };
  return {
    track<T>(ids: string[], action: () => T): T {
      try {
        const result = action();
        mark(ids, 'passed');
        return result;
      } catch (error) {
        mark(ids, error instanceof NativeFailure && error.cancelled ? 'cancelled' : 'failed');
        throw error;
      }
    },
    settle: (state: string, from?: string) => mark([...outcomes.keys()], state, from),
    report: () => [...outcomes.values()],
  };
}

// Keep the receipt even when its outcomes cannot be stored. Builder then reports them as missing.
export function withOutcomes(result: object, outcomes: Outcome[], path?: string) {
  const inline = JSON.stringify({ ...result, outcomes });
  if (Buffer.byteLength(inline) <= maxReceipt) return inline;
  const data = Buffer.from(JSON.stringify(outcomes));
  try {
    if (!path || !isAbsolute(path)) throw new Error('BUILDER_TEST_OUTCOMES is not an absolute path');
    if (data.length > maxReport) throw new Error(data.length + ' bytes exceed ' + maxReport);
    writeFileSync(path, data, { flag: 'wx' });
  } catch (error) {
    console.error('Cannot report step outcomes:', error instanceof Error ? error.message : error);
    return JSON.stringify(result);
  }
  const sha256 = createHash('sha256').update(data).digest('hex');
  return JSON.stringify({ ...result, outcomesRef: { sha256, bytes: data.length } });
}
