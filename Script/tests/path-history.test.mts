import assert from 'node:assert/strict';
import test from 'node:test';

import { firstLocalPath, isLocalPathSuggestion } from '#core/domain/paths/pathSuggestions.ts';
import {
  addPathToHistory,
  loadPathHistory,
  savePathHistory,
} from '#core/infrastructure/preferences/pathHistory.ts';
import { denyingStorage, memoryStorage } from './preferenceStorageDouble.mts';

test('path history validates, normalizes, deduplicates, and bounds persisted input', () => {
  const storage = memoryStorage({
    'sd.path-history.v1': JSON.stringify([
      ' /One ',
      '/one',
      '',
      ...Array.from({ length: 20 }, (_, index) => `/p${index}`),
    ]),
  });
  const loaded = loadPathHistory(storage);
  assert.equal(loaded.warning, null);
  assert.equal(loaded.paths.length, 12);
  assert.equal(loaded.paths[0], '/One');
});

test('path history updates are stable and storage failures are visible', () => {
  assert.deepEqual(addPathToHistory(['/a', '/b'], ' /B '), ['/B', '/a']);
  const denied = denyingStorage('denied');
  assert.match(loadPathHistory(denied).warning ?? '', /denied/);
  assert.match(savePathHistory(denied, ['/a']) ?? '', /denied/);
});

test('history preserves case-sensitive SSH accounts and remote folders across reloads', () => {
  const paths = [
    'ssh://alice@studio/srv/Audio',
    'ssh://alice@studio/srv/audio',
    'ssh://Alice@studio/srv/Audio',
  ];
  const updated = addPathToHistory(paths, paths[1]);
  assert.deepEqual(updated, [paths[1], paths[0], paths[2]]);
  const storage = memoryStorage({});
  assert.equal(savePathHistory(storage, updated), null);
  assert.deepEqual(loadPathHistory(storage).paths, updated);
});

test('native pickers and archive suggestions retain local paths and skip protocol URLs', () => {
  const remote = [
    'ssh://studio/srv/Audio', 'SFTP://alice@host/data', 'peer://host/data|mount=/mnt/data',
    'smb://nas/docs', 'unknown+scheme://host/data', 'ssh://',
  ];
  const local = ['/local', 'C://Backup', 'D:\\Backup', '\\\\server\\share', 'relative/folder'];
  assert.deepEqual([...remote, '', ...local].filter(isLocalPathSuggestion), local);
  assert.equal(firstLocalPath(remote.join('\n')), undefined);
  assert.equal(firstLocalPath('  ssh://cloud/data  \n\n  /Volumes/Local  \n /other'), '/Volumes/Local');
  assert.equal(firstLocalPath(' \n '), undefined);
});
