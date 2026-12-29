// Opt in with an existing Playwright installation. See docs/local-development.md.
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { test, before, after } = require('node:test');
const { chromium } = require('playwright');

const origin = 'http://syncdash.invalid';
const dist = join(__dirname, '../../dist');
const fixture = ['../../design/workspace-sample.js', 'desktop-fixture.js']
  .map(file => readFileSync(join(__dirname, file), 'utf8')).join('\n');
let browser;

before(async () => {
  browser = await chromium.launch({ channel: process.platform === 'win32' ? 'msedge' : 'chrome' });
});
after(async () => { await browser?.close(); });

async function open(t, view, state, width, height, theme, sampleSetup = '') {
  const page = await browser.newPage({
    viewport: { width, height }, colorScheme: theme, reducedMotion: 'reduce', serviceWorkers: 'block',
  });
  const errors = [];
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  page.setDefaultTimeout(5000);
  page.on('pageerror', error => errors.push(error.message));
  await page.addInitScript({ content: fixture + '\n' + sampleSetup });
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin || !/^\/(index\.html|progress\.html|assets\/[\w.-]+\.(js|css))$/.test(url.pathname)) {
      errors.push(url.href);
      return route.abort();
    }
    return route.fulfill({ path: join(dist, url.pathname) });
  });
  await page.goto(`${origin}/${view}.html?state=${state}&launch_id=1`);
  return page;
}

async function checkLayout(page, selector) {
  const errors = await page.locator(selector).evaluateAll(elements => {
    const issues = [];
    for (const el of elements) {
      if (!el.offsetWidth) continue;
      const rect = el.getBoundingClientRect();
      if (rect.left < -1 || rect.right > innerWidth + 1 || el.scrollWidth > el.clientWidth + 1) {
        issues.push(el.className + ' overflows horizontally');
      }
      if (rect.bottom > innerHeight + 1) issues.push(el.className + ' extends below the window');
    }
    for (const el of document.querySelectorAll('body *')) {
      if (el.getClientRects().length && parseFloat(getComputedStyle(el).fontSize) < 11
        && [...el.childNodes].some(node => node.nodeType === Node.TEXT_NODE && node.textContent.trim())) {
        issues.push(el.className + ' has small text');
      }
    }
    return issues;
  });
  assert.deepEqual(errors, []);
}

const workspace = '.app, .main, .toolbar, .pathline, .result-bar, .run-scope-head, .run-scope-body, .status';
for (const theme of ['dark', 'light']) {
  for (const [width, height] of [[1280, 760], [860, 560]]) {
    test(`Workspace at ${width} × ${height} in ${theme}`, async t => {
      const page = await open(t, 'index', 'review', width, height, theme);
      await page.locator('.job-select').first().click();
      await page.waitForSelector('.plan-table-body tr');
      await page.waitForSelector('.vok');
      await page.click('.run-scope-toggle[aria-expanded=false]');
      await page.waitForSelector('.run-scope-body');
      await checkLayout(page, workspace);
      assert.ok(await page.locator('.mode-btn').isEnabled());
      const selected = page.locator('.result-bar-scope-count-selected dd');
      assert.equal(await selected.textContent(), '11');
      await page.click('.result-bar-folder-fold');
      assert.equal(await selected.textContent(), '11');
      await page.click('.run-scope-facet.result-type-update');
      await page.waitForFunction(() => document.querySelector('.result-bar-scope-count-selected dd')?.textContent === '3');
      await page.getByRole('button', { name: 'Hide jobs' }).click();
      assert.equal(await page.locator('.sidebar').isVisible(), false);
      assert.equal(await selected.textContent(), '3');
      await page.getByRole('button', { name: 'Show jobs' }).click();
      await page.locator('.sort-button').first().click();
      assert.equal(await selected.textContent(), '3');
      await page.getByRole('tab', { name: /Identical/ }).click();
      await page.waitForSelector('.identical-results-table tbody tr');
      assert.equal(await page.locator('.mode-btn').isDisabled(), true);
      await page.getByRole('tab', { name: /Differences/ }).click();
      assert.equal(await selected.textContent(), '3');
      await page.locator('.job-select').nth(1).click();
      await page.selectOption('.target-sel', '1');
      await page.waitForFunction(() => document.querySelector('[data-root="target"]')?.value === '/Volumes/Secondary');
      await checkLayout(page, workspace);
      await page.locator('.job-select').nth(2).click();
      await page.getByText(/Compare checks the connection and directory/).waitFor();
      assert.equal(await page.locator('[data-root="target"]').inputValue(), 'ssh://studio/srv/Audio');
      assert.equal(await page.locator('.pwarn .vwarn').count(), 0);
      await checkLayout(page, workspace);
    });
  }

  for (const state of ['paired', 'paired-paused']) {
    test('Concurrent SSH transfers at narrow zoom in ' + theme + ' · ' + state, async t => {
      const page = await open(t, 'progress', state, 330, 285, theme);
      const summaries = page.locator('.transfer summary');
      await summaries.nth(1).waitFor();
      assert.equal(await summaries.count(), 2);
      assert.match(await summaries.first().innerText(), /Upload/);
      assert.match(await summaries.last().innerText(), /Download/);
      assert.deepEqual(await page.locator('.transfer-state').allTextContents(),
        state === 'paired' ? ['Verifying', 'Matching blocks'] : ['Paused', 'Paused']);
      assert.equal(await page.locator('.transfer-speed').count(), 0);
      for (const summary of await summaries.all()) {
        await summary.focus();
        await page.keyboard.press('Space');
      }
      assert.equal(await page.locator('.transfer[open]').count(), 2);
      assert.match(await page.locator('.transfer-detail').first().innerText(), /Sent 4.0 MiB/);
      assert.match(await page.locator('.transfer-detail').last().innerText(), /\u7247\u6bb5 #9.bin/);
      assert.ok(await page.locator('.btn-stop').isEnabled());
      if (state === 'paired-paused') assert.match(await page.locator('.controls').innerText(), /Continue/);
      await checkLayout(page, '.pwin, .run-details, .controls');
    });
  }

  for (const [width, height] of [[620, 500], [440, 380]]) {
    for (const state of ['resumed', 'reconnecting']) {
      test('SSH ' + state + ' at ' + width + ' × ' + height + ' in ' + theme, async t => {
        const page = await open(t, 'progress', state, width, height, theme);
        const summary = page.locator('.transfer summary');
        await summary.waitFor();
        assert.match(await summary.innerText(), /Download/);
        assert.equal(await summary.locator('progress').getAttribute('value'), '12000000000');
        if (state === 'resumed') {
          assert.match(await summary.locator('.transfer-speed').innerText(), /26.00 MiB\/s · 3:10 left/);
        } else {
          assert.equal(await summary.locator('.transfer-speed').count(), 0);
          assert.match(await page.locator('.reconnect-note').innerText(), /Retry 4/);
          assert.match(await summary.innerText(), /Reconnecting/);
        }
        // The full checkpoint was just restored. The cumulative data graph
        // must wait for fresh progress before displaying a throughput rate.
        assert.equal(await page.locator('.grate').first().innerText(), '—');
        await checkLayout(page, '.pwin, .transfers, .transfer, .run-details, .controls');
        await summary.focus();
        await page.keyboard.press('Enter');
        const detail = page.locator('.transfer-detail');
        await detail.waitFor();
        assert.match(await detail.innerText(), /Received 126.0 MiB/);
        assert.match(await detail.innerText(), /Reused 1.7 GiB/);
        assert.match(await detail.innerText(), /Resumed at byte 10,000,000,000/);
        assert.ok(await page.locator('.btn-stop').isEnabled());
        assert.ok(await page.locator('.controls .btn').first().isEnabled());
        await checkLayout(page, '.transfer-detail, .controls');
      });
    }
    for (const state of ['running', 'paused', 'failed', 'done']) {
      test(`Progress ${state} at ${width} × ${height} in ${theme}`, async t => {
        const page = await open(t, 'progress', state, width, height, theme);
        await page.waitForSelector('.pwin.applying canvas');
        if (state === 'failed') {
          await page.click('.errhead');
          await page.waitForSelector('.errlist .erow');
        }
        const terminal = state === 'failed' || state === 'done';
        assert.equal(await page.locator('.btn-stop').isDisabled(), terminal);
        assert.equal(await page.locator('.controls .btn').first().isDisabled(), terminal);
        if (state === 'paused') assert.match(await page.locator('.controls').innerText(), /Continue/);
        assert.equal(await page.locator('.gwrap canvas').count(), 2);
        await checkLayout(page, '.pwin, .phead, .run-details, .errsec, .controls');
      });
    }
  }
}

test('Folder navigation keeps offscreen destinations visible and selects the exact subtree', async t => {
  const page = await open(t, 'index', 'review', 860, 560, 'light', `
    workspaceSample.differences = Array.from({ length: 400 }, (_, i) =>
      ['Folder ' + i + '/Child/file.txt', i % 2 ? 'copy' : 'move', 1, 'old.txt']);
  `);
  await page.locator('.job-select').first().click();
  await page.click('.run-scope-toggle[aria-expanded=false]');
  const tree = page.getByRole('tree', { name: 'Folder Scopes' });
  await tree.getByRole('treeitem').first().focus();
  const settle = () => page.evaluate(() => new Promise(resolve =>
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  async function navigate(key, folder) {
    await page.keyboard.press(key);
    // Wait for scroll delivery and a measured frame. A transiently visible row can be pushed
    // offscreen when neighboring rows wrap in the narrow panel.
    await settle();
    await page.waitForFunction(path => {
      const item = document.activeElement;
      if (!item?.getAttribute('aria-label')?.includes('folder scope ' + path + ':')) return false;
      const panel = item.closest('.run-scope-body').getBoundingClientRect();
      const rect = item.getBoundingClientRect();
      return rect.top >= panel.top - 1 && rect.bottom <= panel.bottom + 1;
    }, folder);
    assert.equal(await tree.locator('[tabindex="0"]').count(), 1);
  }
  await navigate('End', 'Folder 399');
  const body = page.locator('.run-scope-body');
  await body.evaluate(panel => { panel.scrollTop = panel.scrollHeight / 2; });
  await settle();
  assert.equal(await tree.locator('[role=treeitem]:focus .run-scope-folder-name').textContent(), 'Folder 399');
  assert.ok(await body.evaluate(panel => panel.scrollTop > 0 && panel.scrollTop < panel.scrollHeight * 0.75));
  await navigate('ArrowUp', 'Folder 398');
  await navigate('ArrowDown', 'Folder 399');
  await navigate('ArrowRight', 'Folder 399');
  await navigate('ArrowRight', 'Folder 399/Child');
  await page.keyboard.press('Enter');
  await page.waitForFunction(() => document.querySelector('.result-bar-scope-count-selected dd')?.textContent === '1');
  await navigate('ArrowLeft', 'Folder 399');
  await navigate('ArrowLeft', 'Folder 399');
  await navigate('Home', 'Folder 0');
  await page.getByRole('button', { name: 'Clear Folder Scope', exact: true }).click();
  await page.waitForFunction(() => document.querySelector('.result-bar-scope-count-selected dd')?.textContent === '400');
});

test('A restored result after restart stays view only', async t => {
  const page = await open(t, 'index', 'expired', 860, 560, 'light');
  await page.locator('.job-select').first().click();
  await page.waitForSelector('.plan-table-body tr');
  await page.waitForSelector('.compare-workspace-notice.view-only');
  assert.equal(await page.locator('.mode-btn').isDisabled(), true);
});

test('An empty registry keeps Compare and review disabled', async t => {
  const page = await open(t, 'index', 'empty', 860, 560, 'dark');
  await page.waitForSelector('.newjob');
  assert.equal(await page.locator('.tb-run .btn:disabled').count(), 2);
  assert.equal(await page.locator('.newjob').isEnabled(), true);
  await checkLayout(page, workspace);
});

test('The selected target stays readable with a long draft at a reduced viewport', async t => {
  const page = await open(t, 'index', 'ready', 688, 448, 'light');
  await page.locator('.job-select').nth(1).click();
  const input = page.getByLabel('Target', { exact: true });
  const path = '/Preview/' + 'a-long-name/'.repeat(32);
  await input.fill(path);
  await page.waitForSelector('.root-draft-row');
  assert.equal(await page.locator('.tb-run .btn:disabled').count(), 2);
  assert.equal(await input.inputValue(), path);
  await input.press('Escape');
  assert.equal(await input.inputValue(), '/Volumes/Backups');
  await checkLayout(page, workspace);
});

const recordProbes = `
  window.probes = [];
  window.historyReads = [];
  const invoke = window.__TAURI_INTERNALS__.invoke;
  window.__TAURI_INTERNALS__.invoke = (command, args) => {
    if (command === 'shared_history') window.historyReads.push([args.offset, args.head]);
    if (command === 'probe_connections' || (command === 'recovery_transfers' && args.check)) {
      window.probes.push(args.check || args.target);
    }
    return invoke(command, args);
  };
`;

for (const [width, height, theme] of [[1280, 760, 'dark'], [860, 560, 'light']]) {
  test('SSH recovery and diagnostics at ' + width + ' in ' + theme, async t => {
    const page = await open(t, 'index', 'inspection', width, height, theme, recordProbes);
    const button = name => page.getByRole('button', { name, exact: true });
    await page.locator('.job-select').first().click();
    await page.locator('.cfgpill').filter({ hasText: 'Shared' }).waitFor({ state: 'attached' });
    await button('Log').click();
    await button('Recovery').click();
    const panel = page.locator('.inspection');
    await panel.getByText('Audio/Session 09.wav').click();
    await panel.locator('details[open]').getByText(/\.syncdash\.tmp/).waitFor();
    assert.match(await panel.innerText(), /24.0 MiB of 64.0 MiB confirmed/);
    assert.equal(await page.evaluate(() => window.probes.length), 0);
    await checkLayout(page, '.logpanel, .lp-head, .inspection');
    await button('Check sizes').click();
    await panel.getByText(/26.0 MiB staged/).first().waitFor();
    await button('Next').click();
    await panel.getByText('Unreadable', { exact: true }).waitFor();
    await button('Previous').click();
    await panel.getByText('Audio/Session 09.wav').waitFor();
    assert.doesNotMatch(await panel.innerText(), /26.0 MiB staged/);
    await button('Connections').click();
    await panel.getByText(/Connection closed/).click();
    await panel.getByText(/Retry after 250 ms/).waitFor();
    await panel.getByText('Reconnected').waitFor();
    await panel.getByText('1 interruption · 1 restored', { exact: true }).waitFor();
    const picker = page.getByRole('combobox', { name: 'Select a run' });
    assert.equal(await picker.getAttribute('title'), await picker.locator('option:checked').textContent());
    if (width >= 1280) assert.ok(await picker.evaluate(element => element.clientWidth) >= 380);
    assert.equal(await page.evaluate(() => window.probes.length), 1);
    await button('Test connection').click();
    await panel.getByText(/Verify the host fingerprint/).waitFor();
    await panel.getByText(/Apply needs hard links/).waitFor();
    await panel.getByText(/Shared history and uploads with fsync/).waitFor();
    await checkLayout(page, '.logpanel, .lp-head, .inspection');
    const target = { job_id: 'studio-0', target_index: 0, config_revision: 'revision-0' };
    assert.deepEqual(await page.evaluate(() => window.probes), [target, target]);
    await page.locator('.job-select').nth(1).click();
    await panel.getByText(/no detailed connection history/).waitFor();
    assert.equal(await button('Test connection').count(), 0);
    assert.doesNotMatch(await panel.innerText(), /fingerprint/);
    await button('Collapse the log panel').click();
    assert.equal(await panel.count(), 0);
  });
}

test('Shared history is read explicitly and pages stay bound to the same version', async t => {
  const page = await open(t, 'index', 'inspection', 860, 560, 'dark', recordProbes);
  const button = name => page.getByRole('button', { name, exact: true });
  await page.locator('.job-select').first().click();
  await button('Log').click();
  await button('History').click();
  await button('Read both folders').waitFor();
  assert.deepEqual(await page.evaluate(() => window.historyReads), []);
  await button('Read both folders').click();
  const panel = page.locator('.inspection');
  await panel.getByText('Version 2 · Windows').click();
  await panel.getByText(/Conflicts at Compare · 2/).waitFor();
  await checkLayout(page, '.lp-head, .logpanel, .inspection');
  await button('Next').click();
  await panel.getByText('Version 1 · macOS').waitFor();
  assert.match(await panel.innerText(), /· 1 file ·/);
  await button('Previous').click();
  await panel.getByText('Version 2 · Windows').waitFor();
  assert.deepEqual(await page.evaluate(() => window.historyReads), [[0, null], [1, 'example'], [0, 'example']]);
  await page.locator('.job-select').nth(1).click();
  await panel.getByText(/enable “Share sync history/).waitFor();
  assert.equal(await button('Read both folders').count(), 0);
});

test('Open job selects the saved recovery target without connecting or running Apply', async t => {
  const page = await open(t, 'index', 'inspection', 1280, 760, 'light', recordProbes);
  const button = name => page.getByRole('button', { name, exact: true });
  await page.locator('.job-select').nth(1).click();
  await button('Log').click();
  await button('Recovery').click();
  await page.getByText('Audio/Session 09.wav').click();
  await button('Open job · Studio library').click();
  await page.locator('.cfgpill').filter({ hasText: 'Shared' }).waitFor({ state: 'attached' });
  assert.equal(await page.locator('.logpanel').count(), 0);
  assert.deepEqual(await page.evaluate(() => window.probes), []);
});

test('A conflict needs a choice, respects scope and reverts to Skip', async t => {
  const page = await open(t, 'index', 'conflicts', 1280, 760, 'dark');
  await page.locator('.job-select').first().click();
  await page.waitForSelector('.vok');
  const choice = page.getByLabel('Resolve Design/Notes.md');
  const selected = page.locator('.result-bar-scope-count-selected dd');
  assert.equal(await choice.inputValue(), '');
  assert.equal(await selected.textContent(), '11');
  await choice.selectOption('keep_both');
  assert.equal(await selected.textContent(), '12');
  await page.click('.run-scope-toggle[aria-expanded=false]');
  await page.click('.run-scope-facet.result-type-conflict');
  assert.equal(await selected.textContent(), '1');
  assert.equal(await choice.inputValue(), 'keep_both');
  assert.match(await choice.getAttribute('aria-description'), /Notes\.sync-conflict-.*-target\.md/);
  assert.equal(await choice.getAttribute('title'), await choice.getAttribute('aria-description'));
  await choice.selectOption('keep_target');
  assert.equal(await selected.textContent(), '1');
  await choice.selectOption('');
  assert.equal(await selected.textContent(), '0');
  await checkLayout(page, workspace);
});

for (const [width, height, theme] of [[1280, 760, 'dark'], [860, 560, 'light']]) {
  test('Storage needs a fresh explicit preview at ' + width + ' in ' + theme, async t => {
    const page = await open(t, 'index', 'inspection', width, height, theme, `
      window.maintenance = [];
      const invoke = window.__TAURI_INTERNALS__.invoke;
      window.__TAURI_INTERNALS__.invoke = (command, args) => {
        if (command === 'inspect_storage' || command === 'maintain_history') window.maintenance.push([command, args]);
        if (command === 'maintain_history') return Promise.resolve();
        return invoke(command, args);
      };`);
    const button = name => page.getByRole('button', { name, exact: true });
    await page.locator('.job-select').first().click();
    await button('Log').click();
    await button('Storage').click();
    assert.deepEqual(await page.evaluate(() => window.maintenance), []);
    await button('Inspect folders').click();
    await page.getByText(/16 older versions/).waitFor();
    await checkLayout(page, '.lp-head, .logpanel, .inspection, .storage-preview');
    assert.ok(await page.locator('.storage-preview .btn').evaluate(el => {
      const box = el.getBoundingClientRect();
      const pane = el.closest('.inspection').getBoundingClientRect();
      return box.top >= pane.top && box.bottom <= pane.bottom;
    }));
    await page.getByText('1 record with a missing stage').click();
    await page.getByText('Audio/Partial.wav').waitFor();
    await checkLayout(page, '.lp-head, .logpanel, .inspection, .storage-grid');
    const keep = page.getByLabel('History versions to keep');
    await keep.fill('1');
    assert.ok(await button('Inspect folders').isDisabled());
    assert.equal(await button('Compact history').count(), 0);
    await keep.fill('10');
    assert.equal(await button('Compact history').count(), 0);
    await keep.fill('4');
    assert.equal(await button('Compact history').count(), 0);
    await button('Inspect folders').click();
    await page.getByText(/22 older versions/).waitFor();
    await button('Compact history').click();
    await page.getByText(/History maintenance complete/).waitFor();
    const target = { job_id: 'studio-0', config_revision: 'revision-0', target_index: 0 };
    assert.deepEqual(await page.evaluate(() => window.maintenance), [
      ['inspect_storage', { target, keep: 10 }], ['inspect_storage', { target, keep: 4 }],
      ['maintain_history', { target, keep: 4, approval: 'verified-4' }],
    ]);
  });
}

test('Verified interruption offers only the reviewed history repair', async t => {
  const page = await open(t, 'index', 'inspection', 860, 560, 'light', `
    window.writes = [];
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === 'maintain_history') {
        window.writes.push(args);
        return;
      }
      const result = await invoke(command, args);
      if (command === 'shared_history') result.repair_needed = true;
      if (command === 'restore_compare' && result.status === 'found') {
        const { plan } = result.workspace;
        plan.ops = [];
        plan.metas = [];
        plan.header.op_count = plan.header.conflict_count = 0;
        plan.header.shared_history = { scope: 'sample', head: 'version-3', source_ledger: 'a', target_ledger: 'b', repair: 'proof' };
      }
      if (command === 'inspect_storage') Object.assign(result.history, {
        repair_side: 'target', eligible: 0, reclaimable_bytes: 0, approval: 'repair-ticket',
      });
      return result;
    };`);
  const button = name => page.getByRole('button', { name, exact: true });
  await page.locator('.job-select').first().click();
  await page.getByText('Interrupted history update').waitFor();
  await page.getByText(/For history only, open Log/).waitFor();
  assert.ok(await page.locator('.mode-btn').isDisabled());
  await button('Log').click();
  await button('History').click();
  await button('Read both folders').click();
  await page.getByText(/Interrupted publication verified/).waitFor();
  await button('Storage').click();
  await button('Inspect folders').click();
  await page.getByText('Restore missing history on the target').waitFor();
  assert.equal(await button('Compact history').count(), 0);
  assert.deepEqual(await page.evaluate(() => window.writes), []);
  await checkLayout(page, '.lp-head, .logpanel, .inspection, .storage-preview');
  const grid = page.locator('.storage-grid');
  await grid.scrollIntoViewIfNeeded();
  await checkLayout(page, '.storage-grid');
  await button('Apply history repair').click();
  await page.getByText(/History maintenance complete/).waitFor();
  assert.deepEqual(await page.evaluate(() => window.writes), [{
    target: { job_id: 'studio-0', config_revision: 'revision-0', target_index: 0 },
    keep: 10, approval: 'repair-ticket',
  }]);
  assert.equal(await button('Apply history repair').count(), 0);
});

for (const [width, height, theme] of [[1280, 760, 'dark'], [860, 560, 'light']]) {
  test('Queue and recovery controls at ' + width + ' in ' + theme, async t => {
    const page = await open(t, 'index', 'inspection', width, height, theme, `
      window.requests = [];
      let entry = null;
      const background = { available: true, resident: false, login: false, paused: false };
      const invoke = window.__TAURI_INTERNALS__.invoke;
      window.__TAURI_INTERNALS__.invoke = (command, args) => {
        if (command === 'background_status') return Promise.resolve({ ...background });
        if (command === 'set_background') {
          background[args.setting] = args.enabled;
          return Promise.resolve();
        }
        if (command === 'preview_repair' || command === 'apply_repair') {
          if (command === 'apply_repair' && args.approval !== 'repair-ticket') return Promise.reject('Stale');
          return Promise.resolve({ approval: command === 'apply_repair' ? null : 'repair-ticket',
            indexes: 1, unreferenced: 2, protected: 0, examples: ['source / orphan'], interrupted_cleanup: false });
        }
        if (command === 'queue_entries') return Promise.resolve(entry ? [entry] : []);
        if (command === 'schedule_job') {
          window.requests.push([command, args]);
          entry = { ...args.request, id: 'scheduled', version: 1, status: 'waiting', job_name: 'Studio library',
            due_ms: Date.now() + 60000, detail: 'Waiting for a fresh Compare.' };
          return Promise.resolve();
        }
        if (command === 'control_queued_job') {
          window.requests.push([command, args]);
          entry = { ...entry, version: 2, status: 'paused' };
          return Promise.resolve();
        }
        return invoke(command, args);
      };`);
    const button = name => page.getByRole('button', { name, exact: true });
    await page.locator('.job-select').first().click();
    await button('Log').click();
    await button('Queue').click();
    await page.getByText('No scheduled jobs.').waitFor();
    assert.ok(await button('Queue Sync').isDisabled());
    await page.getByText('Background sync', { exact: true }).click();
    assert.ok(await page.getByLabel('Start at login').isDisabled());
    await page.getByLabel('Keep running when the window closes').check();
    await page.getByLabel('Start at login').check();
    await button('Pause queue').click();
    await button('Resume queue').click();
    await page.getByLabel('Repeat every').fill('15');
    await page.getByLabel('Priority').selectOption('high');
    await button('Queue Compare').click();
    await button('Pause').click();
    await button('Resume').waitFor();
    await checkLayout(page, '.lp-head, .logpanel, .inspection');
    const calls = await page.evaluate(() => window.requests);
    assert.equal(calls.length, 2);
    assert.deepEqual(calls[0][1].request, {
      target: { job_id: 'studio-0', config_revision: 'revision-0', target_index: 0 },
      action: 'compare', priority: 'high', delay_minutes: 0, repeat_minutes: 15,
    });
    assert.deepEqual(calls[1][1], { id: 'scheduled', version: 1, action: { kind: 'pause' } });
    await button('Undo').click();
    await button('Read runs').click();
    await page.locator('option[value="example-interruption"]').waitFor({ state: 'attached' });
    assert.match(await page.locator('option[value="example-interruption"]').textContent(), /Recovered after interruption/);
    await button('Storage').click();
    await page.getByText('Repair recovery storage', { exact: true }).click();
    assert.equal(await button('Apply index repair').count(), 0);
    await button('Inspect recovery files').click();
    await button('Apply index repair').click();
    await page.getByText(/Repair complete/).waitFor();
    await page.getByText('Recovery storage', { exact: true }).click();
    await button('Preview cleanup').click();
    await page.getByText(/128[.]0 MiB reclaimable/).waitFor();
    await page.getByLabel('Protect latest').fill('0');
    assert.ok(await button('Preview cleanup').isDisabled());
    assert.equal(await button('Apply cleanup').count(), 0);
    await page.getByLabel('Protect latest').fill('3');
    await page.getByRole('checkbox', { name: 'Automatic cleanup' }).check();
    await button('Preview cleanup').click();
    await button('Apply and enable cleanup').waitFor();
    await checkLayout(page, '.lp-head, .logpanel, .inspection');
  });
}
