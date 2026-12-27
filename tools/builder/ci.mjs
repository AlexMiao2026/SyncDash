// GitHub supplies the temporary script path for each Linux CLI step.
import { spawnSync } from 'node:child_process';
import { Run } from '../../Script/testing/run-history.mjs';

const [stage, script] = process.argv.slice(2);
if (!['build', 'smoke', 'package'].includes(stage) || !script) throw new Error('Expected a Linux CLI step');
const run = new Run(process.cwd(), 'syncdash', {
  kind: stage === 'smoke' ? 'test' : 'build', stage, target: 'linux-cli',
  revision: { commit: process.env.GITHUB_SHA },
});
const result = spawnSync('bash', ['--noprofile', '--norc', '-eo', 'pipefail', script], { stdio: 'inherit' });
const status = result.signal ? 'cancelled' : result.status === 0 ? 'passed' : 'failed';
run.finish(status, { exitCode: result.status });
console.log('SyncDash Linux CLI', stage, run.runId, status);
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
