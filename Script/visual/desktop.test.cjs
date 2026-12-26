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
