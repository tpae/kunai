// The frame around every page: your pins, search, shortcuts, the theme,
// what works with scripts off, and the whole app from the keyboard alone.
// Usage: node s5-shell.cjs <base-url>
const { base, gone, still, person, go, ready, pin, verdict, publish, folder, text, run, clipboard, assert, fs, accessible } = require('./lib.cjs');

run('s5-shell', async (browser, ok) => {
  const dir = folder('demo', { 'README.md': '# Demo\n', 'src/main.rs': 'fn main() {}\n' });
  const pub = publish(dir, undefined, '--title', 'demo').link;
  const u = await person(browser, { signedIn: true });
  const { page } = u;
  const { link: note } = await pin(page, 'notes.md', '# Notes\n\nhello\n');
  const { link: csv, own: csvOwn } = await pin(page, 'rows.csv', 'name,n\nb,10\na,9\n');
  const { own: priv } = await pin(page, 'deploy-plan.md', '# Plan\n\nhush\n', { share: false });

  // --- Scripts off
  const off = await browser.newContext({ javaScriptEnabled: false });
  const o = await off.newPage();
  await o.goto(note);
  assert.strictEqual(await o.textContent('#rendered h1'), 'Notes');
  assert(await o.isVisible('#rendered h1'));
  await o.goto(csv);
  assert.strictEqual(await o.locator('#rendered table.rows tbody tr:visible').count(), 2);
  await o.goto(pub);
  assert(await o.isVisible('#listing'));
  await o.click('#listing a >> text=src');
  await o.click('#listing a >> text=main.rs');
  assert.match(await o.textContent('#rendered'), /fn main/);
  await o.goto(`${base}${priv}`);
  assert(await o.isVisible('#private-pin') && !(await o.content()).includes('hush'));
  // No control that needs a script is offered. The browser itself opens a popover.
  for (const url of [note, pub, `${base}${priv}`, `${base}/`, `${base}/pins`, `${base}/signin`, `${base}/me`]) {
    await o.goto(url);
    const dead = await o.$$eval('button', (bs) => bs.filter((b) => b.checkVisibility() && !b.popoverTargetElement).map((b) => b.id || b.textContent));
    assert.deepStrictEqual(dead, [], `buttons without scripts at ${url}`);
  }
  await off.close();
  ok('with scripts off: a link to a text, a table or a folder shows its content, a pin without one says that it is private, and no dead buttons');
  assert.strictEqual(await text(note), '# Notes\n\nhello\n');
  const curl = await fetch(note, { headers: { accept: '*/*' } });
  assert.match(curl.headers.get('content-type'), /^text\/plain/);
  assert.strictEqual(curl.headers.get('x-content-type-options'), 'nosniff');
  ok('without asking for HTML a pin is its raw text, as text/plain with nosniff');

  // --- Nothing from elsewhere, nothing inline
  const page1 = await fetch(note, { headers: { accept: 'text/html' } });
  const csp = page1.headers.get('content-security-policy');
  assert(!/unsafe-inline|https?:|\*/.test(csp), csp);
  // The import map is in the page, and the policy names its hash.
  const whole = await page1.text();
  const map = whole.match(/<script type="importmap">([^<]*)<\/script>/);
  assert(csp.includes(`'sha256-${require('crypto').createHash('sha256').update(map[1]).digest('base64')}'`), 'the import map is not the one the policy allows');
  const html = whole.replace(map[0], '');
  assert(!/<script(?![^>]*\ssrc=)|\sstyle=|\son\w+=|<style/i.test(html), 'inline script or style');
  ok(`the policy allows no other host and no inline script or style: ${csp}`);

  // --- The sidebar: every entry does its own thing, and one button its width
  const list = (sel) => page.$$eval(`${sel} li`, (ls) => ls.filter((l) => l.checkVisibility()).map((l) => l.textContent.trim()));
  const width = () => page.$eval('#sidebar', (e) => Math.round(e.getBoundingClientRect().width));
  await go(page, note);
  assert.strictEqual(await width(), 256, 'open on a wide screen');
  assert.strictEqual((await list('#mine-list')).length, 3);
  assert.strictEqual(await page.textContent('#to-mine .count'), '3');
  assert.match(await page.textContent('#account'), /Free, \d+%/);
  assert(u.requests.some((r) => /\/api\/v1\/(account|usage)/.test(r.toString('latin1'))));
  assert.strictEqual(await page.getAttribute('#side-toggle', 'aria-expanded'), 'true');
  const spots = () => page.evaluate(() => Object.fromEntries(['.newpin svg', '#open-search svg', '#to-mine svg'].map((s) => { const r = document.querySelector(s).getBoundingClientRect(); return [s, [Math.round(r.x), Math.round(r.y)]]; })));
  const row = () => page.$eval('#side-toggle', (e) => Math.round(e.getBoundingClientRect().y));
  const [was, wasRow] = [await spots(), await row()];
  await page.click('#side-toggle');
  assert.strictEqual(await width(), 58);
  assert.deepStrictEqual(await spots(), was, 'the icons moved');
  assert.strictEqual(await row(), wasRow, 'the toggle left its row');
  assert.deepStrictEqual(await page.$eval('#side-toggle', (b) => [b.getAttribute('aria-expanded'), b.getAttribute('aria-label')]), ['false', 'Expand sidebar']);
  await go(page, note);
  assert.strictEqual(await width(), 58, 'the choice holds on the next page');
  assert.deepStrictEqual(await list('#mine-list'), []);
  await accessible(page, 'Narrow sidebar');
  await page.click('#open-search');
  assert(await page.isVisible('#find'));
  assert.strictEqual(await width(), 58, 'search left the sidebar alone');
  await page.keyboard.press('Escape');
  await page.click('#account');
  assert(await page.isVisible('#side-menu a[href="/me"]') && await page.isVisible('#side-menu a[href="/about"]'));
  assert.strictEqual(await width(), 58, 'the menu left the sidebar alone');
  await accessible(page, 'Menu');
  await page.keyboard.press('Escape');
  await gone(page, '#side-menu');
  await page.click('#to-mine');
  await page.waitForURL(`${base}/pins`);
  await ready(page);
  assert.strictEqual(await width(), 58, 'Pins left the sidebar alone');
  assert.strictEqual(await page.getAttribute('#to-mine', 'aria-current'), 'page');
  await page.click('#side-toggle');
  assert.strictEqual(await width(), 256);
  ok('search opens a box, Pins a page, the account a menu; only the first button changes the width, and it is remembered');

  // --- Search, in this browser only
  await go(page, note);
  const before = u.requests.length;
  await page.keyboard.press('Control+k');
  assert.strictEqual(await page.evaluate(() => document.activeElement.id), 'q');
  assert.strictEqual((await list('#found')).length, 3, 'the newest are there before a word is typed');
  await page.keyboard.type('PLAN dep');
  assert.deepStrictEqual(await list('#found'), ['deploy-plan.md']);
  await accessible(page, 'Search');
  await page.keyboard.press('ArrowDown');
  assert.match(await page.evaluate(() => document.activeElement.textContent), /deploy-plan/);
  await page.keyboard.press('ArrowUp');
  await page.fill('#q', 'nothing like it');
  assert.deepStrictEqual(await list('#found'), []);
  assert(await page.isVisible('#found-none'));
  await page.mouse.click(20, 700);
  await gone(page, '#find'); // a press beside the box shuts it
  await page.waitForTimeout(300);
  assert.strictEqual(u.requests.length, before, 'searching sent a request');
  await page.keyboard.press('Control+k');
  await page.fill('#q', 'csv');
  await page.keyboard.press('Enter');
  await page.waitForURL(`${base}${csvOwn}`);
  await ready(page);
  ok('search filters your own pins in the browser and sends nothing; Enter opens the first');

  // --- The details: one button, one panel
  const toggle = () => page.getAttribute('#details-toggle', 'aria-expanded');
  assert.strictEqual(await page.locator('[data-do="rail"]:visible').count(), 1, 'one way in');
  assert.strictEqual(await page.getAttribute('#details-toggle', 'aria-label'), 'Details');
  await page.click('#details-toggle');
  assert(await page.isVisible('#history') && !(await page.isVisible('#link-panel')));
  assert.match(await page.textContent('#share-count'), /share link/);
  assert.strictEqual(await toggle(), 'true');
  await page.waitForFunction(() => document.querySelector('#kept-until').textContent !== '');
  assert.strictEqual(await page.textContent('.kept'), 'Kept until you unpin it. These are addresses, not share links.');
  for (const [id, whole] of [['latest-address', await page.$eval('#pin', (e) => e.dataset.pin)], ['permalink', await page.$eval('#pin', (e) => e.dataset.version)]]) {
    await page.click(`[data-copies="${id}"]`);
    assert.strictEqual(await clipboard(page), whole);
  }
  await page.waitForFunction(() => !document.querySelector('[data-said]'));
  await accessible(page, 'Details');
  await go(page, note);
  assert(await page.isVisible('#details'), 'it stays as it was left');
  assert.strictEqual(await page.locator('[data-do="rail"]:visible').count(), 1, 'one way out');
  await page.click('#details-toggle');
  await gone(page, '#details');
  assert.strictEqual(await toggle(), 'false');
  assert.strictEqual(await page.evaluate(() => document.activeElement.id), 'details-toggle');
  await page.click('#details-toggle');
  await still(page);
  for (const w of [1041, 1100, 900, 780]) {
    await page.setViewportSize({ width: w, height: 800 });
    const over = await page.$eval('.pinbar', (b) => { const r = b.getBoundingClientRect(); return [...b.querySelectorAll('.acts > :not([hidden]), h1')].filter((x) => x.getBoundingClientRect().right > r.right + 1 || x.getBoundingClientRect().width < 24).map((x) => x.id); });
    assert.deepStrictEqual(over, [], `squeezed out of the bar at ${w}`);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  if (await page.isVisible('#details')) await page.click('#details-toggle');
  ok('one Details button opens and closes one panel, and the bar holds with everything open');
  await page.keyboard.press('Alt+n');
  await page.waitForURL(`${base}/`);
  await ready(page);
  await page.fill('#text', 'draft');
  await page.evaluate(() => document.activeElement.blur());
  await page.keyboard.press('Alt+n');
  await page.waitForTimeout(200);
  assert.strictEqual(await page.inputValue('#text'), 'draft', 'a draft survives the shortcut');
  ok('the shortcut opens a new pin, and never throws a draft away');

  // --- A table sorts, numbers as numbers
  await go(page, csv);
  const col = () => page.$$eval('#rendered tbody tr', (rs) => rs.map((r) => r.children[1].textContent));
  await page.click('#rendered th:nth-child(2) button');
  assert.deepStrictEqual(await col(), ['9', '10']);
  assert.strictEqual(await page.getAttribute('#rendered th:nth-child(2)', 'aria-sort'), 'ascending');
  await page.click('#rendered th:nth-child(2) button');
  assert.deepStrictEqual(await col(), ['10', '9']);
  await page.click('[data-show="source"]');
  assert.match(await page.textContent('.as-source'), /name,n/);
  assert(await page.isVisible('.as-source') && !(await page.isVisible('.as-table')));
  ok('a data pin sorts by a column both ways, numbers as numbers; its source is one press away');

  // --- The theme
  const back = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  // The browser takes a picture of the old theme first, and fades from it.
  const turned = (to) => page.waitForFunction((c) => getComputedStyle(document.body).backgroundColor === c, to, { timeout: 400 });
  await page.emulateMedia({ colorScheme: 'light' });
  await go(page, note);
  const light = await back();
  await page.emulateMedia({ colorScheme: 'dark' });
  const dark = await back();
  assert.notStrictEqual(light, dark);
  await page.click('#account');
  await page.click('#side-menu [data-do="theme"]');
  await turned(light);
  await go(page, '/me');
  assert.strictEqual(await back(), light, 'the choice holds on the next page');
  await page.emulateMedia({ colorScheme: 'light' });
  await page.click('#account');
  await page.click('#side-menu [data-do="theme"]');
  await turned(dark);
  ok('the theme follows the system until it is switched, and the choice is kept');

  // --- One column: whatever a page shows, it starts and ends in the same place
  const { link: rs } = await pin(page, 'main.rs', 'fn main() {}\n');
  const { link: web } = await pin(page, 'index.html', '<h1>hi</h1>\n');
  const { link: plain } = await pin(page, 'notes.txt', 'plain\n');
  for (const w of [1440, 1000]) {
    await page.setViewportSize({ width: w, height: 900 });
    const edges = {};
    for (const [url, ...sels] of [[note, '.by', '#rendered .doc, .doc'], [csv, '.by', '#content'], [rs, '.by', '#content'], [web, '.by', '#content'], [plain, '.by'], [pub, '.by', '#content'],
      ['/', '.composer'], ['/pins', '.pinshead', '#pinlist'], ['/me', '.me'], ['/cli', '.doc'], ['/plans', '.doc']]) {
      await go(page, url);
      for (const sel of sels) edges[`${url} ${sel}`] = await page.$eval(sel, (e) => { const b = e.getBoundingClientRect(); const s = getComputedStyle(e); return [b.left + parseFloat(s.paddingLeft), b.right - parseFloat(s.paddingRight)].map(Math.round).join('-'); });
    }
    await go(page, '/pins');
    edges.empty = await page.$eval('#pins-empty', (e) => { e.hidden = false; const b = e.getBoundingClientRect(); const s = getComputedStyle(e); return [b.left + parseFloat(s.paddingLeft), b.right - parseFloat(s.paddingRight)].map(Math.round).join('-'); });
    assert.strictEqual(new Set(Object.values(edges)).size, 1, `at ${w}: ${JSON.stringify(edges, null, 1)}`);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  ok('every page keeps to one column, with the same edges');
  u.clean();

  // --- The keyboard alone: a new pin, a passkey, reading, a folder
  const k = await person(browser);
  const p = k.page;
  const focus = () => p.evaluate(() => {
    const e = document.activeElement;
    const s = getComputedStyle(e);
    const f = e.closest('.card,.landed-link,.search,label') || e;
    return { id: e.id, tag: e.tagName, words: (e.getAttribute('aria-label') || e.textContent || e.value || '').trim().slice(0, 40), visible: e === document.body || (s.outlineStyle !== 'none' && parseFloat(s.outlineWidth) > 0) || s.boxShadow !== 'none' || s.borderBottomStyle !== 'none' || getComputedStyle(f).outlineStyle !== 'none' };
  });
  const tabTo = async (test, key = 'Tab') => {
    for (let i = 0; i < 80; i++) {
      await p.keyboard.press(key);
      const f = await focus();
      assert(f.visible, `no visible focus on ${JSON.stringify(f)}`);
      if (test(f)) return f;
    }
    throw new Error(`not reached with ${key}: ${test}`);
  };
  await go(p, '/');
  await p.keyboard.type('# By hand\n\nNo mouse.\n');
  await tabTo((f) => f.id === 'publish');
  await p.keyboard.press('Enter');
  await p.waitForSelector('.landing');
  assert.strictEqual(await p.evaluate(() => document.activeElement.tagName), 'H1', 'the result is announced');
  await tabTo((f) => f.id === 'copy-share');
  await p.keyboard.press('Enter');
  await p.waitForSelector('#share-link');
  assert.strictEqual((await focus()).id, 'copy-landed');
  await tabTo((f) => f.id === 'keep-open');
  await p.keyboard.press('Enter');
  assert.strictEqual((await focus()).id, 'keep-passkey');
  await p.keyboard.press('Enter');
  await p.waitForFunction(() => /This pin is yours/.test(document.querySelector('#keep-it').textContent));
  await p.focus('#landed h1');
  await tabTo((f) => f.id === 'open-pin');
  await p.keyboard.press('Enter');
  await p.waitForURL(/\/p\//);
  await ready(p);
  await verdict(p);
  ok('a new pin, its link, its passkey and opening it, from the keyboard alone');

  // Every control on the page is reached, in both directions.
  const missed = await p.evaluate(() => [...document.querySelectorAll('a[href],button,input,textarea,summary')].filter((e) => e.checkVisibility() && !e.disabled && e.tabIndex >= 0 && !e.closest('[inert]')).map((e, i) => { e.dataset.reach = i; return i; }));
  const reached = new Set();
  await p.evaluate(() => { document.activeElement.blur(); });
  for (let i = 0; i < missed.length + 5; i++) {
    await p.keyboard.press('Tab');
    const r = await p.evaluate(() => document.activeElement.dataset.reach);
    if (r !== undefined) reached.add(Number(r));
    assert((await focus()).visible, `no visible focus on ${JSON.stringify(await focus())}`);
  }
  const lost = missed.filter((i) => !reached.has(i));
  assert.deepStrictEqual(await p.evaluate((l) => l.map((i) => document.querySelector(`[data-reach="${i}"]`).outerHTML.slice(0, 100)), lost), []);
  await tabTo((f) => f.id === 'share-link');
  await p.keyboard.press('Enter');
  assert.match((await focus()).words, /^1 hour/);
  await tabTo((f) => f.id === 'link-label');
  await p.keyboard.type('By hand');
  await tabTo((f) => f.id === 'make-link');
  await p.keyboard.press('Enter');
  await p.waitForSelector('#made-text');
  await tabTo((f) => f.words === 'Revoke By hand');
  await p.keyboard.press('Enter');
  assert.strictEqual((await focus()).id, 'really-revoke');
  await p.keyboard.press('Enter');
  await p.waitForFunction(() => /^Revoked/.test(document.querySelector('#links-note').textContent));
  ok('a link is made, copied and revoked from the keyboard alone');
  await go(p, p.url());
  await verdict(p);
  await tabTo((f) => f.id === 'details-toggle');
  await p.keyboard.press('Enter');
  await tabTo((f) => f.id === 'verify-toggle');
  await p.keyboard.press('Enter');
  assert(await p.isVisible('#verified'));
  assert.strictEqual((await focus()).id, 'verified', 'the panel is read out');
  ok(`all ${missed.length} controls of a pin page are reached with Tab, each with a visible focus`);

  await go(p, '/me');
  await tabTo((f) => f.id === 'sign-out');
  await p.keyboard.press('Enter');
  // The question comes once the key's state is known, and takes the focus.
  await p.waitForFunction(() => document.activeElement.id === 'really-out');
  assert((await focus()).visible, 'no visible focus on the question');
  await p.keyboard.press('Enter');
  await p.waitForURL(`${base}/`);
  await go(p, '/signin');
  await tabTo((f) => f.id === 'passkey-go');
  await p.keyboard.press('Enter');
  await p.waitForURL(`${base}/pins`);
  await p.waitForSelector('#pinlist li:not(.wait)');
  ok('signing out and in with a passkey, from the keyboard alone');

  await go(p, '/');
  p.on('filechooser', () => {}); // catches it from here on, not only once Enter is on its way
  await tabTo((f) => f.id === 'add-files', 'Shift+Tab');
  await p.keyboard.press('Enter');
  await p.keyboard.press('ArrowDown');
  assert.strictEqual((await focus()).id, 'pick-folder');
  const [picker] = await Promise.all([p.waitForEvent('filechooser'), p.keyboard.press('Enter')]);
  await picker.setFiles(dir);
  await p.waitForSelector('#folder .picks');
  await p.focus('#fname');
  await tabTo((f) => f.words.includes('README.md'));
  await p.keyboard.press('Space');
  await p.waitForFunction(() => /^1 file selected/.test(document.querySelector('.folderbar .count').textContent.trim()));
  await tabTo((f) => f.id === 'publish');
  await p.keyboard.press('Enter');
  await p.waitForSelector('#open-pin');
  await go(p, await p.getAttribute('#open-pin', 'href'));
  await verdict(p);
  assert.deepStrictEqual(await p.$$eval('#listing > li', (l) => l.map((x) => x.dataset.name)), ['src']);
  ok('a folder is picked, a file unticked and the rest uploaded, from the keyboard alone');
  k.clean();

  // --- On a phone the panel is a drawer that holds the focus
  const m = await person(browser, { phone: true, viewport: { width: 390, height: 844 } });
  await go(m.page, note);
  await m.page.click('[data-do="sheet-versions"]');
  for (let i = 0; i < 12; i++) {
    await m.page.keyboard.press('Tab');
    assert(await m.page.evaluate(() => !!document.activeElement.closest('.rail')), 'focus left the open sheet');
  }
  await m.page.keyboard.press('Escape');
  assert.strictEqual(await m.page.evaluate(() => document.documentElement.dataset.sheet || ''), '');
  assert.strictEqual(await m.page.evaluate(() => document.activeElement.dataset.do), 'sheet-versions');
  ok('on a phone the sheet holds the focus, and Escape gives it back');
  m.clean();
  fs.rmSync(dir, { recursive: true, force: true });
});
