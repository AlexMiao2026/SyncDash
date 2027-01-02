import { assertCurrent, compileParameters, compilePolicy } from './catalog.mts';
import { parseArgs } from 'node:util';
import type { readChanges } from './changes.mts';
import { parseMatrix, policyFile, replayExamples, select, type Matrix } from './selection.mts';

export const help = [
  'npm run test:plan -- [options]     Preview selected checks and missing requirements',
  'npm run test:changed -- [options]  Run the selected local checks',
  '  --mode quick|standard|direct   --reason debug|toolchain|offline|other (optional)',
  '  --path FILE (repeatable)   --node edit|commit|push|release',
  '  --stage classify|iterate|handoff|publish|milestone (default handoff)',
  '  --base REF (default HEAD)   --staged (implied by publish)',
  '  --module OWNER (repeatable, restricts only iteration)   --level 0|1|2|3',
  '  --flag boundary|wire|platform|presentation|resource|high-risk|milestone (repeatable)',
  '  --reviewed   --tooling-only REASON   --allow-full',
  '  --verified LANE=REFERENCE   --omit LANE=REASON (repeatable)',
  '  --task ID (opt in to matching local evidence reuse)   --json',
].join('\n');

export function options(args: string[]) {
  const { values } = parseArgs({ args, options: {
    stage: { type: 'string', default: 'handoff' }, base: { type: 'string', default: 'HEAD' },
    node: { type: 'string', default: 'edit' }, path: { type: 'string', multiple: true },
    staged: { type: 'boolean' }, level: { type: 'string', default: '0' },
    module: { type: 'string', multiple: true }, flag: { type: 'string', multiple: true },
    reviewed: { type: 'boolean' }, 'tooling-only': { type: 'string' }, 'allow-full': { type: 'boolean' },
    verified: { type: 'string', multiple: true }, omit: { type: 'string', multiple: true },
    mode: { type: 'string' }, reason: { type: 'string' },
    json: { type: 'boolean' }, task: { type: 'string' },
  } });
  if (values.mode !== undefined && !['quick', 'standard', 'direct'].includes(values.mode)) {
    throw new Error('Invalid execution mode');
  }
  if (!/^[0-3]$/.test(values.level)) throw new Error('Expected --level 0 through 3');
  if (!['edit', 'commit', 'push', 'release'].includes(values.node)) throw new Error('Unknown checkpoint node');
  if (values.node === 'release') {
    if (!['handoff', 'milestone'].includes(values.stage)) throw new Error('Release requires a milestone');
    values.stage = 'milestone';
  }
  if (values.path && (values.staged || values.stage === 'publish' || values.base !== 'HEAD')) {
    throw new Error('Choose named paths or a Git scope');
  }
  if (values.task !== undefined && !/^[\w.-]{1,64}$/.test(values.task)) throw new Error('Invalid task ID');
  return {
    ...values, stage: values.stage, staged: !!values.staged || values.stage === 'publish',
    level: Number(values.level), flags: values.flag ?? [], modules: values.module ?? [],
  };
}

export type Options = ReturnType<typeof options>;
export type Changes = ReturnType<typeof readChanges>;

// Everything a plan leaves open besides its checks, in the vocabulary of the public summary.
export interface Obligation {
  id: string;
  kind: 'host' | 'manual' | 'review' | 'unmapped' | 'deferred';
  reason: string;
  paths?: string[];
  covers?: string[];
}

export const noScope = 'Specify a changed path or --module';

function decisions(entries: string[] = []) {
  const results = new Map<string, string>();
  for (const entry of entries) {
    const index = entry.indexOf('=');
    const lane = entry.slice(0, index);
    const reason = entry.slice(index + 1).trim();
    if (index < 1 || !reason || results.has(lane)) throw new Error('Expected one LANE=REASON per check');
    results.set(lane, reason);
  }
  return results;
}

export function checkpoint(matrix: Matrix, changes: Changes, opts: Options) {
  const policyChanged = changes.paths.some(path => path === policyFile ||
    path === 'tools/testing/policy.json' || path.startsWith('tools/testing/modules/'));
  if (changes.paths.some(path => path.startsWith('tools/builder/config/') ||
      ['tools/builder/parameters.json', 'tools/testing/parameters.json'].includes(path))) {
    assertCurrent('tools/builder/parameters.json', compileParameters());
  }
  if (policyChanged) {
    assertCurrent(policyFile, compilePolicy());
    replayExamples(matrix);
    if (changes.previousMatrix) replayExamples(matrix, parseMatrix(changes.previousMatrix).examples);
  }
  const local = evaluate(matrix, changes, opts, policyChanged);
  const handoff = opts.stage === 'iterate' && local.rows.length
    ? evaluate(matrix, changes, { ...opts, stage: 'handoff' }, policyChanged) : undefined;
  const { required, duties: _, consumers, ...plan } = local;
  const unverified: string[] = [];
  const verified = decisions(opts.verified);
  const omitted = decisions(opts.omit);
  const mandatory = new Set(opts.flags.flatMap(flag => matrix.flags[flag].separate ?? []));
  for (const lane of [...verified.keys(), ...omitted.keys()]) {
    if (!(handoff ?? plan).separate.includes(lane) || (verified.has(lane) && omitted.has(lane))) {
      throw new Error('Unknown or conflicting check decision ' + lane);
    }
    if (mandatory.has(lane) && omitted.has(lane)) throw new Error('Required check cannot be omitted ' + lane);
  }
  const decide = (lane: string) => ({
    lane, status: verified.has(lane) ? 'PASS' : omitted.has(lane) ? 'NOT REQUESTED' : 'UNVERIFIED',
    evidence: verified.get(lane) ?? omitted.get(lane),
  });
  const lanes = plan.separate.map(decide);
  unverified.push(...lanes.filter(item => item.status === 'UNVERIFIED').map(item => item.lane));
  const { rows, duties, separate } = handoff ?? local;
  // Intent alone selects nothing. The run refuses it, so it must not look like an empty change.
  const unscoped = plan.rows.length > 0 && !plan.checks.length && !lanes.length;
  if (unscoped) duties.push({ id: 'scope', kind: 'manual', reason: noScope });
  const obligations = { rows, duties, unscoped, consumers, lanes: separate.map(decide) };
  // Only the declared local checks qualify. Consumers, risk overlays and pending work stay queued.
  const quick = plan.level === 1 && plan.pending === 1 && plan.rows.length > 0 &&
    !plan.blocked.length && !required.length && !lanes.length && !opts.flags.length &&
    plan.rows.every(row => {
      const rule = matrix.rules[row.owner];
      const preference = rule?.execution ?? matrix.nodeExecution?.[row.owner];
      const local = rule?.own ?? [row.owner];
      return preference?.preferredMode === 'quick' && row.checks.length > 0 &&
        row.checks.every(check => local.includes(check) && /^(ui|audit):/.test(check));
    });
  const execution = decision(quick ? 'quick' : 'standard', opts);
  if (!handoff) return { ...plan, required, pendingHandoff: undefined, lanes, unverified, execution, obligations };
  const pendingHandoff = {
    level: handoff.level,
    paths: handoff.rows.filter(row => row.path && !plan.rows.some(local =>
      local.path === row.path && local.owner === row.owner)).map(({ path, owner }) => ({ path, owner })),
    checks: handoff.checks.filter(check => !plan.checks.includes(check)),
    blocked: handoff.blocked,
    required: handoff.required,
    impact: handoff.impact,
    lanes: handoff.separate.filter(lane => !verified.has(lane) && !omitted.has(lane)),
  };
  return { ...plan, required, pending: handoff.level, pendingHandoff, lanes, unverified, execution, obligations };
}

function evaluate(matrix: Matrix, changes: Changes, opts: Options, policyChanged: boolean) {
  const plan = select(matrix, { ...changes, ...opts });
  const required: string[] = [];
  const duties: Obligation[] = plan.rows.filter(row => row.owner === 'unmapped').map(({ path }) =>
    ({ id: 'unmapped:' + path, kind: 'unmapped', reason: 'No module owns this path', paths: [path] }));
  // A confirmation clears the gate. It stays visible because no check of this run replaces it.
  function confirm(duty: Obligation, flag?: string) {
    if (!flag) required.push(duty.reason);
    duties.push(flag ? { ...duty, kind: 'manual', reason: 'Confirmed by the caller with ' + flag } : duty);
  }
  if (opts.staged && changes.dirty) {
    const reason = 'Worktree differs from the index';
    plan.blocked.push(reason);
    duties.push({ id: 'index-drift', kind: 'deferred', reason });
  }
  if (opts.stage !== 'iterate') {
    if (plan.checks.includes('review') || policyChanged) {
      confirm({ id: 'review', kind: 'review', reason: 'Confirm the diff and any policy changes with --reviewed' },
        opts.reviewed ? '--reviewed' : undefined);
    }
    const affected = opts.modules.some(key => !matrix.requires_impact_review.includes(key) && matrix.rules[key].floor > 0);
    if (plan.impact.length && !affected && plan.level < 3) {
      confirm({ id: 'impact', kind: 'manual', covers: plan.impact,
        reason: 'Declare affected --module, --tooling-only REASON or --level 3 for ' + plan.impact.join(', ') },
        opts['tooling-only']?.trim() ? '--tooling-only' : undefined);
    }
  }
  if (plan.level === 3 && !opts['allow-full']) {
    confirm({ id: 'full-authorization', kind: 'manual', reason: 'Full suite requires --allow-full' });
  }
  return { ...plan, required, duties };
}

export function decision(preferredMode: 'quick' | 'standard', opts: Options) {
  const reason = opts.reason && ['debug', 'toolchain', 'offline'].includes(opts.reason) ? opts.reason : 'other';
  return { preferredMode, executionMode: opts.mode ?? preferredMode, ...(opts.reason ? { reason } : {}) };
}
