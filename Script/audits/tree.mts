import type { Dirent } from 'node:fs';
import { readdir, readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const repositoryRoot = fileURLToPath(new URL('../..', import.meta.url));

async function entriesUnder(root: string): Promise<Dirent[]> {
  return readdir(root, { recursive: true, withFileTypes: true });
}

function absolutePath(entry: Dirent): string {
  return join(entry.parentPath, entry.name);
}

export async function directoriesUnder(root: string): Promise<string[]> {
  return (await entriesUnder(root)).filter((entry) => entry.isDirectory()).map(absolutePath);
}

/** Match against base names at every depth. */
export async function filesUnder(
  root: string,
  matches: (name: string) => boolean,
): Promise<string[]> {
  return (await entriesUnder(root))
    .filter((entry) => entry.isFile() && matches(entry.name))
    .map(absolutePath);
}

/** Join matching files for tree-wide assertions that do not need file identity. */
export async function textUnder(
  root: string,
  matches: (name: string) => boolean,
): Promise<string> {
  const paths = await filesUnder(root, matches);
  const contents = await Promise.all(paths.map((path) => readFile(path, 'utf8')));
  return contents.join('\n');
}
