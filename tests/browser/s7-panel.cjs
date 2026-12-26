// The panel: favorites, saved links, a long list drawn only where it is in
// view, and search. Usage: node s7-panel.cjs <base-url>
const { base, person, go, pin: publish, newLink, details, sharing, accessible, tokens, run, assert } = require('./lib.cjs');

const book = (page) => page.evaluateHandle(() => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'book.js')));
const synced = async (page) => { await (await book(page)).evaluate((b) => b.sync(true)); };
const names = (page, list) => page.$$eval(`${list} li:not(.wait) .name`, (l) => l.map((x) => x.textContent));
const has = (page, list, want) => page.waitForFunction(([l, w]) => JSON.stringify([...document.querySelectorAll(`${l} li:not(.wait) .name`)].map((x) => x.textContent)) === JSON.stringify(w), [list, want]);

run('s7-panel', async (browser, ok) => {
  const u = await person(browser, { signedIn: true });
  const { page } = u;
  const a = await publish(page, 'alpha.md', '# a\n', { share: false });
  await publish(page, 'beta.md', '# b\n', { share: false });
  await publish(page, 'gamma.md', '# c\n', { share: false });

  // --- Favorites
  await go(page, '/pins');
  assert.strictEqual(await page.isVisible('#page-favorites'), false);
  await go(page, a.own);
  await synced(page);
  const posts = [];
  page.on('request', (r) => { if (r.method() === 'POST' && !r.url().endsWith('/api/v1/blocks')) posts.push([new URL(r.url()).pathname, (r.postDataBuffer() || []).length]); });
  await page.click('#star');
  await page.waitForSelector('#star[aria-pressed="true"]');
  await page.waitForSelector('#mine-list .star[aria-pressed="true"]');
  await synced(page);
  const bytes = posts.reduce((n, [, b]) => n + b, 0);
  assert.deepStrictEqual(posts.map(([to]) => to).filter((to) => to !== '/api/v1/unpin').sort(), ['/api/v1/publish', '/api/v1/stage/car']);
  assert(posts.every(([, b]) => b > 0) && bytes < 20000, JSON.stringify(posts));
  await go(page, '/pins');
  await has(page, '#page-favorites', ['alpha.md']);
  ok(`a star in the pin's header puts it in Favorites; that is one small write (${bytes} bytes)`);
  await page.waitForTimeout(1100); // stars are in order by the second
  await page.locator('#mine-list li', { hasText: 'gamma.md' }).locator('.star').click();
  await has(page, '#page-favorites', ['gamma.md', 'alpha.md']);
  await page.locator('#page-favorites li', { hasText: 'alpha.md' }).locator('.star').click();
  await has(page, '#page-favorites', ['gamma.md']);
  await accessible(page, 'pins with favorites');
  await synced(page);
  await go(page, a.own);
  await page.waitForSelector('#star[aria-pressed="false"]');
  ok('a star on every row does the same, and takes it away');

  // --- Saved links
  const r = await person(browser);
  await go(page, a.own);
  const link = await newLink(page, { label: 'for them' });
  await go(r.page, link);
  await r.page.click('#save-link');
  assert.strictEqual(await r.page.inputValue('#save-name'), 'alpha.md');
  await accessible(r.page, 'naming a saved link');
  await r.page.fill('#save-name', "Ada's notes");
  await r.page.click('#save-it');
  await r.page.waitForSelector('#save-link[aria-pressed="true"]');
  await synced(r.page);
  const token = link.split('/s/')[1];
  assert(tokens.has(token));
  r.clean('no request but the link\'s own carries the token');
  assert(!r.requests.some((x) => x.includes(Buffer.from("Ada's notes"))));
  await go(r.page, '/pins');
  await has(r.page, '#page-saved', ["Ada's notes"]);
  await r.page.click('#page-saved li a');
  await r.page.waitForURL(link);
  // A page that says something else is wrong says nothing about the link.
  const u404 = await r.page.goto(`${link}/files/no/such/file`);
  assert(u404.status() >= 400 && await r.page.isHidden('#turned-off'));
  await r.page.waitForSelector('html[data-ready]');
  await r.page.waitForTimeout(500);
  await go(r.page, '/pins');
  await has(r.page, '#page-saved', ["Ada's notes"]);
  assert.doesNotMatch(await r.page.textContent('#page-saved'), /Ended/);
  r.bad.splice(0, r.bad.length, ...r.bad.filter((b) => !/status of 404/.test(JSON.stringify(b))));
  ok('a reader keeps a link under a name of their own; neither is in any request but the link\'s own, and it opens from the list');
  await sharing(page);
  await page.click('#links .revoke');
  await page.click('#really-revoke');
  await page.waitForFunction(() => /Revoked/.test(document.querySelector('#links-note').textContent));
  assert.doesNotMatch(await r.page.textContent('#page-saved'), /Ended/);
  await go(r.page, link);
  await r.page.waitForSelector('#was-saved');
  assert.match(await r.page.textContent('#main'), /Ada's notes/);
  await accessible(r.page, 'a saved link that ended');
  await go(r.page, '/pins');
  await r.page.waitForSelector('#page-saved li.ended');
  assert.match(await r.page.textContent('#page-saved'), /Ended/);
  // The list is drawn again whenever something of it is read: between the
  // two clicks too, and what was asked stays asked.
  const again = () => r.page.evaluate(() => document.dispatchEvent(new CustomEvent('book-changed')));
  await r.page.click('#page-saved .forget');
  await again();
  await again();
  assert.strictEqual(await r.page.locator('#page-saved .forget.sure').count(), 1, 'drawn again, the question is gone');
  await r.page.evaluate(() => document.activeElement.blur());
  await r.page.waitForFunction(() => !document.querySelector('#page-saved .forget.sure'));
  await again();
  assert.strictEqual(await r.page.locator('#page-saved .forget.sure').count(), 0, 'left, it is asked still');
  await r.page.click('#page-saved .forget');
  await r.page.click('#page-saved .forget.sure');
  await r.page.waitForSelector('#page-saved', { state: 'hidden' });
  ok('a saved link that has ended shows as ended, once it was opened; it can be taken off the list');

  // --- A pin that was removed without a word to the list
  const lost = await publish(page, 'lost.md', '# lost\n', { share: false });
  await synced(page);
  await (await page.evaluateHandle(() => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js')))).evaluate(async (k) => {
    await k.postCBOR('/api/v1/unpin', k.K.prepare_unpin(await k.getSeed(), 3, location.origin, undefined, k.now()));
  });
  await go(page, '/');
  await has(page, '#mine-list', ['lost.md', 'gamma.md', 'beta.md', 'alpha.md']);
  await go(page, lost.own);
  await page.waitForSelector('#unavailable[data-status="410"]');
  await has(page, '#mine-list', ['gamma.md', 'beta.md', 'alpha.md']);
  await synced(page);
  u.bad.splice(0, u.bad.length, ...u.bad.filter((b) => !/status of 410/.test(JSON.stringify(b))));
  await go(page, a.own);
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
  await go(p.page, '/');
  await has(p.page, '#mine-list', ['gamma.md', 'beta.md', 'alpha.md', 'note 699', 'note 698']);
  assert.match(await p.page.textContent('#to-mine .count'), /703/);
  const drawn = () => p.page.locator('#pinlist li').count();
  const files = () => book(p.page).then((b) => b.evaluate((x) => x.seen().shards.filter((s) => s.read).length));
  const first = await files();
  assert(first < 6, `${first} files of the index were read to show the first rows`);
  await go(p.page, '/pins');
  await p.page.waitForSelector('#pinlist li:not(.wait)');
  assert(await drawn() < 60, `${await drawn()} rows are drawn`);
  await p.page.$eval('.scroll:has(#pinlist)', (e) => { e.scrollTop = e.scrollHeight; });
  await p.page.waitForFunction(() => [...document.querySelectorAll('#pinlist .name')].some((x) => x.textContent === 'note 000'));
  assert(await drawn() < 60);
  assert(await files() > first);
  await accessible(p.page, 'the end of a long list');
  ok(`700 pins: the last five are beside every page, from ${first} of 12 files; the rest are read as the list is scrolled, with at most 60 rows drawn`);

  await go(p.page, '/');
  await p.page.click('#open-search');
  await p.page.waitForFunction(() => document.querySelector('#q').dataset.ready === 'true');
  const before = p.requests.length;
  await p.page.type('#q', 'note 12');
  const want = Array.from({ length: 700 }, (_, i) => `note ${String(699 - i).padStart(3, '0')}`).filter((n) => n.includes('12'));
  await p.page.waitForSelector(`#found li[aria-setsize="${want.length}"]`);
  const top = await names(p.page, '#found');
  assert(top.length >= 9, `${top.length} rows are drawn`);
  assert.deepStrictEqual(top, want.slice(0, top.length));
  await p.page.$eval('#find .results', (e) => { e.scrollTop = e.scrollHeight; });
  await p.page.waitForFunction((last) => [...document.querySelectorAll('#found .name')].some((x) => x.textContent === last), want[want.length - 1]);
  assert.strictEqual(p.requests.length, before);
  await p.page.fill('#q', 'NOTE gamma');
  await p.page.waitForSelector('#found-none:not([hidden])');
  ok('search finds pins by name in all of the list, in the browser, with nothing sent');

  // --- Pins as a page, on a phone
  await p.page.setViewportSize({ width: 390, height: 844 });
  await go(p.page, '/pins');
  await p.page.waitForSelector('#pinlist li:not(.wait)');
  assert(await p.page.locator('#pinlist li').count() < 40);
  await has(p.page, '#page-favorites', ['gamma.md']);
  await accessible(p.page, 'pins on a phone');
  await p.page.click('#types [data-type="folder"]');
  await p.page.waitForFunction(() => [...document.querySelectorAll('#pinlist .name')].map((x) => x.textContent)[0] === 'note 697');
  await p.page.click('#types [data-type=""]');
  await p.page.locator('#pinlist li', { hasText: 'beta.md' }).locator('.star').click();
  await has(p.page, '#page-favorites', ['beta.md', 'gamma.md']);
  await p.page.click('#page-favorites li a');
  await p.page.waitForSelector('html[data-ready]');
  await p.page.waitForSelector('#star[aria-pressed="true"]');
  assert(await p.page.isVisible('#star'), 'the star is in the header of a phone too');
  await accessible(p.page, 'a favorite on a phone');
  ok('the same on a phone: favorites first, a star on each row and in the header');
  u.clean(); r.clean(); p.clean();
});
