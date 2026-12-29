// Opt-in Mac/Windows check. Preview the entire workload before allocating either root.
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
  plan: { type: 'boolean' },
  stress: { type: 'boolean' },
  'budget-seconds': { type: 'string' },
  blocks: { type: 'boolean' },
  updates: { type: 'boolean' },
  'shared-history': { type: 'boolean' },
  parallel: { type: 'string', default: '4' },
  'files-per-side': { type: 'string' },
  'interrupt-after': { type: 'string', default: '0' },
} });
const count = Number(values['files-per-side'] ?? 8);
const budget = Number(values['budget-seconds'] ?? 90);
const parallel = Number(values.parallel);
assert.ok(Number.isInteger(parallel) && parallel >= 1 && parallel <= 16);
const interrupt = Number(values['interrupt-after']);
assert.ok(Number.isInteger(count) && count >= 2 && count <= 50_000, 'Choose 2 to 50,000 files per side.');
assert.ok(Number.isInteger(interrupt) && interrupt >= 0 && interrupt < count * 2);
assert.ok(Number.isInteger(budget) && budget >= 1 && budget <= 86_400, 'Use a budget of 1 to 86,400 seconds.');
if (values.stress && (!values['files-per-side'] || !values['budget-seconds'])) {
  throw new Error('Stress runs need explicit --files-per-side and --budget-seconds.');
}
if (!values.stress && (count > 32 || budget > 90)) {
  throw new Error('Live checks allow 32 files per side and 90 seconds. Larger runs require an explicit stress request.');
}
const total = 2 * count;
console.log(JSON.stringify({
  mode: values.stress ? 'stress' : 'smoke', files_per_side: count, copies: total,
  updates: values.updates ? total : 0, interrupt_after: interrupt, budget_seconds: budget,
}));
if (values.plan || !values.apply) process.exit(0);
assert.equal(process.platform, 'darwin');
assert.ok(values.cli, 'Pass --cli <path> and --apply for the isolated win fixture');
const cli = realpathSync(values.cli);
const deadline = performance.now() + budget * 1000;

const fixture = readFileSync(new URL('./ssh-files.py', import.meta.url), 'utf8');
const nonce = randomUUID().replaceAll('-', '');
let windows;
const mac = scratch('SyncDash', 'ssh-files-');
const job = join(mac, 'sync.toml');
const history = join(mac, 'history.jsonl');
const env = { ...process.env, APPDATA: mac, LOCALAPPDATA: mac, TMPDIR: mac };

// Only one child runs at a time. Stop its private process group on a deadline
// or user cancellation, then leave a separate bounded window for cleanup.
let stopped;
let active;
function stop(reason) {
  stopped ??= new Error(reason);
  if (active?.pid && active.exitCode == null && active.signalCode == null) {
    try { process.kill(-active.pid, 'SIGKILL'); }
    catch (error) { if (error.code !== 'ESRCH') throw error; }
  }
}
for (const signal of ['SIGINT', 'SIGTERM']) {
  process.on(signal, () => stop('Live check stopped by ' + signal));
}

async function run(command, args, { input, onLine, cleanup = false } = {}) {
  const remaining = cleanup ? (values.stress ? 180_000 : 15_000) : Math.ceil(deadline - performance.now());
  if (!cleanup && stopped) throw stopped;
  if (remaining <= 0) throw new Error('Live check time budget exhausted.');
  const child = spawn(command, args, {
    env, detached: true, stdio: [input ? 'pipe' : 'ignore', 'pipe', onLine ? 'pipe' : 'inherit'],
  });
  active = child;
  const closed = once(child, 'close');
  const timer = setTimeout(() => stop(cleanup ? 'Fixture cleanup timed out.' : 'Live check time budget exhausted.'), remaining);
  let output = '';
  const diagnostics = [];
  try {
    if (input) {
      child.stdin.on('error', error => { if (active === child) stop(error.message); });
      child.stdin.end(input);
    }
    if (onLine) {
      for (const stream of [child.stdout, child.stderr]) {
        createInterface({ input: stream }).on('line', line => {
          if (!/^(OK\s|DRY\s)/.test(line)) {
            diagnostics.push(line);
            if (diagnostics.length > 12) diagnostics.shift();
          }
          onLine(line);
        });
      }
    } else {
      child.stdout.setEncoding('utf8').on('data', text => { output += text; });
    }
    const [code, signal] = await closed;
    if (stopped && !cleanup) throw stopped;
    if (code !== 0) {
      if (diagnostics.length) console.error(diagnostics.join('\n'));
      throw new Error(command + ' exited with ' + (signal ?? code));
    }
    return output;
  } finally {
    clearTimeout(timer);
    active = undefined;
  }
}

async function files(action, directory) {
  const args = JSON.stringify([action, directory, nonce, count]);
  const options = { input: fixture + '\nrun(*' + args + ')\n', cleanup: action === 'remove' };
  const result = directory === mac
    ? await run('python3', ['-X', 'utf8', '-'], options)
    : await run('/usr/bin/ssh', [
      '-T', '-S', 'none', '-oBatchMode=yes', '-oStrictHostKeyChecking=yes',
      '-oConnectTimeout=15', '--', 'win', 'py -3 -X utf8 -',
    ], options);
  if (action !== 'remove') return JSON.parse(result);
}

// Only interrupt a dedicated subsystem belonging to this CLI. Never stop the network or sshd.
function cut(child) {
  const parent = String(child.pid);
  const options = { encoding: 'utf8', timeout: 1500 };
  const pid = execFileSync('/usr/bin/pgrep', ['-P', parent, '-x', 'ssh'], options).trim();
  assert.match(pid, /^[1-9]\d*$/);
  const args = execFileSync('/bin/ps', ['-ww', '-p', pid, '-o', 'ppid=,args='],
    options).trim().split(/\s+/);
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
  const bySide = { source: 0, target: 0 };
  let copied = 0, reconnected = false, complete = false;
  let cutAt, retryMs, restoredMs, nextFileMs;
  await run(cli, args, {
    onLine(line) {
      const copy = /^OK\s+\[(source|target)\] (Copy|Update) /.exec(line);
      if (copy && copy[2] === action) {
        bySide[copy[1]]++;
        copied++;
        if (restoredMs !== undefined && nextFileMs === undefined) {
          nextFileMs = Math.round(performance.now() - cutAt);
        }
        if (copied === interrupt) {
          try {
            cut(active);
            cutAt = performance.now();
            console.log('Interrupted SSH after', copied, action === 'Copy' ? 'copies' : 'updates', bySide);
          } catch (error) {
            stop(error.message);
          }
        }
        if (copied % 256 === 0 || copied === total) console.log(action, copied, 'of', total, bySide);
      }
      if (cutAt !== undefined && line.includes('SSH connection interrupted.')) {
        retryMs ??= Math.round(performance.now() - cutAt);
      }
      if (cutAt !== undefined && line.includes('SSH reconnected after')) {
        reconnected = true;
        restoredMs ??= Math.round(performance.now() - cutAt);
      }
      if (line === expected) complete = true;
      if (/^(ERR|SSH|Preserved empty SSH stage|scan metrics|\[sync\]|error:)/.test(line)) console.log(line);
      if (/^(ERR\s|error:)/.test(line)) stop('Sync failed. See the first reported error.');
    },
  });
  console.log(apply ? action + ' Apply' : 'Compare', Math.round(performance.now() - start), 'ms');
  assert.ok(complete, expected);
  for (const n of Object.values(bySide)) assert.equal(n, apply ? count : 0);
  if (apply && interrupt) {
    assert.ok(reconnected, 'No reconnect reported after the forced interruption');
    console.log(action + ' recovery since SSH interruption (ms)', { retryMs, restoredMs, nextFileMs });
  }
}

let windowsStarted = false;
try {
  console.log('Mac scratch folder', mac);
  const drive = await files('drive', '');
  assert.ok(drive === 'E:' || drive === 'D:/Code');
  windows = drive + '/0_tmp/testing/SyncDash/ssh-files-' + nonce;
  console.log('Windows scratch folder', windows);
  const left = await files('prepare', mac);
  windowsStarted = true;
  const right = await files('prepare', windows);
  assert.equal(left['Mac edits'][0], count);
  assert.equal(right['Windows edits'][0], count);
  const expected = { ...left, ...right };
  console.log('Expected file counts, sizes and SHA-256 manifests', expected);
  const header = values['shared-history'] ? 'schema = 5\nshared_history = true' : 'schema = 4';
  writeFileSync(job, `${header}
job_id = "${nonce}"
mode = "sync"
source = ${JSON.stringify(join(mac, 'files'))}
targets = ["ssh://win/${windows}/files|timeout=32${values.blocks ? '|blocks' : ''}"]
archive = ${JSON.stringify(history)}
delta = true
fsync = true
verify_writes = true
parallel = ${parallel}
on_conflict = "report"
`, { flag: 'wx' });
  await sync(true);
  for (const dir of [mac, windows]) assert.deepEqual(await files('verify', dir), expected);
  if (values.updates) {
    // Each author changes only its own non-empty files. The formerly empty
    // files get their first byte, so every planned operation is an Update.
    expected['Mac edits'] = (await files('update', mac))['Mac edits'];
    expected['Windows edits'] = (await files('update', windows))['Windows edits'];
    console.log('Updated manifests', expected);
    await sync(true, 'Update');
    for (const dir of [mac, windows]) assert.deepEqual(await files('verify', dir), expected);
    assert.deepEqual(await files(values['shared-history'] ? 'retained-shared' : 'retained', mac), right);
    assert.deepEqual(await files('retained', windows), left);
    console.log('Both trash manifests matched the overwritten originals.');
  }
  const snapshot = readFileSync(history);
  await sync(false);
  assert.deepEqual(readFileSync(history), snapshot);
  if (values['shared-history']) {
    const result = JSON.parse(await run(cli, ['shared-history', job]));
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
    if (windowsStarted) await files('remove', windows);
  } finally {
    removeScratch(mac);
  }
}
