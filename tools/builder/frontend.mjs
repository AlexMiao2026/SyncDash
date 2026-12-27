// Builder's adapter already records Tauri hooks. Standalone asset refreshes own their run.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { constants } from 'node:os';
import { Run } from '../../Script/testing/run-history.mjs';

const [stage, ...args] = process.argv.slice(2);
if (!['dev', 'build'].includes(stage)) throw new Error('Expected dev or build');
if (args.some(arg => ['--plan', '--dry-run', '--preview', '--list'].includes(arg))) {
  console.log(stage === 'dev' ? 'Vite development server' : 'Vite frontend build');
} else {
  // Vite 6 only exits for --version on the root command. Drop positional arguments too.
  const version = args.some(arg => ['--version', '-v', '-V'].includes(arg));
  const help = args.some(arg => ['--help', '-h'].includes(arg));
  const command = stage === 'build' ? ['build'] : [];
  const viteArgs = version ? ['--version'] : [...command, ...(help ? ['--help'] : args)];
  const parent = /^[A-Za-z0-9_-]{1,96}$/.test(process.env.RUN_HISTORY_PARENT_ID ?? '');
  const run = parent || version || help ? undefined : new Run(process.cwd(), 'syncdash', {
    kind: 'build', stage, target: 'frontend',
  });
  if (run) console.log('Frontend run', run.runId);
  const child = spawn(process.execPath, [
    'node_modules/vite/bin/vite.js', ...viteArgs,
  ], { stdio: 'inherit' });
  const interrupt = () => child.kill('SIGINT');
  const terminate = () => child.kill('SIGTERM');
  process.once('SIGINT', interrupt);
  process.once('SIGTERM', terminate);
  try {
    const [code, signal] = await once(child, 'exit');
    const exitCode = signal ? 128 + constants.signals[signal] : code;
    run?.finish(signal || [130, 143].includes(code) ? 'cancelled' : code === 0 ? 'passed' : 'failed', { exitCode });
    process.exitCode = exitCode;
  } catch (error) {
    run?.finish('failed', { exitCode: 1 });
    throw error;
  } finally {
    process.off('SIGINT', interrupt);
    process.off('SIGTERM', terminate);
  }
}
