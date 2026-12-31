import assert from 'node:assert/strict';
import test from 'node:test';

import {
  applyRigorPresetDefaults, compareRigorSummary, detectRigor, formToJob,
  JOB_FORM_FIELDS, jobToForm, RIGOR_PRESETS,
} from '#core/domain/jobs/formSchema.ts';
import type { Job } from '#core/types/generated/Job.ts';
import { RIGOR_DEFAULTS } from '#core/types/generated/rigorPresets.ts';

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

test('all Rust rigor choices survive editing, including custom with no details', () => {
  const choices = JOB_FORM_FIELDS.find((field) => field.key === 'rigor')?.opts;
  assert.deepEqual(choices, ['quick', 'fast', 'balanced', 'standard', 'paranoid', 'custom']);
  assert.equal(RIGOR_PRESETS.custom, undefined, 'selecting custom must preserve current values');
  for (const [rigor, settings] of Object.entries(RIGOR_DEFAULTS)) {
    const base = { ...job(), rigor, evidence: null, use_cache: null, escalate: null, verify_writes: null };
    const result = formToJob(jobToForm(applyRigorPresetDefaults(base), 'Local'), base);
    assert.ok('job' in result);
    const { evidence, use_cache, escalate, verify_writes } = result.job;
    assert.deepEqual({ evidence, use_cache, escalate, verify_writes }, settings);
    assert.equal(result.job.rigor, rigor);
    assert.equal(detectRigor(settings.evidence, settings.use_cache, settings.escalate, settings.verify_writes),
      rigor === 'custom' ? 'standard' : rigor);
    const summary = compareRigorSummary({ rigor, rigor_resolved: settings, shared_history: false, delta: false, is_peer_job: false });
    assert.equal(summary.includes('verify after write'), settings.verify_writes);
    assert.equal(summary.includes('full hash'), settings.evidence === 'full');
    assert.equal(summary.includes('uses cache'), settings.use_cache);
    assert.equal(summary.includes('escalate on divergence'), settings.escalate);
  }
});

test('explicit weak evidence and false verification override paranoid through save and Compare', () => {
  const base = { ...job(), rigor: 'paranoid', evidence: 'none', use_cache: null, escalate: null, verify_writes: false };
  const result = formToJob(jobToForm(applyRigorPresetDefaults(base), 'Local'), base);
  assert.ok('job' in result);
  const settings = { ...RIGOR_PRESETS.paranoid, evidence: 'none', verify_writes: false };
  assert.equal(result.job.rigor, 'paranoid');
  assert.deepEqual(applyRigorPresetDefaults(result.job), { ...result.job, ...settings });
  const input = { rigor: 'paranoid', rigor_resolved: settings, shared_history: false, delta: false, is_peer_job: false };
  assert.equal(compareRigorSummary(input), 'paranoid with overrides · size and time only · write verification off');
  assert.match(compareRigorSummary({ ...input, shared_history: true }), /Shared history requires full scans without cache/);
  assert.match(compareRigorSummary({ ...input, delta: true }), /may require full scans/);
});

test('peer Compare skips local escalation and distinguishes pushed copies from mounted pulls', () => {
  const local = { rigor: 'fast', rigor_resolved: RIGOR_PRESETS.fast, shared_history: false, delta: false, is_peer_job: false };
  assert.match(compareRigorSummary(local), /escalate on divergence · write verification off/);
  const peer = { ...local, is_peer_job: true };
  assert.equal(compareRigorSummary(peer),
    'fast · sampled digest · uses cache · no escalation · peer pushes always verified · mounted pull verification off');
  const verified = { ...peer, delta: true, rigor_resolved: { ...peer.rigor_resolved, verify_writes: true } };
  assert.equal(compareRigorSummary(verified),
    'fast with overrides · sampled digest · uses cache · no escalation · peer pushes always verified · mounted pull verification on');
});

test('custom displays the configured details and omits inapplicable escalation', () => {
  const rigor_resolved = { evidence: 'full', use_cache: true, escalate: true, verify_writes: false };
  const summary = compareRigorSummary({ rigor: 'custom', rigor_resolved, shared_history: false, delta: false, is_peer_job: false });
  assert.equal(summary, 'custom · full hash · uses cache · write verification off');
});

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
