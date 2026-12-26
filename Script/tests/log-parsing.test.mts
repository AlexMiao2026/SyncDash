import assert from 'node:assert/strict';
import test from 'node:test';

import { parseLogArtifactLine } from '#core/domain/runs/logs.ts';

test('legacy text remains visible while malformed JSON is explicit', () => {
  assert.deepEqual(parseLogArtifactLine('old plain-text event', 'run'), {
    timestampMs: 0,
    level: 'info',
    scope: 'legacy',
    message: 'old plain-text event',
    searchText: 'old plain-text event',
  });

  const malformed = parseLogArtifactLine('{"kind":"log"', 'run');
  assert.equal(malformed.level, 'error');
  assert.equal(malformed.scope, 'parse');
  assert.match(malformed.message, /^Malformed JSON log record:/);
});

test('unknown log levels become an explicit malformed-record row', () => {
  const parsed = parseLogArtifactLine(
    JSON.stringify({ kind: 'log', ts_ms: 9, level: 'fatal', scope: 'engine', message: 'x' }),
    'run',
  );
  assert.equal(parsed.level, 'error');
  assert.equal(parsed.scope, 'parse');
  assert.match(parsed.message, /not a supported log level/);
});

test('non-object JSON records produce a visible parse error', () => {
  const parsed = parseLogArtifactLine('null', 'items');
  assert.equal(parsed.level, 'error');
  assert.match(parsed.message, /must be a JSON object/);
});

test('unknown event kinds and structurally invalid numeric fields fail visibly', () => {
  const unknown = parseLogArtifactLine(JSON.stringify({ kind: 'mystery', ts_ms: 1 }), 'run');
  assert.equal(unknown.level, 'error');
  assert.match(unknown.message, /unsupported event kind/);

  const unsafe = parseLogArtifactLine(JSON.stringify({
    kind: 'summary',
    ts_ms: 1,
    done: -1,
    skipped: 0,
    errors: 0,
    bytes_done: 0,
    elapsed_ms: 0,
    paused_ms: 0,
    cancelled: false,
  }), 'run');
  assert.equal(unsafe.level, 'error');
  assert.match(unsafe.message, /non-negative safe integer/);
});

test('run history decodes SSH retry, recovery and large file results without rounding offsets', () => {
  const parse = (fields: Record<string, unknown>) => parseLogArtifactLine(
    JSON.stringify({ ts_ms: 23, side: 'target', ...fields }), 'run',
  );
  const event = {
    kind: 'transfer', direction: 'upload', state: 'complete', path: 'mix #4',
    position: 50_000_000_000, size: 50_000_000_000, payload: 4_194_304,
    reused: 38_000_000_000, resumed_at: 11_995_805_696,
  };
  assert.equal(parse(event).level, 'info');
  assert.match(parse(event).message, /4.0 MiB payload.*reused.*11,995,805,696/);
  assert.equal(parse({ ...event, state: 'failed' }).level, 'error');
  assert.equal(parse({ ...event, state: 'stopped' }).level, 'warn');
  assert.equal(parse({ ...event, resumed_at: -3 }).scope, 'parse');
  assert.equal(parse({ ...event, reused: event.size }).scope, 'parse');
  assert.equal(parse({ ...event, position: 0 }).scope, 'parse');
  const retry = { kind: 'ssh_reconnect', attempt: 3 };
  assert.match(parse({ ...retry, delay_ms: 2500 }).message, /Retry 3 after 2,500 ms/);
  assert.match(parse({ ...retry, delay_ms: null }).message, /SSH reconnected/);
  assert.equal(parse(retry).scope, 'parse');
});
