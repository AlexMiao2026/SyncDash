// Opt-in macOS -> Windows OpenSSH stress test. Isolate the CLI state as well as both roots.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { parseArgs } from 'node:util';
import { removeScratch, scratch } from '../testing/scratch.mjs';

const { values } = parseArgs({ options: {
  cli: { type: 'string' },
  apply: { type: 'boolean' },
  blocks: { type: 'boolean' },
  updates: { type: 'boolean' },
  'shared-history': { type: 'boolean' },
  'files-per-side': { type: 'string', default: '2048' },
  'interrupt-after': { type: 'string', default: '128' },
} });
assert.equal(process.platform, 'darwin');
assert.ok(values.cli && values.apply, 'Pass --cli <path> and --apply for the isolated win fixture');
const cli = realpathSync(values.cli);
const count = Number(values['files-per-side']);
const interrupt = Number(values['interrupt-after']);
assert.ok(Number.isInteger(count) && count >= 2 && count <= 8192);
assert.ok(Number.isInteger(interrupt) && interrupt >= 0 && interrupt < count * 2);

const fixture = readFileSync(new URL('./ssh-files.py', import.meta.url), 'utf8');
const nonce = randomUUID().replaceAll('-', '');
const windows = 'D:/Code/0_temporary/testing/SyncDash/ssh-files-' + nonce;
const mac = scratch('SyncDash', 'ssh-files-');
const job = join(mac, 'sync.toml');
const history = join(mac, 'history.jsonl');
const env = { ...process.env, APPDATA: mac, LOCALAPPDATA: mac, TMPDIR: mac };

function files(action, directory) {
  const args = JSON.stringify([action, directory, nonce, count]);
  const options = { encoding: 'utf8', input: fixture + '\nrun(*' + args + ')\n', env };
  const result = directory === mac
    ? execFileSync('python3', ['-X', 'utf8', '-'], options)
    : execFileSync('/usr/bin/ssh', [
      '-T', '-S', 'none', '-oBatchMode=yes', '-oStrictHostKeyChecking=yes',
      '-oConnectTimeout=15', '--', 'win', 'py -3 -X utf8 -',
    ], options);
  if (action !== 'remove') return JSON.parse(result);
}

// Only interrupt a dedicated subsystem belonging to this CLI. Never stop the network or sshd.
function cut(child) {
  const parent = String(child.pid);
  const pid = execFileSync('/usr/bin/pgrep', ['-P', parent, '-x', 'ssh'], { encoding: 'utf8' }).trim();
  assert.match(pid, /^[1-9]\d*$/);
  const args = execFileSync('/bin/ps', ['-ww', '-p', pid, '-o', 'ppid=,args='],
    { encoding: 'utf8' }).trim().split(/\s+/);
  assert.deepEqual(args.slice(0, 2), [parent, '/usr/bin/ssh']);
  assert.deepEqual(args.slice(-3), ['--', 'win', 'sftp']);
  assert.ok(args.includes('-s') && args.includes('-oStrictHostKeyChecking=yes'));
  process.kill(Number(pid), 'SIGKILL');
}

async function sync(apply, action = 'Copy') {
  const args = ['run', job, '-v'];
  if (apply) args.push('--apply');
  const expected = apply
    ? '[sync] applied: ' + count * 2 + ' done, 0 skipped, 0 error(s), 0 conflict(s)'
    : '[sync] 0 op(s), 0 conflict(s)';
  const start = performance.now();
  const child = spawn(cli, args, { env, stdio: ['ignore', 'pipe', 'pipe'] });
  const closed = once(child, 'close');
  const bySide = { source: 0, target: 0 };
  let copied = 0, reconnected = false, complete = false, failure;
  for (const input of [child.stdout, child.stderr]) {
    createInterface({ input }).on('line', line => {
      const copy = /^OK\s+\[(source|target)\] (Copy|Update) /.exec(line);
      if (copy && copy[2] === action) {
        bySide[copy[1]]++;
        copied++;
        if (copied === interrupt) {
          try {
            cut(child);
            console.log('Interrupted SSH after', copied, action === 'Copy' ? 'copies' : 'updates', bySide);
          } catch (error) {
            failure = error;
          }
        }
        if (copied % 256 === 0) console.log('Copied', copied, 'of', count * 2, bySide);
      }
      if (line.includes('SSH reconnected after')) reconnected = true;
      if (line === expected) complete = true;
      if (/^(ERR|SSH|Preserved empty SSH stage|scan metrics|\[sync\]|error:)/.test(line)) console.log(line);
    });
  }
  const [code, signal] = await closed;
  console.log(apply ? action + ' Apply' : 'Compare', Math.round(performance.now() - start), 'ms');
  if (failure) throw failure;
  assert.equal(signal, null);
  assert.equal(code, 0);
  assert.ok(complete, expected);
  for (const n of Object.values(bySide)) assert.equal(n, apply ? count : 0);
  if (apply && interrupt) assert.ok(reconnected);
}

try {
  console.log('Windows scratch folder', windows);
  const left = files('prepare', mac);
  const right = files('prepare', windows);
  assert.equal(left['Mac edits'][0], count);
  assert.equal(right['Windows edits'][0], count);
  const expected = { ...left, ...right };
  console.log('Expected file counts, sizes and SHA-256 manifests', expected);
  const header = values['shared-history'] ? 'schema = 5\nshared_history = true' : 'schema = 4';
  writeFileSync(job, `${header}
job_id = "${nonce}"
mode = "sync"
source = ${JSON.stringify(join(mac, 'files'))}
targets = ["ssh://win/${windows}/files|timeout=14${values.blocks ? '|blocks' : ''}"]
archive = ${JSON.stringify(history)}
delta = true
fsync = true
verify_writes = true
parallel = 4
on_conflict = "report"
`, { flag: 'wx' });
  await sync(true);
  for (const dir of [mac, windows]) assert.deepEqual(files('verify', dir), expected);
  if (values.updates) {
    // Each author changes only its own non-empty files. The formerly empty
    // files get their first byte, so every planned operation is an Update.
    expected['Mac edits'] = files('update', mac)['Mac edits'];
    expected['Windows edits'] = files('update', windows)['Windows edits'];
    console.log('Updated manifests', expected);
    await sync(true, 'Update');
    for (const dir of [mac, windows]) assert.deepEqual(files('verify', dir), expected);
    assert.deepEqual(files('retained', mac), right);
    assert.deepEqual(files('retained', windows), left);
    console.log('Both trash manifests matched the overwritten originals.');
  }
  const snapshot = readFileSync(history);
  await sync(false);
  assert.deepEqual(readFileSync(history), snapshot);
  if (values['shared-history']) {
    const result = JSON.parse(execFileSync(cli, ['shared-history', job], { env, encoding: 'utf8' }));
    assert.equal(result.total, values.updates ? 2 : 1);
    assert.equal(result.versions.length, result.total);
    for (const version of result.versions) {
      assert.equal(version.files, count * 2);
      assert.equal(version.conflicts, 0);
    }
    console.log('Verified shared versions', result.versions);
  }
  console.log('Both manifests matched. No stages, pending operations or archive changes.');
} finally {
  try {
    files('remove', windows);
  } finally {
    removeScratch(mac);
  }
}
