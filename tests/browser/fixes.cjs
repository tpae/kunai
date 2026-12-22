// Review fixes in a real browser: rollback detection (should 3), long
// histories (should 4) and a removed latest version (should 6).
// Usage: node fixes.cjs <base-url>   (see scripts/browser-test.sh)
const { base, person, go, verdict, cli, idOf, run, assert } = require('./lib.cjs');

const publish = (text, ...extra) => JSON.parse(cli(['publish', ...extra, '-'], text));
const update = (link, text) => JSON.parse(cli(['update', link, '-'], text));

run('fixes', async (browser, ok) => {
  const { page, clean } = await person(browser);

  const p1 = publish('version one\n', '--public');
  const pin = idOf(p1.latest);
  const old = Buffer.from(await (await fetch(`${base}/api/v1/ipns/${pin}`)).arrayBuffer());
  update(p1.latest, 'version two\n');
  await go(page, `/p/${pin}`);
  let v = await verdict(page);
  assert.strictEqual(v.state, 'verified', v.problem);
  assert.match(await page.textContent('#verified'), /not that no newer one exists: that is the instance's word/);
  ok("the signature panel says that freshness is the instance's word");
  // The instance (or a cache) now serves the older, correctly signed record.
  await page.route(`**/api/v1/ipns/${pin}`, (r) => r.fulfill({ status: 200, contentType: 'application/vnd.ipfs.ipns-record', body: old }));
  await go(page, `/p/${pin}`);
  v = await verdict(page);
  assert.strictEqual(v.state, 'failed');
  assert.match(v.problem, /rollback/i);
  assert.match(v.problem, /sequence 1/);
  assert.match(v.problem, /sequence 2/);
  ok(`a lower head sequence is refused: "${v.problem}"`);

  const h1 = publish('v1\n', '--public');
  for (let i = 2; i <= 15; i++) update(h1.latest, `v${i}\n`);
  const blocks = [];
  page.on('request', (r) => { if (r.url().includes('/api/v1/blocks/')) blocks.push(r.url()); });
  await go(page, `${h1.latest}/v/2`);
  v = await verdict(page);
  assert.strictEqual(v.state, 'verified', v.problem);
  // Head, latest version record, this version record, its content.
  assert(blocks.length <= 4, `fetched ${blocks.length} blocks before walking the history`);
  ok(`an old version verifies first, without walking the history (${blocks.length} blocks)`);
  await page.click('#verify-toggle');
  await page.click('#verified details summary');
  await page.click('#verify-history');
  await page.waitForFunction(() => /15 version records, each signed and linked/.test(document.querySelector('#verified-steps').textContent));
  assert(blocks.length >= 15, 'walking the history fetched the version records');
  assert.match(await page.textContent('#verified-steps'), /version 2 is in this pin's history/);
  ok('"Check the full history" walks every version on demand');

  // A private pin: the link to the remaining version must keep the key.
  const r1 = publish('still here\n');
  update(r1.link, 'removed soon\n');
  cli(['unpin', r1.link, '--version', '2']);
  const rpin = idOf(r1.latest);
  const key = r1.browser_link.split('#k=')[1];
  await page.goto('about:blank');
  const res = await page.goto(`${base}/p/${rpin}#k=${key}`);
  assert.strictEqual(res.status(), 410);
  await page.waitForSelector('html[data-ready]');
  assert.match(await page.textContent('main'), /Version 2 .*removed by its author/i);
  const href = await page.getAttribute('#newest-remaining', 'href');
  assert.strictEqual(href, `/p/${rpin}/v/1#k=${key}`);
  ok('a pin with a removed latest version says so and links the newest remaining, key kept');
  await page.click('#newest-remaining');
  await page.waitForSelector('html[data-ready]');
  assert.strictEqual((await verdict(page)).state, 'verified');
  assert.match(await page.textContent('#rendered'), /still here/);
  ok('following the link opens version 1 in the browser');
  clean();
});
