// Review fixes in a real browser: rollback detection (should 3), long
// histories (should 4) and a removed latest version (should 6).
// Usage: node fixes.cjs <base-url>   (see scripts/browser-test.sh)
const { base, person, go, verb, verdict, cli, publish, run, assert } = require('./lib.cjs');

const make = (text) => publish('-', text);
const update = (pin, text) => JSON.parse(cli(['update', pin, '-'], text));

run('fixes', async (browser, ok) => {
  const { page, clean } = await person(browser);

  const p1 = make('version one\n');
  const { pin } = p1;
  const old = Buffer.from(await (await fetch(`${base}/api/v1/ipns/${pin}`)).arrayBuffer());
  update(pin, 'version two\n');
  await go(page, p1.link);
  let v = await verdict(page);
  assert.strictEqual(v.state, 'verified', v.problem);
  assert.match(await page.textContent('#verified'), /not that no newer one exists: that is the instance's word/);
  ok("the signature panel says that freshness is the instance's word");
  // The instance (or a cache) now serves the older, correctly signed record.
  await page.route(`**/api/v1/ipns/${pin}`, (r) => r.fulfill({ status: 200, contentType: 'application/vnd.ipfs.ipns-record', body: old }));
  await go(page, p1.link);
  v = await verdict(page);
  assert.strictEqual(v.state, 'failed');
  assert.match(v.problem, /rollback/i);
  assert.match(v.problem, /sequence 1/);
  assert.match(v.problem, /sequence 2/);
  ok(`a lower head sequence is refused: "${v.problem}"`);

  const h1 = make('v1\n');
  for (let i = 2; i <= 15; i++) update(h1.pin, `v${i}\n`);
  const blocks = [];
  page.on('request', (r) => { if (r.url().includes('/ipfs/')) blocks.push(r.url()); });
  await go(page, `${h1.link}/v/2`);
  v = await verdict(page);
  assert.strictEqual(v.state, 'verified', v.problem);
  // Head, latest version record, this version record, its content; then, for
  // what is new since and what it changed, the newest text and the one before.
  assert(blocks.length <= 8, `fetched ${blocks.length} blocks before walking the history`);
  ok(`an old version verifies first, without walking the history (${blocks.length} blocks)`);
  await verb(page, 't');
  await page.click('#verified details summary');
  await page.click('#verify-history');
  await page.waitForFunction(() => /15 version records, each signed and linked/.test(document.querySelector('#verified-steps').textContent));
  assert(blocks.length >= 15, 'walking the history fetched the version records');
  assert.match(await page.textContent('#verified-steps'), /version 2 is in this pin's history/);
  ok('"Check the full history" walks every version on demand');

  // The newest version taken out: the link shows the newest that remains.
  const r1 = make('still here\n');
  update(r1.pin, 'removed soon\n');
  cli(['unpin', r1.pin, '--version', '2']);
  await go(page, r1.link);
  v = await verdict(page);
  assert.strictEqual(v.state, 'verified', v.problem);
  assert.match(await page.textContent('#rendered'), /still here/);
  assert.match(await page.textContent('#verified-steps'), /The newest version, v2, is not shown here/);
  ok('with the newest version removed, the link shows the one before, and the check says so');
  clean();
});
