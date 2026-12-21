// Iteration 2, milestone 0, in a real browser (headless Chromium):
//  1. the browser remembers the head sequence it just wrote (publish, new
//     version, replace share link), not only those it read;
//  2. a rolled-back head is refused unless the reader confirms, and the
//     confirmation names the sequence accepted and the one abandoned.
// Usage: node m0-rollback.cjs <base-url>   (base must use "localhost")
const { chromium } = require('playwright');
const assert = require('assert');

const base = process.argv[2];
let checks = 0;
const ok = (msg) => { checks++; console.log('ok  ', msg); };

async function typeInto(page, text) {
  await page.evaluate(() => {
    const c = document.querySelector('#editor-mount').shadowRoot.querySelector('.cm-content');
    c.focus();
    document.querySelector('#editor-mount').shadowRoot.getSelection?.();
  });
  await page.keyboard.press('Control+A');
  await page.keyboard.press('Delete');
  await page.keyboard.insertText(text);
}

const seenSeq = (page, pin) => page.evaluate((p) => localStorage.getItem(`kunai-seen-seq:${p}`), pin);

async function verified(page) {
  await page.waitForFunction(() => ['verified', 'failed'].includes(document.querySelector('#verified').dataset.state), null, { timeout: 30000 });
  return page.$eval('#verified', (d) => ({ state: d.dataset.state, status: d.querySelector('#verified-status').textContent }));
}

(async () => {
  const browser = await chromium.launch();
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  page.on('pageerror', (e) => { throw e; });

  // --- Publishing records the sequence --------------------------------------------------------
  await page.goto(base + '/');
  await page.waitForSelector('.cm-content');
  await typeInto(page, 'version one\n');
  await page.check('#public');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 30000 });
  const pin = (await page.textContent('#share-link')).split('/p/')[1];
  assert.strictEqual(await seenSeq(page, pin), '1', 'a new pin records sequence 1');
  ok('publishing a new pin records head sequence 1');
  const old = Buffer.from(await (await fetch(`${base}/api/v1/ipns/${pin}`)).arrayBuffer());
  const info1 = await (await fetch(`${base}/api/v1/pins/${pin}`)).json();
  const oldHead = Buffer.from(await (await fetch(`${base}/api/v1/blocks/${info1.head}`)).arrayBuffer());

  await page.goto(`${base}/#new-version=${pin}`);
  await page.waitForFunction(() => document.querySelector('#publish').textContent === 'Review changes');
  await typeInto(page, 'version two\n');
  await page.click('#publish');
  await page.waitForSelector('#diff .diff');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 30000 });
  assert.strictEqual(await seenSeq(page, pin), '2', 'a new version records sequence 2');
  ok('publishing a new version records head sequence 2');

  // A private pin: replacing the share link records the new head's sequence.
  await page.goto(base + '/');
  await page.waitForSelector('.cm-content');
  await typeInto(page, 'secret\n');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 30000 });
  const ppin = (await page.textContent('#share-link')).split('/p/')[1].split(/[?#]/)[0];
  await page.goto(`${base}/p/${ppin}`);
  await page.waitForSelector('#rotate');
  page.once('dialog', (d) => d.accept());
  await page.click('#rotate');
  await page.waitForSelector('#share-links[data-state="replaced"]');
  assert.strictEqual(await seenSeq(page, ppin), '2', 'a replaced share link records sequence 2');
  ok('replacing a share link records head sequence 2');

  // --- A rolled-back head: refused unless confirmed --------------------------------------------
  await page.route(`**/api/v1/ipns/${pin}`, (r) => r.fulfill({ status: 200, contentType: 'application/vnd.ipfs.ipns-record', body: old }));
  let message = '';
  page.once('dialog', (d) => { message = d.message(); d.dismiss(); });
  await page.goto(`${base}/p/${pin}`);
  let v = await verified(page);
  assert.strictEqual(v.state, 'failed', v.status);
  assert.match(v.status, /rollback/i);
  assert.match(message, /sequence 1/);
  assert.match(message, /sequence 2/);
  assert.match(message, /lost on this instance/i);
  assert.strictEqual(await seenSeq(page, pin), '2', 'declining keeps the remembered sequence');
  ok(`declining the confirmation refuses the rolled-back head: "${message.slice(0, 120)}…"`);

  // What a restored instance serves: the old head record, and version 1 as the latest.
  await page.route(`**/api/v1/blocks/${info1.head}`, (r) => r.fulfill({ status: 200, contentType: 'application/vnd.ipld.raw', body: oldHead }));
  page.once('dialog', (d) => { message = d.message(); d.accept(); });
  await page.goto('about:blank');
  await page.goto(`${base}/p/${pin}/v/1`);
  v = await verified(page);
  assert.strictEqual(v.state, 'verified', v.status);
  assert.strictEqual(await seenSeq(page, pin), '1', 'accepting resets the remembered sequence for this pin');
  assert.strictEqual(await seenSeq(page, ppin), '2', 'other pins keep theirs');
  ok('accepting the confirmation resets the remembered sequence for that pin only');

  // Accepted once: the same state is not asked about again.
  let asked = false;
  page.once('dialog', (d) => { asked = true; d.dismiss(); });
  await page.goto('about:blank');
  await page.goto(`${base}/p/${pin}/v/1`);
  v = await verified(page);
  assert.strictEqual(v.state, 'verified', v.status);
  assert(!asked, 'no second confirmation');
  ok('after accepting, the restored state verifies without asking again');

  await browser.close();
  console.log(`m0 browser: ${checks} checks passed`);
})().catch((e) => { console.error(e); process.exit(1); });
