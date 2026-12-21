// Review fixes in a real browser (headless Chromium): rollback detection
// (should 3), long histories (should 4) and a removed latest version
// (should 6). Usage: node fixes.cjs <base-url>   (base must use "localhost")
// Needs KUNAI_CLI (the kunai binary) and KUNAI_CONFIG_DIR, as set by
// scripts/browser-test.sh.
const { chromium } = require('playwright');
const assert = require('assert');
const { execFileSync } = require('child_process');

const base = process.argv[2];
let checks = 0;
const ok = (msg) => { checks++; console.log('ok  ', msg); };
const cli = (args, input) => execFileSync(process.env.KUNAI_CLI, ['--json', '--instance', base, ...args], { input, env: process.env }).toString();
const publish = (text, extra = []) => JSON.parse(cli(['publish', '--public', ...extra, '-'], text));
const update = (link, text) => JSON.parse(cli(['update', link, '-'], text));
const pinOf = (latest) => latest.split('/p/')[1];

async function verifiedState(page) {
  await page.waitForSelector('#verified[data-state="verified"], #verified[data-state="failed"]', { timeout: 30000 });
  return page.$eval('#verified', (p) => ({ state: p.dataset.state, status: p.querySelector('#verified-status').textContent, text: p.textContent }));
}

async function rollback(browser) {
  const p1 = publish('version one\n');
  const pin = pinOf(p1.latest);
  const old = Buffer.from(await (await fetch(`${base}/api/v1/ipns/${pin}`)).arrayBuffer());
  update(p1.latest, 'version two\n');

  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  await page.goto(`${base}/p/${pin}`);
  let v = await verifiedState(page);
  assert.strictEqual(v.state, 'verified', v.status);
  assert.match(v.text, /freshness is the instance's word/i, 'the panel says freshness is the instance\'s word');
  ok('the verified panel says that freshness is the instance\'s word');

  // The instance (or a cache) now serves the older, correctly signed record.
  await page.route(`**/api/v1/ipns/${pin}`, (r) => r.fulfill({ status: 200, contentType: 'application/vnd.ipfs.ipns-record', body: old }));
  await page.goto('about:blank');
  await page.goto(`${base}/p/${pin}`);
  v = await verifiedState(page);
  assert.strictEqual(v.state, 'failed', v.status);
  assert.match(v.status, /rollback/i);
  assert.match(v.status, /sequence 1/);
  assert.match(v.status, /sequence 2/);
  ok(`a lower head sequence is refused: "${v.status}"`);
  await ctx.close();
}

async function longHistory(browser) {
  const p1 = publish('v1\n');
  const pin = pinOf(p1.latest);
  for (let i = 2; i <= 15; i++) update(p1.latest, `v${i}\n`);
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  const blocks = [];
  page.on('request', (r) => { if (r.url().includes('/api/v1/blocks/')) blocks.push(r.url()); });
  await page.goto(`${base}/p/${pin}/v/2`);
  const v = await verifiedState(page);
  assert.strictEqual(v.state, 'verified', v.status);
  assert.match(v.status, /version 2 of 15/);
  // Head, latest version record, this version record, its content.
  assert(blocks.length <= 4, `fetched ${blocks.length} blocks before walking the history`);
  ok(`an old version verifies first, without walking the history (${blocks.length} blocks)`);
  await page.click('#verified summary');
  await page.click('#verify-history');
  await page.waitForFunction(() => /15 version records, each signed and linked/.test(document.querySelector('#verified-steps').textContent), null, { timeout: 30000 });
  assert(blocks.length >= 15, 'walking the history fetched the version records');
  assert.match(await page.textContent('#verified-steps'), /version 2 is in this pin's history/);
  ok('"Verify the full history" walks every version on demand');
  await ctx.close();
}

async function removedLatest(browser) {
  // A private pin: the link to the remaining version must keep the key.
  const p1 = JSON.parse(cli(['publish', '-'], 'still here\n'));
  const pin = pinOf(p1.latest);
  update(p1.link, 'removed soon\n');
  cli(['unpin', p1.link, '--version', '2']);
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  const res = await page.goto(p1.browser_link.replace(/\/p\/[a-z0-9]+(\/v\/\d+)?/, `/p/${pin}`));
  assert.strictEqual(res.status(), 410);
  const notice = await page.textContent('#removed-notice');
  assert.match(notice, /Version 2 of this pin was removed by its author/);
  const href = await page.getAttribute('#newest-remaining', 'href');
  assert.match(href, new RegExp(`^/p/${pin}/v/1#k=`), href);
  ok(`/p/<pin> with a removed latest version says so and links the newest remaining (${href.split('#')[0]}), key kept`);
  await page.click('#newest-remaining');
  const v = await verifiedState(page);
  assert.strictEqual(v.state, 'verified', v.status);
  assert.match(await page.textContent('#content'), /still here/);
  ok('following the link opens version 1 in the browser');
  await ctx.close();
}

(async () => {
  const browser = await chromium.launch();
  try {
    await rollback(browser);
    await longHistory(browser);
    await removedLatest(browser);
  } finally {
    await browser.close();
  }
  console.log(`fixes browser: ${checks} checks passed`);
})().catch((e) => { console.error(e); process.exit(1); });
