import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { relative } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';

import { assertCurrent, compileParameters, compilePolicy } from '../../tools/builder/testing/catalog.mts';
import { readChanges } from '../../tools/builder/testing/changes.mts';
import { directSelector, owner, policyFile, readMatrix, replayExamples, select } from '../../tools/builder/testing/selection.mts';
import { repositoryRoot } from './tree.mts';

const matrix = readMatrix();
const { files, tracked, exportSources } = readChanges({ cwd: repositoryRoot });
const rules = Object.values(matrix.rules);

test('generated Builder parameters and native matrix match their source declarations', () => {
  assertCurrent('tools/builder/parameters.json', compileParameters());
  assertCurrent(policyFile, compilePolicy());
});

test('the test matrix assigns an owner to every tracked path in scope', () => {
  assert.ok(tracked.length > 0);
  assert.deepEqual(tracked.filter(path => !owner(matrix, path)), []);
});

test('each owner and additive path pattern matches a live file', () => {
  // New rules and their files can be reviewed together before either reaches the index.
  const patterns = [...rules, ...matrix.additive_checks].flatMap(rule => rule.paths)
    .concat(rules.flatMap(rule => Object.keys(rule.iterate ?? {})));
  const stale = patterns.filter(pattern => !files.some(path =>
    pattern.endsWith('/') ? path.startsWith(pattern) : path === pattern));
  assert.deepEqual(stale, []);
});

test('named Node selectors refer to existing tests and audits, and each file selects itself', () => {
  const available = new Set<string>();
  for (const path of files) {
    const selector = directSelector(path);
    if (!selector) continue;
    available.add(selector);
    const plan = select(matrix, { paths: [path], stage: 'iterate' });
    assert.ok(plan.checks.includes(selector), path);
  }
  const checks = [
    ...Object.keys(matrix.nodeExecution ?? {}),
    ...Object.entries(matrix.nodeGroups ?? {}).flatMap(([name, members]) => [name, ...members]),
    ...rules.flatMap(rule => [...rule.own, ...rule.also]),
    ...[...matrix.additive_checks, ...Object.values(matrix.flags)].flatMap(rule => rule.add ?? []),
    ...matrix.examples.flatMap(example => [...(example.require ?? []), ...(example.exclude ?? [])]),
  ];
  const named = new Set(checks.filter(check => /^(ui|audit):/.test(check)));
  assert.deepEqual([...named].filter(selector => !available.has(selector)), []);
});

test('new direct Node files route without adding a matrix entry', () => {
  const plan = select(matrix, {
    paths: ['Script/tests/new-case.test.mts', 'Script/audits/new-policy.audit.mts'],
    stage: 'iterate',
  });
  assert.deepEqual(plan.blocked, []);
  assert.deepEqual(plan.checks, ['audit:new-policy', 'ui:new-case']);
});

test('every Rust export source independently requires bindings and typechecking', () => {
  assert.ok(exportSources.length > 0);
  // Inspect each path without dynamic export rules. Either overlay or union could hide missing checks.
  const plan = select(matrix, { paths: exportSources, stage: 'handoff' });
  assert.equal(plan.rows.length, exportSources.length);
  for (const row of plan.rows) {
    assert.ok(row.checks.includes('bindings'), `Missing bindings check for ${row.path}`);
    assert.ok(row.checks.includes('typecheck'), `Missing typecheck for ${row.path}`);
  }
});

test('the current test policy satisfies its recorded selection examples', () => {
  for (const example of matrix.examples) {
    for (const path of example.files) {
      if (example.blocked === 'unmapped' && !owner(matrix, path)) continue;
      assert.ok(files.includes(path), `Missing example file ${path}`);
    }
  }
  replayExamples(matrix);
});

test('named value imports select their direct behavior witnesses at handoff', () => {
  const consumers = new Map<string, Set<string>>();
  for (const path of files) {
    const check = directSelector(path);
    if (!check?.startsWith('ui:')) continue;
    const source = ts.createSourceFile(path, readFileSync(path, 'utf8'), ts.ScriptTarget.Latest);
    for (const statement of source.statements) {
      if (!ts.isImportDeclaration(statement) || !ts.isStringLiteral(statement.moduleSpecifier) ||
          statement.importClause?.isTypeOnly || !/^#(core|ui)\//.test(statement.moduleSpecifier.text)) continue;
      const names = statement.importClause?.namedBindings;
      if (!names || !ts.isNamedImports(names) || !names.elements.some(item => !item.isTypeOnly)) continue;
      const file = relative(repositoryRoot, fileURLToPath(import.meta.resolve(statement.moduleSpecifier.text)))
        .replaceAll('\\', '/');
      const checks = consumers.get(file) ?? new Set<string>();
      checks.add(check);
      consumers.set(file, checks);
    }
  }
  function missing(policy: typeof matrix) {
    return [...consumers].flatMap(([path, expected]) => {
      const plan = select(policy, { paths: [path], stage: 'handoff' });
      return [...expected].filter(check => !files.includes(path) || !plan.rows[0].checks.includes(check))
        .map(check => path + ' requires ' + check);
    });
  }
  assert.deepEqual(missing(matrix), []);
  const broken = structuredClone(matrix);
  const pill = 'Dev/typescript/ui/features/roots/model/configPills.ts';
  broken.additive_checks = broken.additive_checks.filter(rule => !rule.paths.includes(pill));
  assert.deepEqual(missing(broken), [pill + ' requires ui:config-pills']);
});
