// The app as a pastebin: something in, one press, a link out; and a reader who
// finds their way in it. Everything else in the page has to earn its place.
const { person, go, ready, pin, landed, listOf, newVersion, verdict, sharing, sure, unpin, clipboard, folder, accessible, gone, learn, base, run, assert } = require('./lib.cjs');

run('s18-simple', async (browser, ok) => {
  const A = await person(browser);
  const B = await person(browser);
  const p = A.page;
  const r = B.page;

  // --- A text ---------------------------------------------------------------------------
  await go(p, '/');
  assert.equal(await p.evaluate(() => document.activeElement.id), 'text');
  assert.deepEqual(await p.$$eval('#top a,#top button', (l) => l.filter((x) => x.checkVisibility()).map((x) => x.getAttribute('aria-label'))), ['kunai, new pin', 'Sign in', 'Switch to light']);
  await accessible(p, 'an empty page');
  await p.fill('#text', '# One\n\nHello.');
  await p.click('#publish');
  const one = await landed(p);
  assert.equal(await clipboard(p), one.link);
  assert.match(await p.textContent('#share-words'), /^Copied/);
  assert.equal(await p.evaluate(() => document.activeElement.id), 'copy-landed');
  await accessible(p, 'the link');
  ok('one press on a text makes the pin and its link, and copies it');

  await go(r, one.link);
  assert.equal(await r.textContent('#rendered h1'), 'One');
  assert.equal((await verdict(r)).state, 'verified');
  for (const own of ['#unpin', '#share-open', '#new-version']) assert.equal(await r.locator(own).count(), 0, own);
  assert.equal(await r.locator('#versions').count(), 0, 'one version needs no menu');
  await accessible(r, 'a text at a link');
  await r.click('#copy-text');
  await r.waitForSelector('#copy-text[data-said]');
  assert.equal(await clipboard(r), '# One\n\nHello.');
  ok('a reader sees the text, checked, copies it whole, and is offered nothing that is not theirs');

  // How long the link lives is one choice beside the button.
  await go(p, '/');
  await p.fill('#text', 'gone in an hour');
  await p.selectOption('#ends', '1h');
  await p.click('#publish');
  const hour = await landed(p);
  await go(p, hour.own);
  await sharing(p);
  assert.match(await p.textContent('#links .ends'), /^(1h|59m)$/);
  ok('the link ends when the person said');

  // The pin lands and the link does not: only the link is asked for again.
  let refuse = true;
  let sent = 0;
  const list = await listOf(p);
  await p.route('**/api/v1/grants', (x) => (refuse ? x.fulfill({ status: 429, contentType: 'application/json', body: '{"message":"slow down"}' }) : x.continue()));
  await p.route('**/api/v1/publish', (x) => { if (!list(x.request().postDataBuffer())) sent++; return x.continue(); });
  await go(p, '/');
  await p.fill('#text', 'the link comes later');
  await p.click('#publish');
  await p.waitForSelector('#retry-link');
  assert.match(await p.textContent('#share-problem'), /slow down/);
  const was = sent;
  refuse = false;
  await p.click('#retry-link');
  const later = await landed(p);
  assert.equal(was, 1);
  assert.equal(sent, was, 'nothing is published again');
  await go(r, later.link);
  assert.match(await r.textContent('#content'), /the link comes later/);
  await p.unroute('**/api/v1/grants');
  await p.unroute('**/api/v1/publish');
  ok('a link that failed is tried again without another upload');

  // A browser that will not copy is not said to have copied.
  await p.addInitScript(() => { if (navigator.clipboard) navigator.clipboard.writeText = () => Promise.reject(new Error('no')); });
  await go(p, '/');
  await p.fill('#text', 'by hand');
  await p.click('#publish');
  await landed(p);
  assert.doesNotMatch(await p.textContent('#share-words'), /Copied/);
  assert.equal(await p.evaluate(() => document.activeElement.id), 'copy-landed');
  ok('"Copied" is said only when it was; otherwise the copy button has the focus');

  // --- A folder ---------------------------------------------------------------------------
  const C = await person(browser);
  const q = C.page;
  const dir = folder('model', { 'README.md': '# Model\n\nWeights.', 'config.json': '{"a":1}\n', 'weights/a.bin': Buffer.alloc(200000, 0xfe), 'weights/b.bin': Buffer.alloc(1000, 0xff), '.env': 'X=1\n' });
  await go(q, '/');
  await q.setInputFiles('#dir', dir);
  await q.waitForSelector('.folderbar');
  assert.equal(await q.inputValue('#fname'), 'model');
  assert.match(await q.textContent('.folderbar'), /4.*201 kB/);
  assert.equal(await q.isVisible('[data-skip=".env"]'), false);
  await q.click('#left-out summary');
  assert.equal(await q.isVisible('[data-skip=".env"]'), true);
  await accessible(q, 'a folder about to go up');
  await q.click('#publish');
  const f = await landed(q, true, 60000);
  ok('one press on a folder makes its link too; what is left out is one row that opens');

  await go(r, f.link);
  assert.deepEqual(await r.$$eval('#listing .name', (l) => l.map((x) => x.textContent)), ['weights', 'README.md', 'config.json']);
  assert.match(await r.textContent('#readme'), /Weights\./);
  assert.equal((await verdict(r)).state, 'verified');
  await accessible(r, 'a folder at a link');
  await r.click('#listing a:has-text("config.json")');
  await r.waitForSelector('#files #rendered');
  assert.equal((await verdict(r)).state, 'verified');
  await accessible(r, 'a file of a folder');
  await r.click('#root-crumb');
  await r.click('#listing a:has-text("weights")');
  await r.waitForSelector('#listing [data-name="a.bin"]');
  await r.click('#listing a:has-text("a.bin")');
  await r.waitForSelector('#binary');
  const [down] = await Promise.all([r.waitForEvent('download'), r.click('#download-big')]);
  assert.equal(down.suggestedFilename(), 'a.bin');
  ok('a reader goes through a folder, into a file and back, and downloads what cannot be shown');

  // --- Versions ---------------------------------------------------------------------------
  const D = await person(browser);
  const o = D.page;
  const two = await pin(o, 'notes.md', 'first');
  await go(o, two.own);
  await o.click('#new-version');
  await o.waitForSelector('html[data-change=""]', { state: 'attached' });
  assert.equal(await o.inputValue('#text'), 'first');
  assert.equal(await o.isVisible('#ends'), false, 'a new version makes no new link');
  await newVersion(o, two.pin, 'second');
  assert.match(await o.textContent('#rendered'), /second/);
  await go(r, two.link);
  assert.match(await r.textContent('#rendered'), /second/);
  assert.equal((await r.innerText('#versions summary')).trim(), 'v2');
  await r.click('#versions summary');
  await accessible(r, 'the versions');
  await r.click('#history li[data-n="1"] a');
  await r.waitForFunction(() => /first/.test(document.querySelector('#rendered')?.textContent));
  assert.equal((await r.innerText('#versions summary')).trim(), 'v1/2');
  assert.equal((await verdict(r)).state, 'verified');
  ok('a new version is behind the same link, and the older one is in a small menu');

  // --- Taking back --------------------------------------------------------------------------
  await sharing(o);
  await o.click('#links .revoke');
  await o.click('.asks .no');
  assert.equal(await o.locator('#links li').count(), 1);
  await sure(o, '#links .revoke');
  await o.waitForSelector('#links li', { state: 'detached' });
  await go(r, two.link);
  assert.equal(await r.locator('#turned-off').count(), 1);
  await go(o, '/pins');
  await o.waitForSelector('#pinlist a:has-text("notes.md")');
  await o.fill('#pq', 'nothing like it');
  await o.waitForSelector('#pins-none:not([hidden])');
  await o.fill('#pq', 'NOTE');
  await o.click('#pinlist a:has-text("notes.md")');
  await ready(o);
  await unpin(o);
  await o.waitForSelector('#pins-empty:not([hidden])');
  await go(o, two.own);
  assert.equal(await o.locator('#unavailable').count(), 1);
  ok('a link is revoked and a pin deleted where the button was, after a yes');

  // --- The keyboard alone ---------------------------------------------------------------------
  const K = await person(browser);
  const k = K.page;
  const tabTo = async (id) => {
    for (let i = 0; i < 60; i++) {
      if (await k.evaluate((x) => document.activeElement.matches(x), id)) {
        const s = await k.evaluate(() => { const c = getComputedStyle(document.activeElement); return c.outlineStyle !== 'none' || c.boxShadow !== 'none'; });
        assert.ok(s, `${id} shows that it has the focus`);
        return;
      }
      await k.keyboard.press('Tab');
    }
    throw new Error(`never reached ${id}`);
  };
  await go(k, '/');
  await k.keyboard.type('typed');
  await k.keyboard.press('Control+Enter');
  await landed(k);
  await tabTo('#open-pin');
  await k.keyboard.press('Enter');
  await k.waitForURL('**/p/*');
  await ready(k);
  await tabTo('#share-open');
  await k.keyboard.press('Enter');
  await tabTo('#make-link');
  await k.keyboard.press('Enter');
  await k.waitForSelector('#made-text');
  learn(await k.textContent('#made-text'));
  await k.keyboard.press('Escape');
  await gone(k, '#share');
  assert.equal(await k.evaluate(() => document.activeElement.id), 'share-open');
  await tabTo('#unpin');
  await k.keyboard.press('Enter');
  assert.ok(await k.evaluate(() => document.activeElement.matches('.no')), 'the focus is on the harmless one');
  await k.keyboard.press('Escape');
  assert.equal(await k.evaluate(() => document.activeElement.id), 'unpin');
  await k.keyboard.press('Alt+n');
  await k.waitForURL(`${base}/`);
  ok('text, link, pin, another link and a second thought, from the keyboard alone');

  // --- A phone ----------------------------------------------------------------------------------
  const F = await person(browser, { phone: true, viewport: { width: 360, height: 740 }, theme: 'light' });
  const m = F.page;
  await go(m, '/');
  await accessible(m, 'an empty page on a phone');
  const small = await pin(m, 'a-rather-long-name-of-a-file-that-goes-on.md', '# Hi\n\nThere.');
  await accessible(m, 'the link on a phone');
  await go(m, small.own);
  await accessible(m, 'an own pin on a phone');
  await sharing(m);
  await accessible(m, 'its links on a phone');
  const tiny = await m.$$eval('#top a,#top button,.pinbar button,.pinbar a', (l) => l.filter((x) => x.checkVisibility()).map((x) => x.getBoundingClientRect()).filter((x) => x.width < 40 || x.height < 40).length);
  assert.equal(tiny, 0, 'every button is large enough for a finger');
  await go(m, f.link);
  await accessible(m, 'a folder on a phone');
  for (const at of ['/pins', '/me', '/signin', '/about', '/cli']) { await go(m, at); await accessible(m, `${at} on a phone`); }
  ok('a phone has all of it');

  // --- Scripts off -------------------------------------------------------------------------------
  const off = await browser.newContext({ javaScriptEnabled: false });
  const n = await off.newPage();
  await n.goto(f.link);
  assert.equal(await n.locator('#listing li').count(), 3);
  const dead = await n.$$eval('button', (l) => l.filter((x) => x.checkVisibility()).length).catch(() => 0);
  assert.equal(dead, 0);
  await n.click('#listing a:has-text("README.md")');
  await n.waitForSelector('#rendered h1');
  ok('with scripts off a link still opens');

  for (const x of [A, B, C, D, K, F]) await x.clean();
});
