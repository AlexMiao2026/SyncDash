// Use a fresh browser for each run. Keep this out of functional CI and run without other builds.
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join, resolve } = require('node:path');
const { chromium } = require('playwright');

const origin = 'http://syncdash.invalid';
const bundle = resolve(process.argv[2] ?? join(__dirname, '../../dist'));
const count = 50000;
const folders = Number(process.argv[3] ?? 5000);
assert.ok(Number.isInteger(folders) && folders > 0 && count % folders === 0);

function makePlan(count, folders) {
  Object.defineProperty(workspaceSample, 'differences', {
    get: () => Array.from({ length: count }, (_, i) => {
      const folder = String(Math.floor(i * folders / count)).padStart(5, '0');
      const path = 'Batch-' + folder + '/Mix/Track-' + String(i).padStart(5, '0') + '.wav';
      return [path, i % 5 ? 'copy' : 'update', 1 + i % 8];
    }),
  });
}

async function measure(browser) {
  const page = await browser.newPage({
    viewport: { width: 1280, height: 760 }, colorScheme: 'dark', serviceWorkers: 'block',
  });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  const script = [
    readFileSync(join(__dirname, '../../design/workspace-sample.js'), 'utf8'),
    '(' + makePlan + ')(' + count + ',' + folders + ');',
    readFileSync(join(__dirname, '../visual/desktop-fixture.js'), 'utf8'),
  ].join('\n');
  await page.addInitScript({ content: script });
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin || !/^\/(index\.html|assets\/[\w.-]+\.(js|css))$/.test(url.pathname)) {
      errors.push(url.href);
      return route.abort();
    }
    return route.fulfill({ path: join(bundle, url.pathname) });
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Performance.enable');
  const system = await browser.newBrowserCDPSession();
  await page.goto(origin + '/index.html?state=review');
  await page.waitForSelector('.job-select');
  const metrics = async () => {
    const { metrics } = await cdp.send('Performance.getMetrics');
    const { processInfo } = await system.send('SystemInfo.getProcessInfo');
    const renderers = processInfo.filter(p => p.type === 'renderer');
    return {
      ...Object.fromEntries(metrics.map(({name, value}) => [name, value])),
      cpu: renderers.reduce((s, p) => s + p.cpuTime, 0),
      pids: renderers.map(p => p.id).sort(),
    };
  };
  const frame = () => page.evaluate(() => new Promise(resolve =>
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  const report = async (phase, work) => {
    const start = await metrics();
    await work();
    await frame();
    const end = await metrics();
    assert.deepEqual(end.pids, start.pids);
    await cdp.send('HeapProfiler.collectGarbage');
    const retained = await metrics();
    const round = n => Math.round(n * 100) / 100;
    console.log(JSON.stringify({
      phase, wallMs: round(1000 * (end.Timestamp - start.Timestamp)),
      cpuMs: round(1000 * (end.cpu - start.cpu)),
      taskMs: round(1000 * (end.TaskDuration - start.TaskDuration)),
      usedMiB: round(end.JSHeapUsedSize / 2 ** 20), retainedMiB: round(retained.JSHeapUsedSize / 2 ** 20),
      nodes: retained.Nodes,
    }));
  };
  console.log(JSON.stringify({ version: browser.version(), count, folders, renderers: (await metrics()).pids }));
  await report('load', async () => {
    await page.locator('.job-select').first().click();
    await page.waitForSelector('.plan-table-body tr');
    await page.waitForSelector('.vok');
  });
  const selected = () => page.locator('.result-bar-scope-count-selected dd').textContent();
  assert.equal(await selected(), '50,000');
  await report('expand', async () => {
    await page.click('.run-scope-toggle[aria-expanded=false]');
    await page.waitForSelector('.run-scope-body');
  });
  await report('scroll', async () => {
    await page.evaluate(async () => {
      const viewport = document.querySelector('.results-viewport');
      const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
      const first = () => document.querySelector('.plan-table-body tr').getAttribute('aria-rowindex');
      for (let step = 1; step <= 20; step++) {
        const previous = first();
        viewport.scrollTop = Math.floor((viewport.scrollHeight - viewport.clientHeight) * step / 21);
        for (let tick = 0; tick < 120 && previous === first(); tick++) await frame();
        if (previous === first()) throw Error('The viewport did not advance');
      }
    });
  });
  assert.equal(await selected(), '50,000');
  await report('filter', async () => {
    await page.click('.run-scope-facet.result-type-update');
    await page.waitForFunction(() =>
      document.querySelector('.result-bar-scope-count-selected dd')?.textContent === '10,000');
  });
  assert.deepEqual(errors, []);
}

(async () => {
  const browser = await chromium.launch({ channel: process.platform === 'win32' ? 'msedge' : 'chrome' });
  try { await measure(browser); } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
