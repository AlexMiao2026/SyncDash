// npm and the selector execute the same leaf commands under their own single history record.
type Command = [name: string, program: string, ...args: string[]];
const node = process.execPath;
const jobs = Number(process.env.BUILDER_CORES ?? 4);
if (!Number.isSafeInteger(jobs) || jobs < 1) throw new Error('Invalid Builder core budget');
export const nodeConcurrency = `--test-concurrency=${Math.min(4, jobs)}`;
const frontend = [node, '--experimental-strip-types', '--disable-warning=ExperimentalWarning',
  '--test', nodeConcurrency] as const;
const rust: Command = ['Rust unit tests', 'cargo', 'test', '--workspace', '--quiet', '--lib', '--bins'];
const behavior: Command = ['Node behavior tests', ...frontend, 'Script/tests/*.test.mts'];
const audits: Command = ['Node policy audits', ...frontend, 'Script/audits/*.audit.mts'];
const bindings: Command = ['Check generated bindings', node, 'Script/gen-types.mjs', '--check'];

export const suites = {
  typecheck: [['TypeScript', node, 'node_modules/typescript/bin/tsc', '--noEmit']],
  'gen:types': [['Generate bindings', node, 'Script/gen-types.mjs']],
  'gen:types:check': [bindings],
  'check:cross': [['Cross-target checks', node, 'Script/check-cross.mjs']],
  test: [rust, behavior],
  'test:rust': [rust],
  'test:recorded': [
    ['Rust recorded tests', 'cargo', 'test', '--workspace', '--lib', '--bins', '::recorded::'],
    ['Node recorded tests', node, '--experimental-strip-types', '--test',
      'Script/tests/recorded-privacy.test.mts', 'Script/tests/recorded-compare.test.mts'],
  ],
  'test:integration': [['Rust integration tests', 'cargo', 'test', '--quiet',
    '--test', 'apply_ops', '--test', 'pack_roundtrip', '--test', 'version_restore']],
  'test:frontend': [behavior],
  'test:frontend:audit': [audits],
  'test:all': [
    bindings,
    ['Rust workspace tests', 'cargo', 'test', '--workspace', '--locked', '--color', 'never', '--', '--format', 'pretty'],
    behavior, audits,
  ],
} satisfies Record<string, Command[]>;
