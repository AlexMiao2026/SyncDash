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

  for (const [width, height] of [[620, 500], [440, 380]]) {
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
