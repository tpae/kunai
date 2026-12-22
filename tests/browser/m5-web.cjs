// The editor and the pin page in a real browser: publishing with failures
// and retries, verification that catches a lying server, new versions with
// their diff, private pins with and without the key, your pins, unpinning.
// Usage: node m5-web.cjs <base-url>
const { base, person, go, ready, pin: publish, idOf, verdict, details, kunai, text, run, assert } = require('./lib.cjs');

const busy = (r) => r.fulfill({ status: 503, contentType: 'application/json', body: '{"error":"busy","message":"server busy"}' });
const type = (page) => page.textContent('#type-label');

run('m5-web', async (browser, ok) => {
  const A = await person(browser);
  const { page } = A;

  // --- The editor
  await go(page, '/');
  assert.strictEqual(await page.evaluate(() => document.activeElement.id), 'text');
  assert.strictEqual(await page.getAttribute('#private', 'aria-pressed'), 'true');
  ok('the home page is a new pin: private, with the cursor in the text');
  await page.fill('#text', 'fn main() {\n    let x = 1;\n}\n');
  assert.strictEqual(await type(page), 'Rust');
  assert.strictEqual(await page.inputValue('#fname'), 'untitled.rs');
  await page.fill('#text', '{"typed": true}');
  assert.strictEqual(await type(page), 'JSON');
  ok('the type follows the text while the name is not chosen');
  await page.fill('#fname', 'tool.py');
  await page.fill('#text', '# heading\n\nprose\n');
  assert.strictEqual(await type(page), 'Python');
  ok('a name the user chose decides the type, whatever the text looks like');
  await page.fill('#fname', 'x.md');
  await page.fill('#text', '# Title\n\n**bold** <script>alert(1)</script>\n');
  await page.click('#show-preview');
  assert.strictEqual(await page.textContent('#preview h1'), 'Title');
  assert.strictEqual(await page.locator('#preview script').count(), 0);
  await page.click('#write');
  ok('the preview shows what readers will see, sanitized');

  // --- Failures: the link is copied at once, never called live before it is
  let fails = 2;
  await page.route('**/api/v1/publish', (r) => (fails-- > 0 ? busy(r) : r.continue()));
  await go(page, '/');
  const md1 = '# First pin\n\nHello **world**.\n\n```rust\nfn main() {}\n```\n';
  await page.fill('#fname', 'first.md');
  await page.fill('#text', md1);
  await page.click('#public');
  await page.click('#publish');
  await page.waitForSelector('#note[data-status="unpublished"]');
  const link = await page.evaluate(() => navigator.clipboard.readText());
  assert.strictEqual((await fetch(link, { headers: { accept: 'text/plain' } })).status, 404, 'not live yet');
  assert.strictEqual(await page.locator('#share-link').count(), 0);
  ok('the link is copied before the upload succeeds, and not shown as pinned');
  await page.waitForSelector('#share-link[data-status="live"]');
  assert.strictEqual(await page.getAttribute('#share-link', 'href'), link);
  assert.strictEqual(await page.evaluate(() => navigator.clipboard.readText()), link);
  assert.strictEqual(await text(link), md1);
  ok('after two failed uploads it is pinned, under the same link');
  await page.unroute('**/api/v1/publish');
  const pin1 = idOf(link);

  await page.route('**/api/v1/publish', busy);
  await go(page, '/');
  await page.fill('#text', 'second pin, private\n');
  await page.click('#publish');
  await page.waitForSelector('#note[data-status="failed"]');
  assert.match(await page.textContent('#note'), /Not pinned.*The link does not work yet/);
  const lost = await page.evaluate(() => navigator.clipboard.readText());
  await page.unroute('**/api/v1/publish');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]');
  assert.strictEqual(await page.getAttribute('#share-link', 'href'), lost);
  assert.strictEqual(await text(lost.replace('#k=', '?k=')), 'second pin, private\n');
  ok('a publish that fails for good says so; "Try again" pins the same link');

  // A server that asks for a pause gets one.
  let paused = 1;
  await page.route('**/api/v1/publish', (r) => (paused-- > 0 ? r.fulfill({ status: 429, headers: { 'retry-after': '1' }, contentType: 'application/json', body: '{"error":"rate_limited","message":"slow down"}' }) : r.continue()));
  await publish(page, 'pause.md', 'after a pause\n');
  assert.strictEqual(paused, -1);
  await page.unroute('**/api/v1/publish');
  ok('a "slow down" with a short wait is waited out');

  // --- The pin page, checked in the browser
  await go(page, `/p/${pin1}`);
  assert.strictEqual(await page.textContent('#rendered h1'), 'First pin');
  assert(await page.locator('#rendered pre [class^="hl-"]').count(), 'code highlighted');
  let v = await verdict(page);
  assert.deepStrictEqual([v.state, v.words], ['verified', 'Signed and unchanged'], v.problem);
  await page.click('#verify-toggle');
  await page.click('#verified details summary');
  await page.click('#show-verified');
  assert.strictEqual(await page.textContent('#verified-text'), md1);
  assert(await page.$eval('#rendered', (e) => e.hidden));
  ok('the page renders Markdown and code, and can show exactly the text that was checked');

  const info = await (await fetch(`${base}/api/v1/pins/${pin1}`)).json();
  const block = `**/api/v1/blocks/${info.versions[0].content_cid}`;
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
  await page.route(`**/p/${pin1}`, async (r) => {
    const res = await r.fetch();
    r.fulfill({ response: res, body: (await res.text()).replace(/data-n="1"/, 'data-n="7"') });
  });
  await go(page, `/p/${pin1}`);
  assert.strictEqual((await verdict(page)).state, 'failed');
  await page.unroute(`**/p/${pin1}`);
  ok('a page that misdescribes the version fails the check');

  // --- A new version, with its diff
  await go(page, `/p/${pin1}`);
  await page.click('#new-version-link');
  await page.waitForSelector('#compose-versions:not([hidden])');
  assert.strictEqual(await page.inputValue('#text'), md1);
  assert.strictEqual(await page.inputValue('#fname'), 'first.md');
  assert(await page.isDisabled('#public') && await page.isDisabled('#private'));
  assert.strictEqual(await page.getAttribute('#public', 'aria-pressed'), 'true');
  assert.strictEqual(await page.textContent('#from-v') + await page.textContent('#to-v'), 'v1v2');
  ok('"New version" opens the editor with the text and name; private or public cannot change');
  await page.click('#publish');
  await page.waitForSelector('#note[data-note="same"]');
  ok('pinning an unchanged text makes no version');
  const md2 = `${md1.replace('Hello **world**.', 'Hello **everyone**.')}\nA new line.\n`;
  await page.fill('#text', md2);
  await page.waitForFunction(() => document.querySelector('#draft-diff').textContent === '+3 −1');
  await page.click('#draft-diff');
  const diff = await page.$$eval('#diff .diffs > div', (ds) => ds.map((d) => [d.className, d.querySelector('code')?.textContent]));
  assert(diff.some(([c, t]) => c === 'del' && t === 'Hello **world**.'), JSON.stringify(diff));
  assert(diff.some(([c, t]) => c === 'add' && t === 'Hello **everyone**.'));
  assert(diff.some(([c, t]) => c === 'add' && t === 'A new line.'));
  assert.strictEqual(await text(`${base}/p/${pin1}`), md1, 'nothing pinned yet');
  assert.strictEqual((await page.textContent('#publish')).trim(), 'Pin v2');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]');
  assert.strictEqual(await text(`${base}/p/${pin1}`), md2);
  ok('the diff is there before pinning; then the latest link serves version 2');

  await go(page, `/p/${pin1}/v/1`);
  await page.waitForSelector('#newer');
  assert.strictEqual(await page.textContent('#newer'), 'Back to latest');
  assert.strictEqual(await page.getAttribute('#newer', 'href'), `/p/${pin1}`);
  assert.strictEqual((await verdict(page)).state, 'verified');
  await go(page, `/p/${pin1}`);
  assert.strictEqual(await page.locator('#newer').count(), 0);
  assert.deepStrictEqual(await page.$$eval('#history li', (ls) => ls.map((l) => l.dataset.n)), ['2', '1']);
  await details(page);
  await page.waitForFunction(() => document.querySelector('#history li .diff').textContent === '+3 −1');
  ok('version 1 leads back to the latest; the panel lists both with what changed');

  // --- A private pin
  const share = await publish(page, 'plan.md', '# Launch plan\n\nShip on **Tuesday**.\n');
  const pin3 = idOf(share);
  const key = share.split('#k=')[1];
  await go(page, `/p/${pin3}`);
  await page.waitForSelector('#rendered[data-source="browser"] h1');
  assert.strictEqual(await page.textContent('#pin-title'), 'plan.md');
  assert(await page.isVisible('#new-version-link'));
  ok('the owner reads their private pin without a key in the link');

  const B = await person(browser);
  await go(B.page, share);
  await page.waitForTimeout(0);
  assert.strictEqual(await B.page.textContent('#rendered h1'), 'Launch plan');
  assert.strictEqual(await B.page.textContent('#rendered strong'), 'Tuesday');
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  assert(B.requests.length > 5 && !B.requests.some((r) => r.includes(key)), 'a request carried the key');
  ok('a reader with the link: decrypted and rendered in the browser; no request carries the key');
  assert.strictEqual(await B.page.locator('#new-version-link:visible, #unpin:visible, #new-key:visible').count(), 0);
  assert.strictEqual(await (await kunai(B.page)).evaluate(async (k) => (await k.getSeed()) ?? null), null);
  ok('no owner actions for a reader, and reading makes no key on their device');

  // The ?k= form: rendered by the server, still checked here, and the key
  // moved behind the # before anything else is asked for.
  B.keysAllowed = true;
  await B.page.goto(share.replace('#k=', '?k='));
  await ready(B.page);
  B.keysAllowed = false;
  assert.strictEqual(await B.page.getAttribute('#rendered', 'data-source'), null, 'server-rendered');
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  assert.strictEqual(B.page.url(), share);
  ok('a ?k= link is rendered by the server and checked here; the address becomes the # form');

  await go(B.page, `/p/${pin3}#k=${'A'.repeat(43)}`);
  await B.page.waitForSelector('#locked[data-state="asked"]');
  assert.match(await B.page.textContent('#key-problem'), /does not open this pin/);
  ok('a wrong key says so');
  await go(B.page, `/p/${pin3}`);
  await B.page.waitForSelector('#locked[data-state="asked"]');
  assert(!(await B.page.textContent('body')).includes('Launch plan'));
  assert.match(await B.page.textContent('#locked'), /This pin needs its key/);
  await B.page.fill('#paste-key', 'not a key!');
  await B.page.press('#paste-key', 'Enter');
  assert.match(await B.page.textContent('#key-problem'), /Paste the full link/);
  await B.page.fill('#paste-key', share);
  await B.page.press('#paste-key', 'Enter');
  await B.page.waitForSelector('#rendered h1');
  assert.strictEqual(await B.page.textContent('#rendered h1'), 'Launch plan');
  ok('without the key nothing shows; pasting the link or its key opens the pin');

  // --- Your pins and the plan
  await go(page, '/pins');
  await page.waitForFunction(() => document.querySelectorAll('#pinlist li').length === 4);
  const rows = await page.$$eval('#pinlist a', (as) => as.map((a) => [a.getAttribute('href').split('/')[2], a.querySelector('.name').textContent, a.lastElementChild.getAttribute('aria-label')]));
  assert.deepStrictEqual(rows.find((r) => r[0] === pin1), [pin1, 'first.md', 'Public']);
  assert.deepStrictEqual(rows.find((r) => r[0] === pin3), [pin3, 'plan.md', 'Private']);
  ok('"Pins" lists every pin of this key, with name and who can open it');
  await go(page, '/me');
  assert.match(await page.textContent('#ownership'), /this browser only/);
  await page.waitForFunction(() => document.querySelector('#plan dl'));
  await page.click('#plan-row');
  assert.match(await page.textContent('#plan-row'), /Free.*\d+%/);
  assert.match(await page.textContent('#plan'), /Largest file\s*25 MiB/);
  assert.match(await page.textContent('#plan'), /Pins linked to this account\s*0/);
  ok('the account page shows the plan and its use, from a request signed in the browser');

  // --- Unpinning
  await go(page, `/p/${pin1}/v/1`);
  await details(page);
  await page.click('#unpin');
  await page.click('#unpin-version');
  await page.waitForURL(`${base}/p/${pin1}`);
  await ready(page);
  assert.strictEqual((await fetch(`${base}/p/${pin1}/v/1/raw`)).status, 410);
  assert.match(await page.textContent('#history li[data-n="1"]'), /unpinned|removed/i);
  assert.strictEqual((await verdict(page)).state, 'verified');
  ok('one version can be unpinned; the history says so and still checks out');
  await details(page);
  await page.click('#unpin');
  await page.click('#unpin-pin');
  await page.waitForURL(`${base}/pins`);
  await ready(page);
  assert.strictEqual((await fetch(`${base}/p/${pin1}`, { headers: { accept: 'text/plain' } })).status, 410);
  assert(!(await page.textContent('#pinlist')).includes('first.md'));
  ok('a whole pin can be unpinned, and leaves the list');

  A.clean();
  B.clean();
});
