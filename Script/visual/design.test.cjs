const assert = require('node:assert/strict');
const { join } = require('node:path');
const { pathToFileURL } = require('node:url');
const { test } = require('node:test');
const { chromium } = require('playwright-core');

const design = name => pathToFileURL(join(__dirname, '../../design', name + '.html')).href;

test('offline audit and app share the two standalone windows', async t => {
  const browser = await chromium.launch({ channel: process.platform === 'win32' ? 'msedge' : 'chrome' });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
  page.setDefaultTimeout(4000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('requestfailed', request => errors.push(request.url()));
  await page.route(/^https?:/, route => {
    errors.push(route.request().url());
    return route.abort();
  });

  for (const [name, control] of [['workspace', '#compare'], ['progress', '#pause']]) {
    await page.goto(design(name));
    await page.locator(control).click();
    assert.equal(await page.locator('#theme, #scenario').count(), 0);
  }
  await page.goto(design('app'));
  const workspace = page.frameLocator('#workspace');
  const progress = page.frameLocator('#progress');
  await workspace.locator('#search').fill('Notes');
  await workspace.getByRole('link', { name: 'Progress' }).click();
  await progress.locator('#pause').click();
  await progress.getByRole('link', { name: 'Back to workspace' }).click();
  assert.equal(await workspace.locator('#search').inputValue(), 'Notes');
  await workspace.locator('[data-page]').click();
  assert.match(await progress.locator('#pause').innerText(), /Continue/);

  await page.goto(design('index'));
  const app = page.frameLocator('iframe');
  for (const [name, sizes] of [['workspace', [[1280, 760], [860, 560]]], ['progress', [[620, 500], [440, 380]]]]) {
    await page.selectOption('#page', name);
    await page.locator(`#scenario[data-page="${name}"]:enabled`).waitFor();
    const preview = app.frameLocator('#' + name);
    for (const [i, [width, height]] of sizes.entries()) {
      await page.selectOption('#preset', i ? 'minimum' : 'default');
      for (const theme of ['light', 'dark']) {
        await page.selectOption('#theme', theme);
        await page.locator('output').filter({ hasText: `${width} × ${height} px` }).waitFor();
        const actual = await preview.locator('html').evaluate(root => [
          innerWidth, innerHeight, root.dataset.theme, root.scrollWidth,
        ]);
        assert.deepEqual(actual, [width, height, theme, width]);
      }
    }
    const scenarios = await page.locator('#scenario option').evaluateAll(options => options.map(option => option.value));
    assert.equal(scenarios.length, name === 'workspace' ? 4 : 10);
    for (const sample of scenarios) {
      await page.selectOption('#scenario', sample);
      await page.locator('output').filter({ hasText: 'px' }).waitFor();
      assert.equal(await page.inputValue('#scenario'), sample);
    }
    if (name === 'workspace') {
      await page.selectOption('#scenario', 'expired');
      await preview.locator('.view-only').waitFor();
      assert.equal(await preview.locator('#review').isDisabled(), true);
      await page.fill('#width', '320');
      await page.locator('#width').press('Enter');
      await page.click('#check');
      await page.locator('output').filter({ hasText: '320 × 560 px' }).waitFor();
      assert.match(await page.locator('footer ul').innerText(), /overflow|clipped/);
    } else {
      await page.selectOption('#scenario', 'issues');
      await preview.locator('.errhead').click();
      await preview.locator('#issues').waitFor();
      await preview.locator('[data-page]').click();
      await page.locator('#scenario[data-page="workspace"]').waitFor();
      assert.equal(await page.inputValue('#scenario'), 'expired');
    }
  }
  await page.selectOption('#theme', 'light');
  const link = await page.locator('#open-app').getAttribute('href');
  await page.goto(new URL(link, design('index')).href);
  await workspace.locator('html[data-theme="light"] .view-only').waitFor();
  assert.equal(await page.locator('#compare, script[src="compare.js"]').count(), 0);
  assert.deepEqual(errors, []);
});
