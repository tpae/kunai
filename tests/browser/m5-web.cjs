// The editor and the pin page in a real browser: publishing with failures
// and retries, verification that catches a lying server, new versions with
// a reader with a link and one without, your pins, deleting one.
// Usage: node m5-web.cjs <base-url>
const { base, person, go, ready, pin: publish, landed, newLink, unpin, verdict, kunai, text, run, clipboard, assert } = require('./lib.cjs');

const busy = (r) => r.fulfill({ status: 503, contentType: 'application/json', body: '{"error":"busy","message":"server busy"}' });
const kind = (page) => page.getAttribute('#name-icon use', 'href');

run('m5-web', async (browser, ok) => {
  const A = await person(browser);
  const { page } = A;

  // --- The editor
  await go(page, '/');
  assert.strictEqual(await page.evaluate(() => document.activeElement.id), 'text');
  assert.strictEqual(await page.locator('#private, #public').count(), 0);
  ok('the home page is a new pin, with the cursor in the text');
  await page.fill('#text', 'fn main() {\n    let x = 1;\n}\n');
  assert.strictEqual(await kind(page), '#i-code');
  assert.strictEqual(await page.inputValue('#fname'), 'untitled.rs');
  await page.fill('#text', '{"typed": true}');
  assert.strictEqual(await page.inputValue('#fname'), 'untitled.json');
  ok('the name follows the text while it is not chosen');
  await page.fill('#fname', 'tool.py');
  await page.fill('#text', '# heading\n\nprose\n');
  await page.waitForTimeout(400);
  assert.strictEqual(await page.inputValue('#fname'), 'tool.py');
  assert.strictEqual(await kind(page), '#i-code');
  ok('a name the user chose decides the kind, whatever the text looks like');
  await page.fill('#fname', 'x.md');
  await page.fill('#text', '# Title\n\n**bold** <script>alert(1)</script>\n');
  await page.click('#show-preview');
  assert.strictEqual(await page.textContent('#preview h1'), 'Title');
  assert.strictEqual(await page.locator('#preview script').count(), 0);
  await page.click('#show-preview');
  assert(await page.isVisible('#text') && !(await page.isVisible('#preview')));
  ok('the preview shows what readers will see, sanitized');

  // --- Failures
  let fails = 2;
  await page.route('**/api/v1/publish', (r) => (fails-- > 0 ? busy(r) : r.continue()));
  await go(page, '/');
  const md1 = '# First pin\n\nHello **world**.\n\n```rust\nfn main() {}\n```\n';
  await page.fill('#fname', 'first.md');
  await page.fill('#text', md1);
  await page.evaluate(() => navigator.clipboard.writeText('mine'));
  await page.click('#publish');
  await page.waitForSelector('#note[data-status="unpublished"]');
  assert.strictEqual(await page.locator('.landing').count(), 0);
  ok('a failed upload is not shown as pinned');
  assert.strictEqual(await clipboard(page), 'mine', 'nothing is copied before there is a link');
  const { pin: pin1, link } = await landed(page);
  assert.strictEqual(await text(link), md1);
  assert.strictEqual(await clipboard(page), link);
  ok('after two failed uploads it is up, and its link is copied');
  await page.unroute('**/api/v1/publish');

  await page.route('**/api/v1/publish', busy);
  await go(page, '/');
  await page.fill('#text', 'second pin, private\n');
  await page.click('#publish');
  await page.waitForSelector('#note[data-status="failed"]');
  assert.match(await page.textContent('#note'), /Not uploaded/);
  await page.unroute('**/api/v1/publish');
  await page.click('#publish');
  assert.strictEqual(await text((await landed(page)).link), 'second pin, private\n');
  ok('a publish that fails for good says so; "Try again" pins it');

  // A server that asks for a pause gets one.
  let paused = 1;
  await page.route('**/api/v1/publish', (r) => (paused-- > 0 ? r.fulfill({ status: 429, headers: { 'retry-after': '1' }, contentType: 'application/json', body: '{"error":"rate_limited","message":"slow down"}' }) : r.continue()));
  await publish(page, 'pause.md', 'after a pause\n');
  assert(paused <= -1, 'the refused publish was sent again'); // and the account pin's own went up
  await page.unroute('**/api/v1/publish');
  ok('a "slow down" with a short wait is waited out');

  // --- The pin page, checked in the browser
  await go(page, `/p/${pin1}`);
  assert.strictEqual(await page.textContent('#rendered h1'), 'First pin');
  assert(await page.locator('#rendered pre [class^="hl-"]').count(), 'code highlighted');
  let v = await verdict(page);
  assert.deepStrictEqual([v.state, v.words], ['verified', 'Signed and unchanged'], v.problem);
  await page.click('#copy-text');
  await page.waitForSelector('#copy-text[data-said]');
  assert.strictEqual(await clipboard(page), md1);
  ok('the page renders Markdown and code, and copies exactly the text that was checked');

  const info = await (await fetch(`${base}/api/v1/pins/${pin1}`)).json();
  const block = `**/ipfs/${info.versions[0].content_cid}`;
  await page.route(block, async (r) => {
    const res = await r.fetch();
    const body = Buffer.from(await res.body());
    body[body.length - 2] ^= 1;
    r.fulfill({ response: res, body });
  });
  await go(page, `/p/${pin1}`);
  v = await verdict(page);
  assert.deepStrictEqual([v.state, v.words], ['failed', 'Check failed']);
  assert(await page.isVisible('#verify-problem'));
  ok(`changed content bytes fail the check, in the open: "${v.problem}"`);
  await page.unroute(block);
  const B = await person(browser);
  const at = `**${new URL(link).pathname}`;
  await B.page.route(at, async (r) => {
    const res = await r.fetch();
    r.fulfill({ response: res, body: (await res.text()).replace(/data-n="1"/, 'data-n="7"') });
  });
  await go(B.page, link);
  assert.strictEqual((await verdict(B.page)).state, 'failed');
  await B.page.unroute(at);
  ok('a page that misdescribes the version fails the check');

  // --- A new version
  await go(page, `/p/${pin1}`);
  await page.click('#new-version');
  await page.waitForSelector('html[data-change=""]', { state: 'attached' });
  assert.strictEqual(await page.inputValue('#text'), md1);
  assert.strictEqual(await page.inputValue('#fname'), 'first.md');
  assert.strictEqual(await page.textContent('#to-v'), 'v2');
  ok('the pencil opens the editor with the text and name');
  await page.click('#publish');
  await page.waitForSelector('#note[data-note="same"]');
  ok('publishing an unchanged text makes no version');
  const md2 = `${md1.replace('Hello **world**.', 'Hello **everyone**.')}\nA new line.\n`;
  await page.fill('#text', md2);
  assert.strictEqual(await text(link), md1, 'nothing published yet');
  assert.strictEqual(await page.getAttribute('#publish', 'aria-label'), 'Publish version 2');
  await page.click('#publish');
  await page.waitForURL(`${base}/p/${pin1}`);
  assert.strictEqual(await text(link), md2);
  ok('a new version is published, and the link serves it');

  await go(page, `/p/${pin1}/v/1`);
  assert.strictEqual((await verdict(page)).state, 'verified');
  assert.strictEqual((await page.innerText('#versions summary')).trim(), 'v1/2');
  assert.deepStrictEqual(await page.$$eval('#history li a', (ls) => ls.map((l) => l.getAttribute('href'))), [`/p/${pin1}`, `/p/${pin1}`].map((h, i) => (i ? `${h}/v/1` : h)));
  ok('version 1 says that it is an older one, and its menu leads to the latest');

  // --- A pin nobody else has a link to
  const { pin: pin3, own: own3 } = await publish(page, 'plan.md', '# Launch plan\n\nShip on **Tuesday**.\n', { share: false });
  await go(page, own3);
  await page.waitForSelector('#rendered[data-source="browser"] h1');
  assert.strictEqual(await page.textContent('#pin-title'), 'plan.md');
  assert(await page.isVisible('#new-version'));
  ok('the owner reads their own pin at its address, opened in the browser');
  const said = [];
  for (const u of [own3, `${own3}/files/x`, '/p/nothing']) {
    await go(B.page, u);
    assert(await B.page.isVisible('#private-pin'));
    said.push(await (await fetch(`${base}${u}`, { headers: { accept: 'text/html' } })).text());
    assert.strictEqual(await text(`${base}${u}`), 'this pin is private. Its owner can create a share link for it.\n');
  }
  assert(said.every((x) => x === said[0]) && !/plan\.md|Launch|Tuesday/.test(said[0]));
  ok('anybody else is told that it is private and that its owner can share it, the same at every address');
  await go(page, own3);
  const share = await newLink(page);
  await go(B.page, share);
  assert.strictEqual(await B.page.textContent('#rendered h1'), 'Launch plan');
  assert.strictEqual(await B.page.textContent('#rendered strong'), 'Tuesday');
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  assert.strictEqual(await B.page.locator('#new-version:visible, #unpin:visible, #share-open:visible').count(), 0);
  assert.strictEqual(await (await kunai(B.page)).evaluate(async (k) => (await k.getSeed()) ?? null), null);
  ok('a reader with a link sees it, checked; no owner actions, and reading makes no key on their device');

  // --- Your pins and the plan
  await go(page, '/pins');
  await page.waitForFunction(() => document.querySelectorAll('#pinlist li:not(.wait)').length === 4);
  const rows = await page.$$eval('#pinlist a', (as) => as.map((a) => [a.getAttribute('href').split('/')[2], a.querySelector('.name').textContent]));
  assert.deepStrictEqual(rows.find((r) => r[0] === pin1), [pin1, 'first.md']);
  assert.deepStrictEqual(rows.find((r) => r[0] === pin3), [pin3, 'plan.md']);
  ok('"Pins" lists every pin of this key, with its name');
  await go(page, '/me');
  await page.waitForSelector('#ways:not([hidden])');
  assert.match(await page.textContent('#ways'), /No way back into this account/);
  await page.waitForFunction(() => document.querySelector('#plan-pct').textContent);
  assert.match(await page.textContent('#plan-group'), /Free.* \/ 1 GiB/s);
  ok('the account page shows the plan and its use, from a request signed in the browser');

  // --- Deleting
  await go(page, `/p/${pin1}`);
  await unpin(page);
  await ready(page);
  assert.strictEqual((await fetch(link, { headers: { accept: 'text/plain' } })).status, 404);
  assert(!(await page.textContent('#pinlist')).includes('first.md'));
  ok('a pin is deleted: its links end, and it leaves the list');

  await A.clean();
  await B.clean();
});
