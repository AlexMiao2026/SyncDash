import { lstatSync, readdirSync } from 'node:fs';
import { createRequire } from 'node:module';
import { relative } from 'node:path';
import { inspect } from 'node:util';
import type { TestEvent } from 'node:test/reporters';
import type { Node } from 'typescript';
import { directSelector } from './selection.mts';
import { nodeConcurrency } from './suites.mts';

type Run = (program: string, args: string[]) => string;
export interface NodeGroup {
  file: string;
  names: string[];
}

// Selectors can only name regular files in the two default suites. Never pass a
// user-supplied path, glob or option through to the Node test runner.
function catalog(): Map<string, string> {
  const files = new Map<string, string>();
  for (const dir of ['Script/tests', 'Script/audits']) {
    if (!lstatSync('Script').isDirectory() || !lstatSync(dir).isDirectory()) {
      throw new Error(`Invalid Node test directory ${dir}`);
    }
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const file = `${dir}/${entry.name}`;
      const selector = directSelector(file);
      if (entry.isFile() && selector) files.set(selector, file);
    }
  }
  return files;
}

export function resolveNode(selectors: readonly string[]): NodeGroup[] {
  if (!Array.isArray(selectors)) throw new Error('Expected an array of Node selectors');
  if (!selectors.length) return [];
  const available = catalog();
  const files = [...new Set(selectors)].map(selector => {
    const file = available.get(selector);
    if (!file) throw new Error(`Unknown Node test selector ${selector}`);
    return file;
  });

  // Parse selected tests without running setup. The reporter can load this module without TypeScript.
  const ts: typeof import('typescript') = createRequire(import.meta.url)('typescript');
  const options = { noLib: true, noResolve: true, types: [], target: ts.ScriptTarget.Latest };
  const program = ts.createProgram(files, options, ts.createCompilerHost(options, true));
  return files.map(file => {
    const source = program.getSourceFile(file);
    if (!source || program.getSyntacticDiagnostics(source).length) {
      throw new Error(`Cannot parse Node test file ${file}`);
    }
    const names = new Set<string>();
    let imported = false;
    function visit(node: Node): void {
      if (ts.isImportDeclaration(node) && ts.isStringLiteral(node.moduleSpecifier)
        && node.moduleSpecifier.text === 'node:test') {
        const clause = node.importClause;
        if (clause?.isTypeOnly) return;
        const bindings = clause?.namedBindings;
        const named = bindings && ts.isNamedImports(bindings)
          ? bindings.elements.filter(item => !item.isTypeOnly) : [];
        const direct = !clause?.name && named.length === 1 && named[0].getText() === 'test';
        const defaultImport = clause?.name?.text === 'test' && !named.length;
        if (imported || (bindings && ts.isNamespaceImport(bindings)) || !(direct || defaultImport)) {
          throw new Error(`Expected a direct test import from node:test in ${file}`);
        }
        imported = true;
        return;
      }
      if (ts.isIdentifier(node) && node.text === 'test') {
        const call = node.parent;
        if (ts.isPropertyAccessExpression(call) && call.name === node) return;
        if (!ts.isCallExpression(call) || call.expression !== node || call.arguments.length !== 2
          || !ts.isExpressionStatement(call.parent) || call.parent.parent !== source
          || !ts.isStringLiteralLike(call.arguments[0]) || !call.arguments[0].text.trim()) {
          throw new Error(`Expected a top-level test with a literal title in ${file}`);
        }
        const name = call.arguments[0].text;
        if (names.has(name)) throw new Error(`Duplicate test in ${file}: ${name}`);
        names.add(name);
      }
      ts.forEachChild(node, visit);
    }
    visit(source);
    if (!imported || !names.size) throw new Error(`No static node:test cases in ${file}`);
    return { file, names: [...names] };
  });
}

// Unlike a TAP total, each native result carries the declaring file as well as the title.
export default async function* report(events: AsyncIterable<TestEvent>) {
  for await (const event of events) {
    // stdout is the reconciliation channel. Keep native test output separate from its JSON rows.
    if (event.type === 'test:stdout' || event.type === 'test:stderr' || event.type === 'test:diagnostic') {
      process.stderr.write('[' + event.type + '] ' + event.data.message +
        (event.data.message.endsWith('\n') ? '' : '\n'));
      continue;
    }
    if (event.type !== 'test:pass' && event.type !== 'test:fail') continue;
    const { file, name, nesting, skip, todo } = event.data;
    yield JSON.stringify({
      file: file && relative(process.cwd(), file).replaceAll('\\', '/'),
      name,
      passed: event.type === 'test:pass' && nesting === 0 && skip === undefined && todo === undefined,
      line: event.data.line, column: event.data.column, nesting, skip, todo,
      error: event.type === 'test:fail' ? inspect(event.data.details.error,
        { depth: null, maxArrayLength: null, maxStringLength: null, customInspect: false }) : undefined,
    }) + '\n';
  }
}

type Around = <T>(checks: string[], action: () => T) => T;

export function executeNode(groups: readonly NodeGroup[], run: Run, around: Around = (_, action) => action()): number {
  if (!groups.length) return 0;
  const allowed = new Set(catalog().values());
  for (const { file, names } of groups) {
    if (!allowed.delete(file) || !Array.isArray(names) || !names.length
      || new Set(names).size !== names.length || names.some(name => typeof name !== 'string' || !name.trim())) {
      throw new Error(`Invalid Node test group for ${file}`);
    }
  }
  let passed = 0;
  for (let offset = 0; offset < groups.length; offset += 32) {
    const batch = groups.slice(offset, offset + 32);
    passed += around(batch.map(group => directSelector(group.file)!), () => verifyNode(batch, run(process.execPath, [
      '--experimental-strip-types', '--test', nodeConcurrency,
      `--test-reporter=${import.meta.url}`, ...batch.map(group => group.file),
    ])));
  }
  return passed;
}

export function verifyNode(groups: readonly NodeGroup[], output: string) {
  const expected = new Map(groups.map(({ file, names }) => [file, new Set(names)]));
  let passed = 0;
  for (const line of output.split(/\r?\n/).filter(Boolean)) {
    const result = JSON.parse(line);
    if (result.passed !== true || !expected.get(result.file)?.delete(result.name)) {
      throw new Error(`Skipped, failed or unexpected Node test: ${line}`);
    }
    passed++;
  }
  for (const [file, names] of expected) {
    if (names.size) throw new Error(`Missing Node tests in ${file}: ${[...names].join(', ')}`);
  }
  return passed;
}
