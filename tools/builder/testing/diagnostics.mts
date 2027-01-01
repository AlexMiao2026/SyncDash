// Spool streams separately so oversized discovery output can be diagnosed without rerunning it.
import { spawnSync } from 'node:child_process';
import { closeSync, fstatSync, openSync, readSync } from 'node:fs';
import { constants } from 'node:os';
import { join } from 'node:path';
import { StringDecoder } from 'node:string_decoder';
import { removeScratch, scratch } from '../../../Script/testing/scratch.mjs';

export interface Transcript {
  ref: string;
  write(chunk: string | Buffer): void;
}

export class NativeFailure extends Error {
  exitCode: number;
  signal?: number;

  constructor(message: string, status: number | null, signal: NodeJS.Signals | null) {
    super(message);
    this.signal = signal ? constants.signals[signal] : undefined;
    this.exitCode = this.signal ? -this.signal : status ?? 1;
  }

  get cancelled() {
    if (this.signal) return this.signal === constants.signals.SIGINT || this.signal === constants.signals.SIGTERM;
    // STATUS_CONTROL_C_EXIT may be signed or unsigned depending on the Windows launcher.
    return this.exitCode === 130 || this.exitCode === 143 || (this.exitCode >>> 0) === 0xC000013A;
  }
}

function copy(fd: number, stream: 'stdout' | 'stderr', log: Transcript, limit: number) {
  const size = fstatSync(fd).size;
  log.write('\n[' + stream + ' · ' + size + ' bytes]\n');
  const block = Buffer.alloc(64 * 1024);
  const chunks: Buffer[] = [];
  const keep = stream === 'stdout' && size <= limit ? size : Math.min(size, 4096);
  let pos = 0;
  while (pos < size) {
    const n = readSync(fd, block, 0, Math.min(size - pos, block.length), pos);
    if (!n) throw new Error('Incomplete native output');
    log.write(block.subarray(0, n));
    if (pos < keep) chunks.push(Buffer.from(block.subarray(0, Math.min(n, keep - pos))));
    pos += n;
  }
  const bytes = Buffer.concat(chunks);
  const text = bytes.toString('utf8');
  const excerpt = size > 4096 ? new StringDecoder('utf8').write(bytes.subarray(0, 4096)) +
    '\n[… full ' + stream + ' in ' + log.ref + ']\n' : text;
  if (stream === 'stderr' && size) process.stderr.write(excerpt);
  return { size, text, excerpt };
}

export function nativeRunner(log: Transcript, limit = 32 * 1024 * 1024) {
  return (program: string, args: string[], capture?: 'ordered') => {
    const root = scratch('SyncDash', 'native-');
    const fds: number[] = [];
    try {
      for (const stream of ['stdout', 'stderr']) fds.push(openSync(join(root, stream), 'wx+', 0o600));
      const child = spawnSync(program, args, {
        // Cargo writes target boundaries to stderr and libtest rows to stdout.
        stdio: ['ignore', fds[0], capture === 'ordered' ? fds[0] : fds[1]],
        env: { ...process.env, NO_COLOR: '1', FORCE_COLOR: undefined, CARGO_NET_OFFLINE: 'true' },
      });
      log.write('\n[' + program + ' · ' + (child.signal ?? child.status ?? 'launch error') + ']');
      const out = copy(fds[0], 'stdout', log, limit);
      const err = copy(fds[1], 'stderr', log, limit);
      if (child.error) throw child.error;
      if (child.status !== 0) {
        throw new NativeFailure(program + ' exited ' + (child.signal ?? child.status) +
          '\n' + out.excerpt + '\n' + err.excerpt, child.status, child.signal);
      }
      if (out.size > limit) throw new Error('Native stdout exceeds the ' + limit + ' byte parser limit. See ' + log.ref);
      return out.text;
    } finally {
      for (const fd of fds) closeSync(fd);
      removeScratch(root);
    }
  };
}
