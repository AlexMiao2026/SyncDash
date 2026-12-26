import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import test from 'node:test';

const directory = new URL('../../tests/fixtures/recorded/', import.meta.url);
const pathAlias = /^p\d{4}(?:\/p\d{4})*$/;
const digestAlias = /^~?0{56}[0-9a-f]{8}$/;
const jobAlias = /^job-\d{2}$/;
const rootAlias = /^\/(source|target)$/;
const fixture = /^fixture$/;
const strings = new Map<string, RegExp>(Object.entries({
  path: pathAlias, from: pathAlias, unread_paths: pathAlias,
  source_unread_paths: pathAlias, target_unread_paths: pathAlias,
  root: rootAlias, display_root: rootAlias, source_root: rootAlias, target_root: rootAlias,
  host: fixture, protocol: fixture, source_host: fixture, target_host: fixture,
  digest: digestAlias, hash: digestAlias,
  job: jobAlias, job_name: jobAlias,
  job_id: /^20{23}[0-9a-f]{8}$/, record_id: /^10{23}[0-9a-f]{8}$/,
  run_id: /^20000101-000000-run-\d{3}$/, file_name: /^detail-\d{3}\.jsonl$/,
  action: /^(copy|update|move|delete|delete_dir|conflict)$/,
  kind: /^(apply|compare|directory|file|full_blake3|sampled_blake3|unreadable|snapshot|plan|legacy_file|registered|summary_only)$/,
  mode: /^mirror$/, conflict: /^report$/, side: /^target$/, evidence: /^sampled$/,
  os: /^test$/, name_rules: /^(windows|posix)$/, medium: /^fixed_disk$/,
  reason: /^(only-in-source|gone-from-source|dir-gone-from-source|differs-master-wins|move-detected-by-hash|rename-detected-by-hash|evidence-unavailable \(content unreadable on one side\))$/,
}));

const fields = new Set([...strings.keys(), ...`
  bytes cancelled case_insensitive compare_options conflict_count dataless_files degraded
  detail done dst duration_ms elapsed_ms entries entry_count errors excluded_dirs excluded_files
  file_system_id finished generated_at_ms header icloud_stub_samples icloud_stubs identical_bytes
  identical_count identity max_conflicts metas mtime_ms mtime_precision_ms mtime_window_ms
  observation op_count ops ops_found plan previous_identities scanned_at_ms schema size skipped
  skipped_symlinks source src subject sync_mode target target_index ts_ms vfs walk_err_samples
  walk_errors warnings binding artifacts source_entries source_excluded source_icloud_stubs
  source_icloud_stub_samples source_unread_entries source_walk_errors source_walk_err_samples
  target_entries target_excluded target_icloud_stubs target_icloud_stub_samples
  target_unread_entries target_walk_errors target_walk_err_samples
`.trim().split(/\s+/)]);

// A failed privacy check must not print the rejected value in the test log.
function sanitized(value: unknown, key: string): boolean {
  if (typeof value === 'string') return strings.get(key)?.test(value) === true;
  if (typeof value === 'number') {
    if (!Number.isSafeInteger(value) || value < 0) return false;
    if (key === 'bytes' || key === 'elapsed_ms') return value === 0 || Number.isInteger(Math.log2(value));
    if (key === 'ts_ms') return value % 1000 === 0 && value < 1_000_000;
    if (key.endsWith('_at_ms')) return value === 0;
    if (key === 'mtime_ms') return value < 1_000_000_000;
    return true;
  }
  if (Array.isArray(value)) return value.every((item) => sanitized(item, key));
  if (value && typeof value === 'object') {
    return Object.entries(value).every(([field, item]) => fields.has(field) && sanitized(item, field));
  }
  return value === null || typeof value === 'boolean';
}

test('recorded fixtures contain only synthetic identifiers, times and allowlisted text', () => {
  const files = readdirSync(directory).filter((name) => !name.startsWith('.'));
  assert.equal(files.length, 5);
  for (const file of files) {
    assert.ok(/^(windows|macos)-(mirror|unreadable|conflicts|legacy|history)\.(ndjson|json)$/.test(file));
    const text = readFileSync(new URL(file, directory), 'utf8');
    const rows = file.endsWith('.ndjson') ? text.trimEnd().split(/\r?\n/) : [text];
    for (const row of rows) {
      let record: unknown;
      try {
        record = JSON.parse(row);
      } catch {
        assert.fail(`Invalid JSON in ${file}`);
      }
      assert.ok(sanitized(record, ''), `Unexpected data in ${file}`);
    }
  }
});

test('privacy check rejects raw values even when nested inside a valid record', () => {
  for (const record of [
    { path: 'p0001/report.txt' }, { digest: 'a'.repeat(64) }, { mtime_ms: 1_700_000_000_000 },
    { subject: { job_name: 'original' } }, { walk_err_samples: ['diagnostic'] },
    { reason: 'only-in-source (original)' }, { 'private-name.txt': 1 },
  ]) {
    assert.equal(sanitized({ entries: [record] }, ''), false);
  }
});
