// The account pin in the browser: the profile, the list of pins on two
// devices, a list that is behind, missing or broken, and what the server
// gets to see of any of it. Usage: node s7-account.cjs <base-url>
const { base, person, go, pin: publish, details, cliFor, accessible, run, assert } = require('./lib.cjs');

const NAME = 'Zanzibar Quill';
const BIO = 'Keeps notes on tides.';
/// A PNG of 40 by 40 in one colour, by the page's own canvas.
const png = (page, colour) => page.evaluate(async (c) => {
  const e = document.createElement('canvas');
  e.width = 40; e.height = 40;
  const g = e.getContext('2d');
  g.fillStyle = c; g.fillRect(0, 0, 40, 40);
  const b = await new Promise((done) => e.toBlob(done, 'image/png'));
  return [...new Uint8Array(await b.arrayBuffer())];
}, colour).then((a) => Buffer.from(a));
const book = (page) => page.evaluateHandle(() => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'book.js')));
const synced = async (page) => { await page.waitForSelector('html[data-ready]'); await (await book(page)).evaluate((b) => b.sync(true)); };
const listed = (page) => page.$$eval('#pinlist .name', (l) => l.map((x) => x.textContent));
/// Another browser with the same key.
async function twin(browser, u, opts) {
  const seed = await (await u.page.evaluateHandle(() => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js')))).evaluate((k) => k.exportSeed());
  const t = await person(browser, opts);
  await go(t.page, '/signin');
  await t.page.setInputFiles('#seed-import', { name: 'k.txt', mimeType: 'text/plain', buffer: Buffer.from(seed) });
  await t.page.waitForURL((x) => x.pathname !== '/signin');
  await t.page.waitForSelector('html[data-ready]');
  return t;
}

run('s7-account', async (browser, ok) => {
  // Two devices that write at once get a 409, and merge.
  const expected = /status of 409/;
  const u = await person(browser, { signedIn: true, expected });
  const { page } = u;

  // --- The profile
  await go(page, '/me');
  assert.strictEqual(await page.isVisible('#me-name'), false);
  await page.click('#edit-profile');
  await accessible(page, 'the profile form');
  await page.fill('#profile-name', NAME);
  await page.fill('#profile-bio', BIO);
  const says = (re) => page.waitForFunction((r) => new RegExp(r).test(document.querySelector('#profile-status').textContent), re.source);
  await page.setInputFiles('#profile-picture', { name: 'evil.png', mimeType: 'image/png', buffer: Buffer.from('<svg onload=alert(1)>') });
  await says(/PNG, JPEG, GIF or WebP/);
  await page.setInputFiles('#profile-picture', { name: 'big.png', mimeType: 'image/png', buffer: Buffer.concat([await png(page, '#f00'), Buffer.alloc(256 * 1024)]) });
  await says(/at most 256 kB/);
  ok('a picture that is no PNG, JPEG, GIF or WebP, or is over 256 kB, is refused in words');
  await page.setInputFiles('#profile-picture', { name: 'me.png', mimeType: 'image/png', buffer: await png(page, '#0a0') });
  await page.waitForSelector('#profile-form .disc img');
  await page.click('#save-profile');
  await page.waitForSelector('#me-name:not([hidden])');
  assert.strictEqual(await page.textContent('#me-name'), NAME);
  assert.strictEqual(await page.textContent('#me-bio'), BIO);
  assert.strictEqual(await page.$eval('#me-picture img', (i) => i.naturalWidth), 40);
  await accessible(page, 'the account page with a profile');
  await synced(page);
  const t = await twin(browser, u, { expected });
  await go(t.page, '/me');
  await t.page.waitForSelector('#me-name:not([hidden])');
  assert.strictEqual(await t.page.textContent('#me-name'), NAME);
  await t.page.waitForFunction(() => document.querySelector('#me-picture img')?.naturalWidth === 40);
  assert.match(await t.page.textContent('.account .key'), new RegExp(NAME));
  ok('name, bio and picture show in the account area, and on another device with the same key');

  // Only the profile can be shared, and a link to it shows nothing else.
  const cli = await cliFor(page);
  const account = JSON.parse(cli('--json', 'account')).account_pin;
  assert.throws(() => cli('share', account), /only the profile/);
  const link = cli('share', account, 'profile').trim();
  assert.match(cli('get', link), /profile\.json/);
  assert.strictEqual(JSON.parse(cli('get', `${link}/files/profile.json`)).name, NAME);
  assert.throws(() => cli('get', `${link}/files/../index`));
  assert(!cli('get', link).includes('index'));
  const reader = await person(browser);
  await go(reader.page, link);
  assert.match(await reader.page.textContent('#listing'), /avatar\.png/);
  assert.doesNotMatch(await reader.page.textContent('body'), /favorites|saved/);
  ok('a share link to profile/ shows the profile and nothing of the index; the whole account pin cannot be shared');
  await page.click('#edit-profile');
  await page.click('#remove-picture');
  await page.click('#save-profile');
  await page.waitForFunction(() => !document.querySelector('#me-picture img'));
  ok('the picture can be taken away');

  // --- The list, on two devices
  const a = await publish(page, 'from-a.md', '# one\n', { share: false });
  const b = await publish(t.page, 'from-b.rs', 'fn main() {}\n', { share: false });
  await go(page, '/pins');
  await page.waitForFunction(() => document.querySelectorAll('#pinlist li:not(.wait)').length === 2);
  assert.deepStrictEqual((await listed(page)).sort(), ['from-a.md', 'from-b.rs']);
  await go(page, a.own);
  await details(page);
  await page.click('#unpin');
  await page.click('#unpin-pin');
  await page.waitForURL(`${base}/pins`);
  await synced(page);
  // The other device still has it in view, and writes: it stays removed.
  const c = await publish(t.page, 'later.md', 'x\n', { share: false });
  await synced(t.page);
  await go(t.page, '/pins');
  await t.page.waitForFunction(() => document.querySelectorAll('#pinlist li:not(.wait)').length === 2);
  assert.deepStrictEqual(await listed(t.page), ['later.md', 'from-b.rs']);
  ok('two devices keep one list; a pin removed on one does not come back from the other');
  assert.deepStrictEqual(JSON.parse(cli('--json', 'pins')).map((p) => p.name), ['later.md', 'from-b.rs']);
  ok('kunai pins says the same');

  // --- The account pin fails; the pin does not
  await page.route('**/api/v1/stage/car', (r) => r.fulfill({ status: 503, contentType: 'application/json', body: '{"message":"down"}' }));
  const t0 = Date.now();
  const d = await publish(page, 'offline.md', 'pinned all the same\n', { share: false });
  assert(Date.now() - t0 < 10000, 'the pin did not wait for the list');
  assert((await fetch(`${base}/api/v1/pins/${d.pin}`)).ok);
  await go(page, '/pins');
  await page.waitForFunction(() => document.querySelectorAll('#pinlist li:not(.wait)').length === 3);
  assert.deepStrictEqual(JSON.parse(cli('--json', 'pins')).length, 2, 'it is not in the account yet');
  await page.unroute('**/api/v1/stage/car');
  await go(page, '/pins');
  await synced(page);
  assert.deepStrictEqual(JSON.parse(cli('--json', 'pins')).map((p) => p.name), ['offline.md', 'later.md', 'from-b.rs']);
  ok('with the account pin out of reach a pin is published at once and listed on its device; the list follows when it can');

  // --- A list that was never there: a key from before there was one
  const v = await person(browser);
  await v.page.route('**/api/v1/stage/car', (r) => r.fulfill({ status: 503, contentType: 'application/json', body: '{"message":"down"}' }));
  await publish(v.page, 'old-1.md', '1\n', { share: false });
  await publish(v.page, 'old-2.md', '2\n', { share: false });
  const w = await person(browser);
  await w.page.route('**/api/v1/pins/k51*', async (r) => { await new Promise((done) => setTimeout(done, 700)); return r.continue(); });
  await go(w.page, '/signin');
  const seed = await (await v.page.evaluateHandle(() => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js')))).evaluate((k) => k.exportSeed());
  await w.page.setInputFiles('#seed-import', { name: 'k.txt', mimeType: 'text/plain', buffer: Buffer.from(seed) });
  await w.page.waitForSelector('.side .rebuilding:not([hidden])', { state: 'attached' });
  assert.match(await w.page.textContent('.side .rebuilding'), /Looking for your pins/);
  await w.page.waitForURL(`${base}/pins`);
  await w.page.waitForFunction(() => document.querySelectorAll('#pinlist li:not(.wait)').length === 2);
  assert.deepStrictEqual((await listed(w.page)).sort(), ['old-1.md', 'old-2.md']);
  assert.deepStrictEqual(JSON.parse((await cliFor(w.page))('--json', 'pins')).map((p) => p.name).sort(), ['old-1.md', 'old-2.md']);
  ok('a missing list is found again from the key, the page says that it is looking, and it is written down');

  // --- What the server saw
  const words = [NAME, BIO, 'from-b.rs', 'from-a.md', 'later.md', 'offline.md'];
  for (const p of [u, t]) for (const w of words) assert(!p.requests.some((r) => r.includes(Buffer.from(w))), `${w} was in a request`);
  const info = await (await fetch(`${base}/api/v1/pins/${account}`)).json();
  const other = await (await fetch(`${base}/api/v1/pins/${b.pin}`)).json();
  assert.deepStrictEqual(Object.keys(info).sort(), Object.keys(other).sort());
  assert.strictEqual((await fetch(`${base}/p/${account}`)).status, (await fetch(`${base}/p/${c.pin}`)).status);
  ok('no request holds a name, and to the server the account pin is a pin like the others');
  u.clean(); t.clean(); reader.clean(); v.clean(); w.clean();
});
