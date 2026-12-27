import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, renameSync, symlinkSync, unlinkSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import test from 'node:test';
import type { TestContext } from 'node:test';
import { readChanges, sameFileId } from '../../tools/builder/testing/changes.mts';
import { scratch, removeScratch } from '../testing/scratch.mjs';

const exported = '#[cfg_attr(feature = "export-types", ts(export))]\n';
const matrix = 'tools/builder/testing/matrix.json';

test('a missing Windows volume ID still requires the exact nonzero file ID', () => {
  const ino = 2n ** 54n;
  const path = { dev: 0n, ino };
  const handle = { dev: 42n, ino };
  assert.equal(sameFileId(path, handle, 'win32'), true);
  assert.equal(sameFileId(path, { ...handle, ino: ino + 1n }, 'win32'), false);
  assert.equal(sameFileId({ ...path, dev: 1n }, handle, 'win32'), false);
  assert.equal(sameFileId({ dev: 0n, ino: 0n }, { ...handle, ino: 0n }, 'win32'), false);
  assert.equal(sameFileId(path, handle, 'darwin'), false);
  assert.equal(sameFileId(handle, handle, 'linux'), true);
});

function repository(t: TestContext) {
  const cwd = scratch('SyncDash', 'syncdash-git-');
  t.after(() => removeScratch(cwd));
  // A caller running inside a Git hook may have exported its own index or worktree.
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('GIT_')));
  const git = (...args: string[]) => execFileSync('git', [
    '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
    '-c', 'core.hooksPath=.git/no-hooks', '-c', 'commit.gpgSign=false', '-c', 'core.autocrlf=false', ...args,
  ], { cwd, env, stdio: 'pipe', encoding: 'utf8' }).trim();
  const put = (file: string, body: string) => {
    mkdirSync(dirname(join(cwd, file)), { recursive: true });
    writeFileSync(join(cwd, file), body);
  };
  const commit = () => {
    git('add', '--all');
    git('commit', '-qm', 'Synthetic test inputs');
    return git('rev-parse', 'HEAD');
  };
  git('init', '-q', '-b', 'main');
  put('.gitignore', 'build/\n');
  put('old.rs', exported);
  put('src/lib.rs', 'fn start() {}\n');
  const first = commit();
  return { cwd, git, put, commit, first };
}

test('branch changes use the merge base and include both rename names plus all local layers', (t) => {
  const { cwd, git, put, commit } = repository(t);
  put(matrix, '{"schema":1}');
  const fork = commit();
  git('switch', '-qc', 'other');
  put('other-only.rs', 'fn other() {}');
  commit();
  git('switch', '-q', 'main');
  git('mv', 'old.rs', 'new name.rs');
  put(matrix, '{"schema":2}');
  const head = commit();
  put('new name.rs', 'fn changed() {}');
  put('staged.rs', exported);
  git('add', 'staged.rs');
  put('staged.rs', 'fn changed() {}');
  unlinkSync(join(cwd, 'src/lib.rs'));
  put('新增 file.rs', '#[ts(\n  export\n)]');
  const state = readChanges({ cwd, base: 'other' });
  assert.equal(state.head, head);
  assert.equal(state.base, fork);
  assert.deepEqual(state.previousMatrix, { schema: 1 });
  assert.deepEqual(state.paths, ['new name.rs', 'old.rs', 'src/lib.rs', 'staged.rs', matrix, '新增 file.rs']);
  assert.deepEqual(state.deleted, ['old.rs', 'src/lib.rs']);
  assert.deepEqual(state.exports, ['new name.rs', 'old.rs', 'staged.rs', '新增 file.rs']);
  assert.deepEqual(state.exportSources, ['新增 file.rs']);
  assert.deepEqual(state.tracked, ['.gitignore', 'new name.rs', 'src/lib.rs', 'staged.rs', matrix]);
  assert.deepEqual(state.files, ['.gitignore', 'new name.rs', 'staged.rs', matrix, '新增 file.rs']);
  assert.equal(state.dirty, true);
});

test('staging unchanged bytes reuses the digest, while a split index cannot certify the worktree', (t) => {
  const { cwd, first, git, put } = repository(t);
  const clean = readChanges({ cwd });
  assert.equal(clean.previousMatrix, null);
  assert.deepEqual(clean.exportSources, ['old.rs']);
  assert.deepEqual(clean.exports, []);
  assert.equal(clean.dirty, false);
  assert.match(clean.digest, /^[0-9a-f]{64}$/);
  put('src/lib.rs', exported);
  const before = readChanges({ cwd });
  git('add', 'src/lib.rs');
  const staged = readChanges({ cwd, staged: true });
  assert.equal(staged.base, first);
  assert.equal(staged.digest, before.digest);
  assert.notEqual(staged.digest, clean.digest);
  assert.equal(staged.dirty, false);
  if (process.platform === 'win32') {
    git('update-index', '--chmod=+x', 'src/lib.rs');
    assert.notEqual(readChanges({ cwd, staged: true }).digest, staged.digest);
    git('update-index', '--chmod=-x', 'src/lib.rs');
  }
  put('src/lib.rs', 'fn start() {}\n');
  put('extra.rs', 'fn extra() {}');
  const split = readChanges({ cwd, staged: true });
  assert.equal(split.dirty, true);
  assert.deepEqual(split.paths, ['src/lib.rs']);
  assert.deepEqual(split.exports, ['src/lib.rs']);
  assert.ok(!split.files.includes('extra.rs'));
  assert.notEqual(split.digest, staged.digest);
  assert.deepEqual(readChanges({ cwd }).paths, ['extra.rs', 'src/lib.rs']);
  git('rm', '-q', 'old.rs');
  put('old.rs', 'fn restored() {}');
  assert.deepEqual(readChanges({ cwd, staged: true }).deleted, ['old.rs']);
  assert.deepEqual(readChanges({ cwd }).deleted, []);
});

test('digest binds names and exact bytes including untracked inputs, ignoring notes and build artifacts', (t) => {
  const { cwd, git, put, commit } = repository(t);
  put('.docs/personal.md', 'excluded');
  put('.gitattributes', '*.bat text eol=crlf\n');
  put('tool.bat', 'echo test\r\n');
  commit();
  const initial = readChanges({ cwd });
  assert.equal(initial.dirty, false);
  put('.docs/personal.md', 'edited');
  put('.docs/more.md', 'excluded');
  put('build/ignored', 'generated');
  assert.deepEqual(readChanges({ cwd }), initial);
  put('added', 'same');
  const added = readChanges({ cwd });
  assert.notEqual(added.digest, initial.digest);
  renameSync(join(cwd, 'added'), join(cwd, 'renamed'));
  const renamed = readChanges({ cwd });
  assert.notEqual(renamed.digest, added.digest);
  put('renamed', 'diff');
  assert.notEqual(readChanges({ cwd }).digest, renamed.digest);
  git('update-index', '--assume-unchanged', 'src/lib.rs');
  put('src/lib.rs', 'fn other() {}\n');
  assert.deepEqual(readChanges({ cwd }).paths, ['renamed', 'src/lib.rs']);
});

test('missing revisions and unmerged inputs block discovery', (t) => {
  const { cwd, git, put, commit } = repository(t);
  assert.throws(() => readChanges({ cwd, base: 'missing-branch' }), /base revision/);
  assert.throws(() => readChanges({ cwd, base: '--help' }), /base revision/);
  assert.throws(() => readChanges({ cwd: join(cwd, 'src') }), /repository root/);
  git('switch', '-qc', 'other');
  put('old.rs', 'other\n');
  commit();
  git('switch', '-q', 'main');
  put('old.rs', 'main\n');
  commit();
  assert.throws(() => git('merge', 'other'));
  assert.throws(() => readChanges({ cwd }), /Unmerged/);
});

test('a symlink replacing a tracked parent is never followed', (t) => {
  const { cwd, put } = repository(t);
  put('build/foreign/lib.rs', 'outside scope');
  renameSync(join(cwd, 'src'), join(cwd, 'saved'));
  symlinkSync(join(cwd, 'build/foreign'), join(cwd, 'src'), 'junction');
  assert.throws(() => readChanges({ cwd }), /symlink/);
});

test('known script edits use their owners and dependencies retain shared package checks', (t) => {
  const { cwd, put, commit } = repository(t);
  const manifest = { scripts: { 'test:rust': 'old', build: 'vite build' }, dependencies: { react: '1' } };
  const save = () => put('package.json', JSON.stringify(manifest));
  save();
  commit();
  manifest.scripts['test:rust'] = 'new';
  save();
  assert.deepEqual(readChanges({ cwd }).packageOwners, ['testing']);
  manifest.scripts.build = 'other';
  save();
  assert.deepEqual(readChanges({ cwd }).packageOwners, ['testing', 'frontend-delivery']);
  manifest.scripts.build = 'vite build';
  manifest.dependencies.react = '2';
  save();
  assert.deepEqual(readChanges({ cwd }).packageOwners, []);
});
