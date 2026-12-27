import assert from 'node:assert/strict';
import { readFile, readdir } from 'node:fs/promises';
import { join } from 'node:path';
import test from 'node:test';
import { build } from 'vite';

import { repositoryRoot } from './tree.mts';

async function assets(dir: string, prefix = ''): Promise<string[]> {
  const files: string[] = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const name = prefix + entry.name;
    if (entry.isDirectory()) files.push(...await assets(join(dir, entry.name), name + '/'));
    else {
      assert.ok(entry.isFile(), 'Unexpected link or special file in dist: ' + name);
      if (entry.name !== '.DS_Store') files.push(name);
    }
  }
  return files;
}

test('committed desktop and progress webviews match a fresh in-memory Vite build', async () => {
  const dir = join(repositoryRoot, 'dist');
  const result = await build({ root: repositoryRoot, logLevel: 'silent', mode: 'production',
    build: { write: false, watch: null } });
  const files = (Array.isArray(result) ? result : [result]).flatMap(bundle => {
    if (!('output' in bundle)) throw new Error('Expected one-shot Vite output');
    return bundle.output;
  });
  const names = files.map(file => file.fileName).sort();
  for (const page of ['index.html', 'progress.html']) assert.ok(names.includes(page), page);
  assert.deepEqual((await assets(dir)).sort(), names, 'Refresh the complete dist/ with npm run build');
  for (const file of files) {
    const generated = Buffer.from(file.type === 'chunk' ? file.code : file.source);
    assert.ok(generated.equals(await readFile(join(dir, file.fileName))),
      'Stale dist/' + file.fileName + '. Run npm run build before delivery.');
  }
});
