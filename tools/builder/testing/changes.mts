// Discovery reads repository data only. Git supplies names and historical blobs.
// Worktree bytes are read independently of Git's stat cache and assume-unchanged bit.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { closeSync, constants, fstatSync, lstatSync, openSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { suites } from './suites.mts';
import { policyFile } from './selection.mts';

const scope = ['--', '.', ':(top,exclude,icase).docs'];
const wireExport = /\bts\s*\(\s*export\b/;
const utf8 = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });

type Git = (args: string[], input?: string) => Buffer;
type Entry = { id: string; mode: string };
type Options = { base?: string; staged?: boolean; cwd?: string; path?: string[] };

function records(data: Buffer): string[] {
  const fields = utf8.decode(data).split('\0');
  if (fields.pop() !== '') throw new Error('Incomplete Git output');
  return fields;
}

function checkPath(path: string) {
  if (!path || /[\\:\x00-\x1f\x7f]/.test(path) || /^\.docs(?:\/|$)/i.test(path)
      || path.split('/').some((part) => !part || part === '.' || part === '..' || /^\.git$/i.test(part))) {
    throw new Error('Unsafe Git path');
  }
}

function inventory(git: Git) {
  const index = new Map<string, Entry>();
  const untracked = new Set<string>();
  const entries = git(['ls-files', '-tz', '--stage', '--others', '--exclude-standard', '--exclude=/.docs', ...scope]);
  for (const entry of records(entries)) {
    if (entry.startsWith('? ')) {
      const path = entry.slice(2);
      checkPath(path);
      untracked.add(path);
      continue;
    }
    if (entry.startsWith('M ')) throw new Error('Unmerged Git index');
    const match = /^H (100644|100755) ([a-f0-9]+) 0\t([\s\S]+)$/.exec(entry);
    if (!match) throw new Error('Unsafe or incomplete Git index (symlink, submodule or sparse path)');
    const [, mode, id, path] = match;
    checkPath(path);
    index.set(path, { id, mode });
  }
  return { index, untracked };
}

// Disabling rename detection gives two independent names even for a 100% rename.
// Record each preimage so removing an export cannot remove its own binding check.
function collectDiff(git: Git, revisions: string[], paths: Set<string>, blobs: Map<string, Set<string>>) {
  const fields = records(git(['diff', '--raw', '--no-abbrev', '-z', '--no-renames',
    '--no-ext-diff', '--no-textconv', ...revisions, ...scope]));
  for (let i = 0; i < fields.length; i += 2) {
    const match = /^:(100644|100755|000000) (?:100644|100755|000000) ([a-f0-9]+) [a-f0-9]+ [ADM]$/.exec(fields[i]);
    if (!match) throw new Error('Unsupported Git change');
    const path = fields[i + 1];
    checkPath(path);
    paths.add(path);
    if (path.endsWith('.rs') && match[1] !== '000000') remember(blobs, match[2], path);
  }
}

function remember(blobs: Map<string, Set<string>>, id: string, path: string) {
  const names = blobs.get(id) ?? new Set<string>();
  names.add(path);
  blobs.set(id, names);
}

function historicalExports(git: Git, blobs: Map<string, Set<string>>, found: Set<string>) {
  if (!blobs.size) return;
  const data = git(['cat-file', '--batch'], [...blobs.keys()].join('\n') + '\n');
  let offset = 0;
  for (const [id, names] of blobs) {
    const end = data.indexOf(10, offset);
    const [actual, kind, length] = data.toString('ascii', offset, end).split(' ');
    offset = end + 1;
    const next = offset + Number(length);
    if (end < 0 || id !== actual || kind !== 'blob' || data[next] !== 10) {
      throw new Error('Missing or incomplete Git blob');
    }
    if (wireExport.test(utf8.decode(data.subarray(offset, next)))) {
      for (const name of names) found.add(name);
    }
    offset = next + 1;
  }
  if (offset !== data.length) throw new Error('Unexpected Git blob output');
}

type FileId = { dev: bigint; ino: bigint };

export function sameFileId(path: FileId, handle: FileId, platform: NodeJS.Platform) {
  if (path.ino !== handle.ino) return false;
  // Node 22 on Windows can omit the volume ID on a path lookup while fstat returns it.
  // The NTFS file ID can exceed the safe integer range, so compare the full value.
  if (platform === 'win32' && path.dev === 0n) return path.ino !== 0n;
  return path.dev === handle.dev;
}

function readInput(cwd: string, path: string) {
  const file = join(cwd, path);
  let absolute = cwd;
  for (const part of path.split('/').slice(0, -1)) {
    absolute = join(absolute, part);
    const stat = lstatSync(absolute, { throwIfNoEntry: false });
    if (!stat || stat.isFile()) return;
    if (!stat.isDirectory()) throw new Error('Unsafe symlink or special file in test inputs');
  }
  const before = lstatSync(file, { bigint: true, throwIfNoEntry: false });
  if (!before || before.isDirectory()) return;
  if (!before.isFile()) throw new Error('Unsafe symlink or special file in test inputs');
  const fd = openSync(file, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0));
  try {
    const stat = fstatSync(fd, { bigint: true });
    if (!stat.isFile() || !sameFileId(before, stat, process.platform)) {
      throw new Error('Test input changed while opening it');
    }
    return { bytes: readFileSync(fd), executable: Boolean(stat.mode & 0o100n) };
  } finally {
    closeSync(fd);
  }
}

function previousPolicy(git: Git, base: string): unknown {
  // Keep replaying the approved examples when the base predates the policy move.
  const entries = records(git(['ls-tree', '-z', base, '--', policyFile, 'docs/testing-matrix.json']));
  const entry = entries.find(row => row.endsWith('\t' + policyFile)) ?? entries[0];
  if (!entry) return null;
  const match = /^100(?:644|755) blob ([a-f0-9]+)\t/.exec(entry);
  if (!match) throw new Error('Unsafe previous testing matrix');
  return JSON.parse(utf8.decode(git(['cat-file', 'blob', match[1]])));
}

// A dependency, unknown script or missing base manifest keeps the shared impact checks.
function scriptOwners(git: Git, base: string, current: Buffer): string[] {
  if (!git(['ls-tree', '-z', base, '--', 'package.json']).length) return [];
  const before = JSON.parse(utf8.decode(git(['cat-file', 'blob', base + ':package.json'])));
  const after = JSON.parse(utf8.decode(current));
  if (!before?.scripts || !after?.scripts) return [];
  const groups = {
    testing: [...Object.keys(suites), 'test:plan', 'test:changed'],
    'frontend-delivery': ['build', 'dev'],
  };
  const owners: string[] = [];
  for (const [owner, keys] of Object.entries(groups)) {
    if (keys.some(key => before.scripts[key] !== after.scripts[key])) owners.push(owner);
    for (const key of keys) {
      delete before.scripts[key];
      delete after.scripts[key];
    }
  }
  return isDeepStrictEqual(before, after) ? owners : [];
}

export function readChanges({ base = 'HEAD', staged = false, cwd = process.cwd(), path: requested }: Options = {}) {
  const scopePaths = requested?.map(name => name.replaceAll('\\', '/').replace(/^\.\//, ''));
  scopePaths?.forEach(checkPath);
  const git: Git = (args, input) => {
    try {
      return execFileSync('git', ['-c', 'core.fsmonitor=false', ...args], {
        cwd, input, stdio: 'pipe', maxBuffer: 64 * 1024 * 1024,
        env: { ...process.env, GIT_NO_LAZY_FETCH: '1', GIT_ALLOW_PROTOCOL: '', GIT_OPTIONAL_LOCKS: '0' },
      });
    } catch {
      throw new Error(`Unable to read Git ${args[0]} (check the repository and base revision)`);
    }
  };
  if (lstatSync(cwd).isSymbolicLink() || git(['rev-parse', '--show-prefix']).toString() !== '\n') {
    throw new Error('Run test selection at the repository root');
  }
  if (!base.trim()) throw new Error('Missing base revision');
  const resolve = (ref: string) => git(['rev-parse', '--verify', '--end-of-options', ref + '^{commit}']).toString().trim();
  const head = resolve('HEAD');
  if (staged && base !== 'HEAD') throw new Error('Staged selection requires HEAD as base');
  const start = base === 'HEAD' ? head : git(['merge-base', '--all', head, resolve(base)]).toString().trim();
  if (start.length !== head.length) throw new Error('Ambiguous merge base');
  const { index, untracked } = inventory(git);
  const paths = new Set<string>(scopePaths);
  const blobs = new Map<string, Set<string>>();
  if (start !== head) collectDiff(git, [start, head], paths, blobs);
  collectDiff(git, ['--cached', head], paths, blobs);

  const exported = new Set<string>();
  const exportSources: string[] = [];
  const files = new Set<string>();
  const digest = createHash('sha256');
  const algorithm = head.length === 64 ? 'sha256' : 'sha1';
  const blobId = (bytes: Buffer) => createHash(algorithm).update(`blob ${bytes.length}\0`).update(bytes).digest('hex');
  let dirty = false;
  let packageOwners: string[] = [];
  for (const path of [...new Set([...index.keys(), ...untracked])].sort()) {
    const entry = index.get(path);
    const file = readInput(cwd, path);
    if (!file && !entry) throw new Error('Untracked input disappeared during discovery');
    if (staged ? entry : file) files.add(path);
    let mismatch = !file || !entry;
    if (file) {
      const { bytes, executable } = file;
      // On Windows Git's index owns the executable bit.
      const mode = process.platform === 'win32' ? entry?.mode === '100755' : executable;
      digest.update(`${path}\0${Number(mode)}\0${bytes.length}\0`).update(bytes);
      if (entry) {
        let id = blobId(bytes);
        // An explicit eol=crlf checkout (builder.bat) stores LF in the index.
        if (id !== entry.id && bytes.includes('\r\n')
            && records(git(['check-attr', '--cached', '-z', 'eol', '--', path]))[2] === 'crlf') {
          id = blobId(Buffer.from(bytes.toString('latin1').replaceAll('\r\n', '\n'), 'latin1'));
        }
        mismatch = id !== entry.id || (process.platform !== 'win32' && executable !== (entry.mode === '100755'));
      }
    }
    dirty ||= mismatch;
    if (mismatch && !staged) paths.add(path);
    if (file && path === 'package.json' && paths.has(path) && (!scopePaths || scopePaths.includes(path))) {
      packageOwners = scriptOwners(git, start, file.bytes);
    }
    if (path.endsWith('.rs')) {
      if (entry && paths.has(path)) remember(blobs, entry.id, path);
      if (file && wireExport.test(utf8.decode(file.bytes))) {
        exportSources.push(path);
        if (paths.has(path)) exported.add(path);
      }
    }
  }
  historicalExports(git, blobs, exported);
  const changed = [...new Set(scopePaths ?? paths)].sort();
  return {
    head, base: start, paths: changed, files: [...files], tracked: [...index.keys()].sort(), exportSources,
    deleted: changed.filter((path) => !files.has(path)), exports: [...exported].sort(),
    digest: digest.digest('hex'), dirty, packageOwners, previousMatrix: previousPolicy(git, start),
  };
}
