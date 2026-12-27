import { resolve } from 'node:path';
import { runAlias } from './test-alias.mjs';

const node = process.execPath;
const npm = process.env.npm_execpath;
const alias = process.env.npm_lifecycle_event;
const script = name => [name, node, npm, 'run', name, '--'];
const frontend = [node, '--experimental-strip-types', '--disable-warning=ExperimentalWarning',
  '--test', '--test-concurrency=4'];
const suites = {
  test: [script('test:rust'), script('test:frontend')],
  'test:rust': [['Rust unit tests', 'cargo', 'test', '--workspace', '--quiet', '--lib', '--bins']],
  'test:recorded': [
    ['Rust recorded tests', 'cargo', 'test', '--workspace', '--lib', '--bins', '::recorded::'],
    ['Node recorded tests', node, '--experimental-strip-types', '--test',
      'Script/tests/recorded-privacy.test.mts', 'Script/tests/recorded-compare.test.mts'],
  ],
  'test:integration': [['Rust integration tests', 'cargo', 'test', '--quiet',
    '--test', 'apply_ops', '--test', 'pack_roundtrip', '--test', 'version_restore']],
  'test:frontend': [['Node behavior tests', ...frontend, 'Script/tests/*.test.mts']],
  'test:frontend:audit': [['Node policy audits', ...frontend, 'Script/audits/*.audit.mts']],
  'test:all': [
    script('gen:types:check'),
    ['Rust workspace tests', 'cargo', 'test', '--workspace', '--quiet', '--', '--format', 'pretty'],
    script('test:frontend'), script('test:frontend:audit'),
  ],
};
if (!npm || !Object.hasOwn(suites, alias)) throw new Error('Use a package test script');
process.exitCode = await runAlias(resolve(import.meta.dirname, '../..'), 'syncdash', alias, suites[alias]);
