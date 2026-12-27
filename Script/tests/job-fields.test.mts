import assert from 'node:assert/strict';
import test from 'node:test';

import { formToJob, jobToForm } from '#core/domain/jobs/formSchema.ts';
import type { Job } from '#core/types/generated/Job.ts';

function job(): Job {
  return {
    schema: 5,
    shared_history: false,
    mode: 'mirror',
    source: '/source',
    targets: ['/target'],
    rigor: 'standard',
    evidence: 'sampled',
    use_cache: false,
    escalate: true,
    verify_writes: true,
    autoscan_interval_secs: 30,
    autoscan_auto_apply: false,
  } as unknown as Job;
}

test('job form writes only the canonical target list', () => {
  const base = job();
  const values = jobToForm(base, 'Photos');
  values.targets = ' /backup-one \n\n /backup-two ';
  const result = formToJob(values, base);
  assert.ok(!('error' in result));
  assert.deepEqual(result.job.targets, ['/backup-one', '/backup-two']);
  assert.equal('target' in result.job, false);
  assert.equal(result.job.autoscan_interval_secs, 30);
});

test('job form refuses an empty target list before IPC', () => {
  const base = job();
  const values = jobToForm(base, 'Photos');
  values.targets = ' \n ';
  const result = formToJob(values, base);
  assert.deepEqual(result, {
    error: 'At least one target root is required',
    field: 'targets',
  });
});

test('job form preserves remote folder case and OpenSSH options through editing', () => {
  const base = job();
  base.source = 'ssh://studio/srv/Audio';
  base.targets = ['ssh://Alice@host:2222/srv/Archive|timeout=45', '/Volumes/Audio'];
  const result = formToJob(jobToForm(base, 'Audio'), base);
  assert.ok(!('error' in result));
  assert.equal(result.job.source, base.source);
  assert.deepEqual(result.job.targets, base.targets);
});

test('SSH block updates preserve opt-in settings and a Windows drive root', () => {
  const base = job();
  base.targets = ['ssh://win/D:/Session 12|timeout=60|blocks'];
  base.delta = true;
  const result = formToJob(jobToForm(base, 'Windows edits'), base);
  assert.ok(!('error' in result));
  assert.equal(result.job.delta, true);
  assert.deepEqual(result.job.targets, base.targets);
});

test('shared history is opt-in and a saved selection survives reopening the editor', () => {
  const base = { ...job(), mode: 'sync', archive: '/local/new.jsonl' };
  delete base.shared_history;
  const form = jobToForm(base, 'Audio');
  assert.equal(form.shared_history, false);
  form.shared_history = true;
  const result = formToJob(form, base);
  assert.ok('job' in result);
  assert.equal(result.job.shared_history, true);
  assert.equal(jobToForm(result.job, result.name).shared_history, true);
});
