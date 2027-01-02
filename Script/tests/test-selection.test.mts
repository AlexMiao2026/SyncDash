import assert from 'node:assert/strict';
import test from 'node:test';

import { checkpoint, options, type Changes } from '../../tools/builder/testing/checkpoint.mts';
import { directSelector, owner, parseMatrix, policyFile, readMatrix, replayExamples, select } from '../../tools/builder/testing/selection.mts';
import { summarize } from '../../tools/builder/testing/summary.mts';
import { selector } from '../../tools/builder/testing/catalog.mts';
import { readdirSync, readFileSync } from 'node:fs';

const matrix = readMatrix();
const logs = 'Dev/typescript/core/domain/runs/logs.ts';
const scope = 'Dev/typescript/core/domain/compare/runScope.ts';
const binding = 'Dev/src/application/run/archive/binding.rs';
const changes: Changes = {
  base: 'base', head: 'head', digest: 'digest', paths: [], files: [], tracked: [], exportSources: [],
  dirty: false, packageOwners: [], exports: [], deleted: [], previousMatrix: null,
};

test('a mixed change preserves each independent floor and deduplicates checks', () => {
  const plan = select(matrix, { paths: [logs, scope], stage: 'handoff' });
  assert.deepEqual(plan.rows.map(row => row.level), [1, 2]);
  assert.ok(plan.checks.includes('ui:log-parsing'));
  assert.ok(plan.checks.includes('ui:execution-safety'));
  assert.ok(!plan.checks.includes('core:run::history::'));
  assert.equal(plan.checks.filter(c => c === 'typecheck').length, 1);
});

test('only iteration can narrow the working set and it keeps the pending floor visible', () => {
  const input = { paths: [logs, scope, binding], modules: ['run-scope'] };
  const preview = select(matrix, { ...input, stage: 'iterate' });
  assert.equal(preview.level, 1);
  assert.equal(preview.pending, 2);
  assert.ok(!preview.checks.includes('ui:log-parsing'));
  const result = select(matrix, { ...input, stage: 'handoff' });
  assert.equal(result.level, 3);
  assert.deepEqual(result.checks, ['format', 'full', 'lint:core', 'typecheck']);
});

test('unmapped paths remain blocked alongside known changes and removed exports', () => {
  const unknown = 'unknown/new.rs';
  const plan = select(matrix, {
    paths: [unknown, logs], stage: 'handoff', deleted: [unknown], exports: [unknown],
  });
  assert.deepEqual(plan.blocked, ['unmapped ' + unknown]);
  assert.ok(plan.checks.includes('ui:log-parsing'));
  assert.ok(plan.checks.includes('bindings'));
  assert.equal(plan.level, 2);
});

test('deleted tests require explicit review and cannot be selected from disk', () => {
  const paths = ['Script/tests/deleted-case.test.mts'];
  const plan = checkpoint(matrix, { ...changes, paths, deleted: paths }, options([]));
  assert.deepEqual(plan.checks, ['review']);
  assert.equal(plan.required.length, 1);
});

test('staging drift, shared impact and full-suite authorization are independent gates', () => {
  const paths = ['package.json'];
  const plan = checkpoint(matrix, { ...changes, paths, dirty: true }, options(['--stage', 'publish']));
  assert.equal(plan.blocked.length, 1);
  assert.equal(plan.required.length, 1);
  const ok = checkpoint(matrix, { ...changes, paths }, options(['--tooling-only', 'test command']));
  assert.deepEqual(ok.required, []);
  const full = checkpoint(matrix, changes, options(['--stage', 'milestone']));
  assert.deepEqual(full.checks, ['full']);
  assert.ok(full.required[0].includes('--allow-full'));
});

test('optional and required host checks keep explicit, nonconflicting decisions', () => {
  const input = { ...changes, paths: ['Dev/src/base/fs/vfs/sftp/resume.rs'] };
  const result = checkpoint(matrix, input, options(['--omit', 'live-sftp=offline replay']));
  assert.deepEqual(result.unverified, ['loopback-ssh']);
  assert.throws(() => checkpoint(matrix, input, options(['--flag', 'platform', '--omit', 'native-host=skip'])));
  const required = checkpoint(matrix, { ...changes, paths: [logs] },
    options(['--flag', 'platform', '--verified', 'native-host=local smoke']));
  assert.deepEqual(required.unverified, []);
  assert.equal(required.lanes[0].status, 'PASS');
});

test('invalid selectors, ambiguous ownership and unrecognized input cannot weaken the plan', () => {
  for (const args of [['--level', '4'], ['--stage', 'deploy'], ['--flag', 'typo'], ['--module', '__proto__']]) {
    assert.throws(() => checkpoint(matrix, changes, options(args)));
  }
  const bad = structuredClone(matrix);
  bad.rules.jobs.own.push('core:--ignored');
  assert.throws(() => parseMatrix(bad));
  const duplicate = structuredClone(matrix);
  duplicate.rules.jobs.paths.push(logs);
  assert.throws(() => parseMatrix(duplicate), /Ambiguous path/);
});

test('changing the matrix cannot silently remove an approved acceptance example', () => {
  const next = structuredClone(matrix);
  next.examples = next.examples.filter(e => !e.files.includes(binding));
  next.additive_checks = next.additive_checks.filter(o => !o.paths.includes(binding));
  replayExamples(next);
  assert.throws(() => checkpoint(next, { ...changes, paths: [policyFile], previousMatrix: matrix },
    options(['--reviewed'])), /Selection contract changed/);
});

test('verification scripts use testing policy while other package changes retain bindings', () => {
  const input = { paths: ['package.json'], stage: 'handoff', packageOwners: ['testing'] };
  const plan = select(matrix, input);
  assert.ok(plan.checks.includes('audit:testing-policy'));
  assert.ok(!plan.checks.includes('bindings'));
  assert.ok(select(matrix, { ...input, packageOwners: [] }).checks.includes('bindings'));
  const combined = select(matrix, { ...input, packageOwners: ['testing', 'frontend-delivery'] });
  assert.deepEqual(combined.separate, ['delivery']);
  assert.ok(combined.checks.includes('audit:testing-policy'));
  assert.ok(!combined.checks.includes('bindings'));
  assert.ok(select(matrix, { ...input, flags: ['wire'] }).checks.includes('bindings'));
});

test('native build recipes keep adapter verification even during full regression', () => {
  for (const path of ['tools/builder/src/windows.rs', 'tools/builder/cleanup.toml', 'builder.command', 'builder.bat']) {
    for (const level of [1, 3]) {
      const result = select(matrix, { stage: 'handoff', paths: [path], level });
      assert.equal(result.level, level);
      assert.ok(result.checks.includes('adapter'), path);
      assert.ok(result.separate.includes('delivery'), path);
    }
  }
});

test('frontend publication checks the generated webviews even when dist was forgotten', () => {
  for (const path of [logs, 'index.html', 'progress.html', 'package-lock.json']) {
    const delivery = select(matrix, { stage: 'publish', paths: [path] });
    assert.ok(delivery.checks.includes('audit:frontend-dist'), path);
  }
  assert.ok(!select(matrix, { stage: 'iterate', paths: [logs] }).checks.includes('audit:frontend-dist'));
});

test('workspace consumers retain all behavior groups and a changed child still selects itself', () => {
  const files = ['candidates', 'execution', 'filters', 'lookup'];
  const selectors = ['ui:compare-workspace', ...files.map(name => 'ui:compare-workspace-' + name)];
  for (const path of ['Script/tests/compare-workspace.test.mts', 'Script/tests/compareWorkspaceFixtures.mts', scope]) {
    const { checks } = select(matrix, { paths: [path], stage: 'handoff' });
    for (const selector of selectors) assert.ok(checks.includes(selector), path + ' requires ' + selector);
  }
  for (const name of files) {
    const paths = ['Script/tests/compare-workspace-' + name + '.test.mts'];
    assert.deepEqual(select(matrix, { paths, stage: 'iterate' }).checks, ['ui:compare-workspace-' + name]);
  }
  const invalid = structuredClone(matrix);
  invalid.nodeGroups = { 'ui:compare-workspace': ['ui:compare-workspace'] };
  assert.throws(() => parseMatrix(invalid), /Invalid Node group/);
});

test('Apply fixtures keep the integration floor and history still selects only the ledger', () => {
  const apply = select(matrix, { paths: ['tests/apply_ops/move_failures.rs'], stage: 'handoff' });
  assert.equal(apply.level, 2);
  assert.ok(apply.checks.includes('integration:apply_ops'));
  const history = select(matrix, { paths: ['Dev/src/application/run/history/migration.rs'], stage: 'handoff' });
  assert.ok(history.checks.includes('integration:apply_ops#ledger_'));
  assert.ok(!history.checks.includes('integration:apply_ops'));
  for (const [path, witness] of [
    ['Dev/typescript/core/application/operations/operationReview.ts', 'desktop:features::operations::authorization::'],
    ['Dev/typescript/core/domain/compare/plan.ts', 'core:pipeline::apply::tests::stale::'],
    ['tests/version_restore.rs', 'integration:version_restore'],
    ['Dev/src/base/fs/vfs/sftp/resume.rs', 'core:pipeline::apply::tests::stale::resume::'],
    ['tests/fixtures/recorded/windows-mirror.json', 'ui:recorded-privacy'],
  ]) {
    const { checks } = select(matrix, { paths: [logs, path], stage: 'handoff' });
    assert.ok(checks.includes(witness), path + ' requires ' + witness);
  }
});

test('suite changes require review and preserve the previous acceptance examples', () => {
  const paths = ['tools/testing/modules/testing/suite.json'];
  const plan = checkpoint(matrix, { ...changes, paths, previousMatrix: matrix }, options([]));
  assert.ok(plan.required.some(reason => reason.includes('--reviewed')));
  assert.ok(plan.checks.includes('audit:testing-policy'));
  assert.ok(plan.checks.includes('typecheck'));
});

test('Quick requires only declared checks and overrides never narrow a checkpoint', () => {
  const quick = 'Script/tests/byte-size-format.test.mts';
  const stage = (paths: string[], ...args: string[]) => checkpoint(matrix, { ...changes, paths }, options(args));
  assert.equal(stage([quick, 'Script/tests/test-node.test.mts']).execution.executionMode, 'quick');
  assert.equal(stage([], '--module', 'logs-ui').execution.executionMode, 'quick');
  assert.equal(stage([quick, logs]).execution.executionMode, 'standard');
  assert.equal(stage([quick, 'unknown/path']).execution.executionMode, 'standard');
  assert.equal(stage([quick], '--level', '2').execution.executionMode, 'standard');
  assert.equal(stage([quick], '--flag', 'platform').execution.executionMode, 'standard');
  assert.deepEqual(stage([quick], '--mode', 'direct', '--reason', 'private text').execution,
    { executionMode: 'direct', preferredMode: 'quick', reason: 'other' });
  const { execution, ...overridden } = stage([logs], '--mode=quick');
  assert.deepEqual(execution, { preferredMode: 'standard', executionMode: 'quick' });
  assert.deepEqual({ ...overridden, execution: stage([logs]).execution }, stage([logs]));
  assert.throws(() => options(['--mode=invalid']));
  for (const preference of [{ preferredMode: 'direct' }, { expectedDurationMs: -1 },
    { expectedDurationMs: true }, { bogus: 1 }, null]) {
    assert.throws(() => parseMatrix({ ...matrix, nodeExecution: { 'ui:a': preference } }));
  }
  const changed = structuredClone(matrix);
  changed.rules['logs-ui'].execution = { preferredMode: 'quick', expectedDurationMs: 2300 };
  assert.equal(checkpoint(parseMatrix(changed), changes, options(['--module', 'logs-ui'])).execution.executionMode, 'quick');
});

test('iteration reports unrestricted handoff obligations even at an equal level', () => {
  const pending = (paths: string[], args: string[] = [], extra: Partial<Changes> = {}) =>
    checkpoint(matrix, { ...changes, paths, ...extra }, options(['--stage', 'iterate', ...args])).pendingHandoff!;
  assert.deepEqual(pending([logs]).checks, ['typecheck']);
  const css = pending(['Dev/typescript/styles/results.css']);
  assert.deepEqual(css.lanes, ['visual']);
  assert.match(css.required.join(), /--reviewed/);
  const mixed = pending([scope, logs, binding, 'unknown/new.rs'], ['--module', 'run-scope']);
  assert.equal(mixed.level, 3);
  assert.deepEqual(mixed.paths.map(row => row.path), [logs, binding, 'unknown/new.rs']);
  assert.ok(mixed.checks.includes('full'));
  assert.match(mixed.required.join(), /--allow-full/);
  assert.deepEqual(mixed.blocked, ['unmapped unknown/new.rs']);
  const removed = ['Script/tests/gone.test.mts', 'Dev/src/application/run/history/migration.rs'];
  const impact = pending([...removed, 'package.json'], [], { deleted: removed, exports: [removed[1]] });
  assert.ok(impact.checks.includes('bindings') && impact.checks.includes('typecheck'));
  assert.match(impact.required.join(), /--reviewed/);
  assert.match(impact.required.join(), /--tooling-only/);
  assert.ok(impact.impact.includes('shared'));
  assert.equal(checkpoint(matrix, changes, options(['--stage', 'iterate'])).pendingHandoff, undefined);
});

test('exact consumer overlays leave neighbors alone and preserve generated contracts', () => {
  const plan = (...paths: string[]) => select(matrix, {
    paths: paths.map(path => 'Dev/typescript/' + path), stage: 'handoff',
  }).checks;
  const workspace = 'core/application/compare-workspace/';
  const checks = plan(workspace + 'compareWorkspaceModel.ts', workspace + 'compareWorkspaceExecution.ts',
    'core/infrastructure/preferences/compareWorkspacePreferences.ts');
  assert.equal(checks.filter(check => check === 'ui:run-scope').length, 1);
  assert.ok(checks.includes('ui:recorded-compare'));
  assert.ok(!plan(workspace + 'compareWorkspaceRepository.ts').includes('ui:run-scope'));
  for (const [file, check] of [['comparePlanRuleVectors', 'ui:compare-plan-rules'], ['rigorPresets', 'ui:job-fields']]) {
    const checks = plan('core/types/generated/' + file + '.ts');
    for (const item of [check, 'bindings', 'typecheck']) assert.ok(checks.includes(item), file + ' ' + item);
  }
  assert.ok(!plan('core/types/generated/Job.ts').includes('ui:job-fields'));
});

test('fixture applicability follows the backend without running an ignored case', () => {
  const e2e = 'Dev/src/application/run/e2e/';
  const plan = (path: string, ...args: string[]) => checkpoint(matrix,
    { ...changes, paths: [path] }, options(args));
  for (const path of ['openssh.rs', 'openssh/blocks.rs']) {
    const result = plan(e2e + path);
    assert.equal(result.level, 3);
    assert.deepEqual(result.unverified, ['live-sftp', 'loopback-ssh']);
    assert.match(result.required.join(), /--allow-full/);
  }
  const client = plan('Dev/src/base/fs/vfs/sftp/openssh.rs');
  assert.equal(client.level, 2);
  assert.ok(client.unverified.includes('native-host'));
  const lanes = e2e + 'lanes.rs';
  assert.deepEqual(plan(lanes).unverified, ['exfat-volume', 'live-ftp', 'live-ftps', 'live-sftp', 'live-smb']);
  assert.deepEqual(plan(e2e + 'unicode.rs').unverified, ['live-sftp']);
  for (const path of [lanes, e2e + 'unicode.rs']) assert.ok(plan(path).checks.includes('core:fs::vfs::conformance::'));
  assert.throws(() => plan(lanes, '--omit', 'live-ftp= '));
  assert.throws(() => plan(lanes, '--omit', 'live-ftp=offline', '--verified', 'live-ftp=fixture'));
  assert.throws(() => plan(lanes, '--flag', 'platform', '--omit', 'native-host=offline'));
  assert.deepEqual(plan(lanes, '--omit', 'exfat-volume=network-only').unverified,
    ['live-ftp', 'live-ftps', 'live-sftp', 'live-smb']);
});

test('only an isolated geometry edit may defer the other results checks', () => {
  const root = 'Dev/typescript/ui/features/compare-results/';
  const geometry = root + 'model/virtualGeometry.ts';
  const input = { stage: 'iterate', paths: [geometry] };
  const all = ['ui:display-path', 'ui:grouping', 'ui:recorded-compare', 'ui:virtual-geometry'];
  assert.deepEqual(select(matrix, input).checks, ['ui:virtual-geometry']);
  for (const extra of [{ level: 1 }, { flags: ['boundary'] }, { deleted: [geometry] },
    { paths: [geometry, root + 'hooks/useVirtualRows.ts'] },
    { paths: [geometry, root + 'hooks/useVirtualScopeFolders.ts'] }]) {
    assert.deepEqual(select(matrix, { ...input, ...extra }).checks, all);
  }
  assert.deepEqual(select(matrix, { ...input, paths: [geometry, logs] }).checks, [...all, 'ui:log-parsing'].sort());
  for (const stage of ['handoff', 'publish']) {
    const plan = select(matrix, { ...input, stage, flags: ['presentation', 'boundary'] });
    for (const check of [...all, 'ui:run-scope', 'ui:compare-workspace', 'audit:frontend-contracts', 'typecheck']) {
      assert.ok(plan.checks.includes(check), check);
    }
    assert.deepEqual(plan.separate, ['visual']);
    assert.equal(plan.checks.includes('audit:frontend-dist'), stage === 'publish');
  }
  const bad = structuredClone(matrix);
  bad.rules.results.iterate![geometry] = ['ui:log-parsing'];
  assert.throws(() => parseMatrix(bad), /Invalid iteration subset/);
});

// Builder's reader rules for one step's consumers.
function readable(step: { id: string, consumers?: { module: string, kind: string }[] }) {
  if (!step.consumers) return;
  const label = (text: string) => !!text.trim() && text.length <= 1024 && !/[\u0000-\u001f\u007f-\u009f]/.test(text);
  assert.ok(step.consumers.length > 0 && step.consumers.length <= 512, step.id);
  assert.equal(new Set(step.consumers.map(c => c.module + '\0' + c.kind)).size, step.consumers.length, step.id);
  for (const c of step.consumers) {
    assert.deepEqual(Object.keys(c).sort(), ['kind', 'module']);
    assert.ok(label(c.module) && label(c.kind), step.id);
  }
}

function published(paths: string[], args: string[], extra: Partial<Changes> = {}) {
  const input = { ...changes, paths, ...extra };
  const opts = options(args);
  const plan = checkpoint(matrix, input, opts);
  return { plan, selection: summarize(matrix, plan, input, opts) };
}

test('the public summary accounts for every native check, lane, obligation and unmapped path exactly once', () => {
  const unknown = 'unknown/new.rs';
  const gone = 'Script/tests/gone.test.mts';
  const scopes = [...matrix.examples.map(example => example.files), [logs, scope, binding, unknown], [gone, logs],
    ['package.json'], [policyFile], []];
  const variants: { args: string[], decided?: 'verified' | 'omit' }[] = [
    { args: [] }, { args: ['--level', '1'] }, { args: ['--level', '3'] }, { args: ['--module', 'run-scope'] },
    { args: ['--flag', 'platform', '--flag', 'presentation'] }, { args: ['--reviewed'] },
    { args: ['--tooling-only', 'test'] }, { args: ['--allow-full'] },
    { args: ['--reviewed', '--allow-full', '--tooling-only', 'test'] },
    { args: [], decided: 'verified' }, { args: ['--reviewed'], decided: 'omit' },
  ];
  const seen = { executable: 0, confirmed: 0, verified: 0, omit: 0 };
  for (const paths of scopes) for (const stage of ['iterate', 'handoff', 'publish', 'milestone']) {
    for (const { args, decided } of variants) for (const dirty of [false, true]) {
      const extra = { dirty, deleted: paths.filter(path => path === gone) };
      const inputs = ['--stage', stage, ...args];
      // The lanes that this request selects before anyone decides about one of them.
      const undecided = checkpoint(matrix, { ...changes, paths, ...extra }, options(inputs));
      const lanes = undecided.pendingHandoff?.lanes ?? undecided.separate;
      if (decided && !lanes.length) continue;
      const { plan, selection } = published(paths,
        [...inputs, ...(decided ? ['--' + decided, lanes[0] + '=private note'] : [])], extra);
      const gap = plan.pendingHandoff;
      const has = (flag: string) => args.includes(flag);

      // Everything below comes from the native plan and the request, never from the summary.
      const expected = new Map<string, string>();
      const expect = (id: string, kind: string) => {
        assert.ok(!expected.has(id), id);
        expected.set(id, kind);
      };
      const blocked = plan.blocked.length > 0 || plan.required.length > 0;
      const selected = plan.checks.filter(check => check !== 'review');
      for (const check of selected) expect(check, blocked ? 'deferred' : 'step');
      for (const check of gap?.checks ?? []) if (check !== 'review') expect(check, 'deferred');
      for (const row of gap?.paths ?? []) {
        if (row.owner !== 'unmapped') expect('path:' + row.owner + ':' + row.path, 'deferred');
      }
      if (gap) expect('handoff', 'deferred');
      for (const text of new Set([...plan.blocked, ...(gap?.blocked ?? [])])) {
        if (text.startsWith('unmapped ')) expect(text.replace(' ', ':'), 'unmapped');
        else expect('index-drift', 'deferred');
      }
      const level = gap?.level ?? plan.level;
      if ([...plan.checks, ...(gap?.checks ?? [])].includes('review') || paths.includes(policyFile)) {
        expect('review', has('--reviewed') ? 'confirmed' : 'review');
      }
      if ((gap?.impact ?? plan.impact).length && level < 3 && !has('--module')) {
        expect('impact', has('--tooling-only') ? 'confirmed' : 'manual');
      }
      if (level === 3 && !has('--allow-full')) expect('full-authorization', 'manual');
      if (plan.rows.length && !plan.checks.length && !plan.separate.length) expect('scope', 'manual');
      for (const lane of lanes) expect(lane, decided && lane === lanes[0]
        ? { verified: 'confirmed', omit: 'excluded' }[decided] : matrix.lanes![lane]);

      const found = [...selection.steps.map(step => [step.id, 'step']), ...selection.pending.map(item => [item.id,
        item.reason.startsWith('Confirmed by the caller with --') && item.kind === 'manual' ? 'confirmed'
          : item.reason === 'Excluded by the caller with --omit' && item.kind === matrix.lanes![item.id] ? 'excluded'
          : item.kind])];
      const label = [...inputs, decided, ...paths, dirty].join(' ');
      assert.deepEqual(found.sort(), [...expected].sort(), label);
      assert.doesNotMatch(JSON.stringify(selection), /private/);
      for (const step of selection.steps) readable(step);
      if (selection.steps.length) seen.executable++;
      if ([...expected.values()].includes('confirmed')) seen.confirmed++;
      if (decided) seen[decided]++;
      if (stage === 'iterate' && plan.rows.length) assert.ok(selection.pending.length, label);
    }
  }
  for (const [kind, count] of Object.entries(seen)) assert.ok(count > 50, kind + ' ' + count);
});

test('the source names the requested scope and only a base comparison has a base', () => {
  const source = (...args: string[]) => published([logs, scope], args).selection.source;
  const paths = [logs, scope];
  const head = changes.head;
  assert.deepEqual(source('--path', logs, '--path', scope), { kind: 'paths', paths, base: null, head });
  assert.deepEqual(source('--path', logs, '--module', 'run-scope'), { kind: 'paths', paths, base: null, head });
  assert.deepEqual(source('--staged'), { kind: 'staged', paths, base: null, head });
  assert.deepEqual(source('--stage', 'publish'), { kind: 'staged', paths, base: null, head });
  assert.deepEqual(source('--base', 'main'), { kind: 'base', paths, base: changes.base, head });
  assert.deepEqual(source('--module', 'run-scope'), { kind: 'module', paths, base: null, head });
  assert.deepEqual(source(), { kind: 'worktree', paths, base: null, head });
});

test('the summary follows the declared stage and keeps a default handoff as the project resolves it', () => {
  const geometry = ['Dev/typescript/ui/features/compare-results/model/virtualGeometry.ts'];
  const ids = (items: { id: string }[]) => items.map(item => item.id);
  const iterate = published(geometry, ['--stage', 'iterate']).selection;
  assert.deepEqual(ids(iterate.steps), ['ui:virtual-geometry']);
  assert.deepEqual(ids(iterate.pending), ['typecheck', 'ui:display-path', 'ui:grouping', 'ui:recorded-compare', 'handoff']);
  const handoff = published(geometry, ['--stage', 'handoff']).selection;
  assert.deepEqual(ids(handoff.steps),
    ['typecheck', 'ui:display-path', 'ui:grouping', 'ui:recorded-compare', 'ui:virtual-geometry']);
  assert.deepEqual(handoff.pending, []);
  assert.deepEqual(published(geometry, []).selection, handoff);
  assert.deepEqual(handoff.steps[4], {
    id: 'ui:virtual-geometry', kind: 'ui', host: 'any', target: 'virtual-geometry', filters: [], needs: [],
    covers: ['results'], reasons: ['results: handoff L1'], consumers: [{ module: 'results', kind: 'owner' }],
  });
  assert.match(handoff.selector, /^[0-9a-f]{64}$/);
});

test('a confirmation is never invented and never presented as a result', () => {
  const css = ['Dev/typescript/styles/results.css'];
  const pending = (...args: string[]) => published(css, args).selection.pending.map(({ id, kind }) => [id, kind]);
  assert.deepEqual(pending(), [['review', 'review'], ['visual', 'manual']]);
  assert.deepEqual(pending('--reviewed'), [['review', 'manual'], ['visual', 'manual']]);
  // A flag for a review that nothing requires confirms nothing.
  assert.deepEqual(published([logs], ['--reviewed', '--tooling-only', 'none']).selection.pending, []);
  assert.deepEqual(published(css, ['--reviewed', '--omit', 'visual=private note']).selection.pending[1],
    { id: 'visual', kind: 'manual', reason: 'Excluded by the caller with --omit' });
  const { selection } = published(css, ['--reviewed', '--verified', 'visual=private note']);
  assert.ok(selection.pending.every(item => item.reason.startsWith('Confirmed by the caller')));
  assert.doesNotMatch(JSON.stringify(selection), /private/);
});

test('each separate lane declares whether it needs another host or a person', () => {
  for (const lanes of [{ ...matrix.lanes, visual: 'robot' }, { 'native-host': 'host' }]) {
    assert.throws(() => parseMatrix({ ...matrix, lanes }), /lane/);
  }
  // Earlier revisions are still replayed from Git history.
  assert.ok(parseMatrix({ ...matrix, lanes: undefined }));
});

test('step consumers name exactly the modules that the rules connect to the changed path', () => {
  // Read the suite and policy sources directly instead of the compiled matrix.
  const suites = readdirSync('tools/testing/modules').map(id =>
    JSON.parse(readFileSync('tools/testing/modules/' + id + '/suite.json', 'utf8')));
  const policy = JSON.parse(readFileSync('tools/testing/policy.json', 'utf8'));
  const groups: Record<string, string[]> = policy.nodeGroups ?? {};
  const group = (checks: string[]) => checks.flatMap(check => [check, ...(groups[check] ?? [])]);
  const holders = new Map<string, string[]>();
  for (const suite of suites) for (const id of suite.checks) {
    const check = selector(id);
    holders.set(check, [...holders.get(check) ?? [], suite.id]);
  }
  const side = ['adapter', 'bindings', 'typecheck', 'review', 'format', 'lint:core', 'lint:desktop', 'full'];
  const modulesOf = (check: string) => side.includes(check) ? []
    : holders.get(check) ?? (/^(ui|audit):/.test(check) ? [check] : []);
  const glob = (pattern: string, path: string) => pattern.endsWith('/**') ? path.startsWith(pattern.slice(0, -2)) : pattern === path;
  function expected(path: string) {
    const suite = suites.find(item => item.id === owner(matrix, path))!;
    const overlays: { paths: string[], floor: number, add: string[] }[] = policy.additive_checks
      .filter((v: { paths: string[] }) => v.paths.some(p => p.endsWith('/') ? path.startsWith(p) : p === path));
    assert.ok(suite.paths.some((pattern: string) => glob(pattern, path)), path);
    const kind = overlays.some(v => v.add.includes('bindings')) ? 'contract' : 'imports';
    const found = new Map<string, Set<string>>();
    const note = (check: string, module: string, as: string) =>
      found.set(check, (found.get(check) ?? new Set()).add(module + ' ' + as));
    for (const check of group(suite.checks.map(selector))) note(check, suite.id, 'owner');
    const others = [...(Math.max(suite.tier, ...overlays.map(v => v.floor)) >= 2 ? suite.also : []),
      ...overlays.flatMap(v => v.add)];
    for (const check of others) for (const member of group([check])) {
      for (const module of modulesOf(check)) note(member, module, kind);
    }
    return found;
  }
  const exact = [...Object.values(matrix.rules), ...matrix.additive_checks].flatMap(rule => rule.paths)
    .filter(path => !path.endsWith('/') && owner(matrix, path) && !directSelector(path));
  let compared = 0;
  const kinds = new Set<string>();
  for (const path of new Set(exact)) {
    const { plan, selection } = published([path], ['--reviewed', '--tooling-only', 'test']);
    if (plan.level === 3 || plan.blocked.length) continue;
    const want = expected(path);
    for (const step of selection.steps) {
      readable(step);
      const got = (step.consumers ?? []).map(c => c.module + ' ' + c.kind).sort();
      assert.deepEqual(got, [...want.get(step.id) ?? []].sort(), path + ' ' + step.id);
      got.forEach(item => kinds.add(item.split(' ')[1]));
      compared++;
    }
  }
  assert.ok(compared > 300, String(compared));
  assert.deepEqual([...kinds].sort(), ['contract', 'imports', 'owner']);

  const consumers = (paths: string[], ...args: string[]) => Object.fromEntries(published(paths, args).selection.steps
    .map(step => [step.id, step.consumers?.map(c => c.module + ' ' + c.kind)]));
  const geometry = 'Dev/typescript/ui/features/compare-results/model/virtualGeometry.ts';
  assert.deepEqual(consumers([geometry], '--stage', 'iterate'), { 'ui:virtual-geometry': ['results owner'] });
  // Read by hand from the roots, job-editor, history, logs-ui, events and plan-contract suites.
  assert.deepEqual(consumers(['Dev/typescript/ui/features/roots/model/configPills.ts']), {
    'ui:config-pills': ['job-editor imports'], 'ui:endpoint-readiness': ['roots owner'],
    'ui:path-history': ['roots owner'], 'ui:root-editor': ['roots owner'], typecheck: undefined,
  });
  assert.deepEqual(consumers(['Dev/src/application/run/history/migration.rs'], '--reviewed'), {
    format: undefined, 'lint:core': undefined,
    'core:run::history::': ['history owner'], 'core:obs::logging::': ['history owner'],
    'ui:log-parsing': ['logs-ui imports'], 'integration:apply_ops#ledger_': undefined,
    'desktop:features::operations::events::': ['events imports'],
  });
  // A module request changes no path, so it names no consumer.
  for (const step of published([], ['--module', 'run-scope', '--reviewed']).selection.steps) {
    assert.equal(step.consumers, undefined, step.id);
  }
  // Change intent raises the level and adds checks, but names nobody who uses the file.
  const wired = consumers([geometry], '--flag', 'wire');
  assert.equal(wired['audit:ipc-capabilities'], undefined);
  assert.deepEqual(wired['ui:run-scope'], modulesOf('ui:run-scope').map(module => module + ' imports'));
  const history = consumers(['Dev/src/application/run/history/migration.rs']);
  assert.equal(history['integration:apply_ops#ledger_'], undefined);
  assert.deepEqual(history['ui:log-parsing'], ['logs-ui imports']);
  const vectors = consumers(['Dev/typescript/core/types/generated/comparePlanRuleVectors.ts'], '--reviewed');
  assert.deepEqual(vectors['ui:compare-plan-rules'], ['plan-contract contract']);
});

test('a step names up to 512 consumers and otherwise leaves them to covers and reasons', () => {
  // Builder's reader accepts 512. Every module that owns ui:grouping uses the edge file through also.
  function grouping(owners: number, label = 'wide-') {
    const wide = structuredClone(matrix);
    for (let n = 0; n < owners; n++) wide.rules[label + n] = { paths: ['wide/' + n + '/'], floor: 1, own: ['ui:grouping'], also: [] };
    wide.rules.edge = { paths: ['edge/'], floor: 2, own: ['ui:display-path'], also: ['ui:grouping'] };
    const input = { ...changes, paths: ['edge/a.ts'] };
    const opts = options(['--reviewed']);
    const step = summarize(wide, checkpoint(wide, input, opts), input, opts).steps.find(s => s.id === 'ui:grouping')!;
    readable(step);
    return step;
  }
  const owners = Object.keys(matrix.rules).filter(key => matrix.rules[key].own.includes('ui:grouping')).length;
  assert.equal(grouping(512 - owners).consumers?.length, 512);
  const over = grouping(513 - owners);
  assert.equal(over.consumers, undefined);
  assert.ok(over.covers.includes('edge'));
  // A label Builder would refuse leaves the list out in the same way.
  const unnamed = grouping(1, 'x'.repeat(1024));
  assert.equal(unnamed.consumers, undefined);
  assert.ok(unnamed.covers.includes('edge'));
  // The full suite of a wide change keeps its union below that limit.
  const paths = [...new Set(Object.values(matrix.rules).flatMap(rule => rule.paths).filter(path => !path.endsWith('/')))];
  const full = published(paths, ['--reviewed', '--allow-full', '--tooling-only', 'test']).selection.steps
    .find(step => step.id === 'full')!;
  assert.ok(full.consumers!.length > 64, String(full.consumers?.length));
});
