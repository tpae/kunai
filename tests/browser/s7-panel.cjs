// The list of pins: a long one drawn only where it is in view, the filter,
// links that were saved while the app still offered to, and pins that were
// removed elsewhere. Usage: node s7-panel.cjs <base-url>
const { base, person, go, pin: publish, sharing, sure, accessible, run, assert } = require('./lib.cjs');

const book = (page) => page.evaluateHandle(() => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'book.js')));
const synced = async (page) => { await (await book(page)).evaluate((b) => b.sync(true)); };
const names = (page, list) => page.$$eval(`${list} li:not(.wait) .name`, (l) => l.map((x) => x.textContent));
const has = (page, list, want) => page.waitForFunction(([l, w]) => JSON.stringify([...document.querySelectorAll(`${l} li:not(.wait) .name`)].map((x) => x.textContent)) === JSON.stringify(w), [list, want]);

run('s7-panel', async (browser, ok) => {
  const u = await person(browser, { signedIn: true });
  const { page } = u;
  const a = await publish(page, 'alpha.md', '# a\n');
  await publish(page, 'beta.md', '# b\n', { share: false });
  await publish(page, 'gamma.md', '# c\n', { share: false });

  // --- Links that were saved
  const r = await person(browser, { signedIn: true });
  await (await book(r.page)).evaluate((b, link) => b.change({ op: 'save', link, name: "Ada's notes", at: Math.floor(Date.now() / 1000) }), a.link);
  await synced(r.page);
  assert(!r.requests.some((x) => x.includes(Buffer.from("Ada's notes"))));
  await go(r.page, '/pins');
  await has(r.page, '#saved', ["Ada's notes"]);
  assert.strictEqual(await r.page.isVisible('#pins-empty'), false);
  await accessible(r.page, 'pins with a saved link');
  await r.page.click('#saved li a');
  await r.page.waitForURL(a.link);
  // A page that says something else is wrong says nothing about the link.
  const u404 = await r.page.goto(`${a.link}/files/no/such/file`);
  assert(u404.status() >= 400 && await r.page.isHidden('#turned-off'));
  await r.page.waitForSelector('html[data-ready]');
  await r.page.waitForTimeout(500);
  await go(r.page, '/pins');
  await has(r.page, '#saved', ["Ada's notes"]);
  assert.strictEqual(await r.page.locator('#saved li.ended').count(), 0);
  r.bad.splice(0, r.bad.length, ...r.bad.filter((b) => !/status of 404/.test(JSON.stringify(b))));
  ok("a link that was saved is still in the list and opens; neither it nor its name is in any request but the link's own");
  await go(page, a.own);
  await sharing(page);
  await sure(page, '#links .revoke');
  await page.waitForSelector('#links li', { state: 'detached' });
  await go(r.page, a.link);
  await r.page.waitForSelector('#was-saved');
  assert.match(await r.page.textContent('#main'), /Ada's notes/);
  await accessible(r.page, 'a saved link that ended');
  await go(r.page, '/pins');
  await r.page.waitForSelector('#saved li.ended');
  // The list is drawn again whenever something of it is read: what was asked stays asked.
  const again = () => r.page.evaluate(() => document.dispatchEvent(new CustomEvent('book-changed')));
  await r.page.click('#saved button');
  await again();
  assert.strictEqual(await r.page.locator('#saved .asks').count(), 1, 'drawn again, the question is gone');
  await r.page.click('#saved .asks .yes');
  await r.page.waitForSelector('#saved li', { state: 'detached' });
  await r.page.waitForSelector('#pins-empty:not([hidden])');
  ok('one that has ended shows as ended, once it was opened; it can be taken off the list');

  // --- A pin that was removed without a word to the list
  const lost = await publish(page, 'lost.md', '# lost\n', { share: false });
  await synced(page);
  await (await page.evaluateHandle(() => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js')))).evaluate(async (k) => {
    await k.postCBOR('/api/v1/unpin', k.K.prepare_unpin(await k.getSeed(), 3, location.origin, undefined, k.now()));
  });
  await go(page, '/pins');
  await has(page, '#pinlist', ['lost.md', 'gamma.md', 'beta.md', 'alpha.md']);
  await go(page, lost.own);
  await page.waitForSelector('#unavailable[data-status="410"]');
  await go(page, '/pins');
  await has(page, '#pinlist', ['gamma.md', 'beta.md', 'alpha.md']);
  await synced(page);
  u.bad.splice(0, u.bad.length, ...u.bad.filter((b) => !/status of 410/.test(JSON.stringify(b))));
  ok('opening a pin that was removed elsewhere takes it off a list that did not know');

  // --- A long list
  await (await book(page)).evaluate(async (b) => {
    const t = Math.floor(Date.now() / 1000) - 5000;
    const kinds = ['text', 'code', 'folder', 'data', 'html'];
    await b.change(...Array.from({ length: 700 }, (_, i) => ({ op: 'put', row: { i: i + 10, name: `note ${String(i).padStart(3, '0')}`, kind: kinds[i % 5], size: 100, n: 1, created: t + i, updated: t + i } })));
    await b.sync(true);
  });
  const p = await person(browser);
  await go(p.page, '/signin');
  const seed = await (await page.evaluateHandle(() => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js')))).evaluate((k) => k.exportSeed());
  await p.page.setInputFiles('#seed-import', { name: 'k.txt', mimeType: 'text/plain', buffer: Buffer.from(seed) });
  await p.page.waitForURL(`${base}/pins`);
  await go(p.page, '/pins');
  await p.page.waitForSelector('#pinlist li:not(.wait)');
  assert.deepStrictEqual((await names(p.page, '#pinlist')).slice(0, 5), ['gamma.md', 'beta.md', 'alpha.md', 'note 699', 'note 698']);
  assert.match(await p.page.textContent('#pin-count'), /703/);
  const drawn = () => p.page.locator('#pinlist li').count();
  const files = () => book(p.page).then((b) => b.evaluate((x) => x.seen().shards.filter((s) => s.read).length));
  const first = await files();
  assert(first < 6, `${first} files of the index were read to show the first rows`);
  assert(await drawn() < 60, `${await drawn()} rows are drawn`);
  await p.page.evaluate(() => scrollTo(0, document.documentElement.scrollHeight));
  await p.page.waitForFunction(() => [...document.querySelectorAll('#pinlist .name')].some((x) => x.textContent === 'note 000'));
  assert(await drawn() < 60);
  assert(await files() > first);
  await accessible(p.page, 'the end of a long list');
  ok(`700 pins: the first are there from ${first} of 12 files; the rest are read as the list is scrolled, with at most 60 rows drawn`);

  await go(p.page, '/pins');
  await p.page.click('#pq');
  await p.page.waitForFunction(() => document.querySelector('#pq').dataset.ready === 'true');
  const before = p.requests.length;
  await p.page.type('#pq', 'note 12');
  const want = Array.from({ length: 700 }, (_, i) => `note ${String(699 - i).padStart(3, '0')}`).filter((n) => n.includes('12'));
  await p.page.waitForSelector(`#pinlist li[aria-setsize="${want.length}"]`);
  const top = await names(p.page, '#pinlist');
  assert(top.length >= 9, `${top.length} rows are drawn`);
  assert.deepStrictEqual(top, want.slice(0, top.length));
  assert.strictEqual(p.requests.length, before);
  await p.page.fill('#pq', 'NOTE gamma');
  await p.page.waitForSelector('#pins-none:not([hidden])');
  await p.page.fill('#pq', 'GAM');
  await has(p.page, '#pinlist', ['gamma.md']);
  await p.page.keyboard.press('Enter');
  await p.page.waitForURL('**/p/*');
  ok('the filter finds pins by name in all of the list, in the browser, with nothing sent; Enter opens the first');

  await p.page.setViewportSize({ width: 390, height: 844 });
  await go(p.page, '/pins');
  await p.page.waitForSelector('#pinlist li:not(.wait)');
  assert(await drawn() < 40);
  await accessible(p.page, 'pins on a phone');
  ok('the same on a phone');
  await u.clean(); await r.clean(); await p.clean();
});
