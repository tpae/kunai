// The frame around every page: the bar, the shortcut, the theme,
// what works with scripts off, and the whole app from the keyboard alone.
// Usage: node s5-shell.cjs <base-url>
const { base, person, go, ready, pin, verdict, publish, folder, text, run, assert, fs } = require('./lib.cjs');

run('s5-shell', async (browser, ok) => {
  const dir = folder('demo', { 'README.md': '# Demo\n', 'src/main.rs': 'fn main() {}\n' });
  const pub = publish(dir, undefined, '--title', 'demo').link;
  const u = await person(browser, { signedIn: true });
  const { page } = u;
  const { link: note } = await pin(page, 'notes.md', '# Notes\n\nhello\n');
  const { link: csv } = await pin(page, 'rows.csv', 'name,n\nb,10\na,9\n');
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
  // No control that needs a script is offered.
  for (const url of [note, pub, `${base}${priv}`, `${base}/`, `${base}/pins`, `${base}/signin`, `${base}/me`]) {
    await o.goto(url);
    const dead = await o.$$eval('button', (bs) => bs.filter((b) => b.checkVisibility()).map((b) => b.id || b.textContent));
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

  // --- The bar: the same on every page, and it stays in view
  const bar = () => page.$$eval('#top a, #top button', (l) => l.filter((x) => x.checkVisibility()).map((x) => [x.getAttribute('aria-label'), Math.round(x.getBoundingClientRect().x)]));
  await go(page, note);
  const [was] = [await bar()];
  assert.strictEqual(was.length, 4);
  for (const at of ['/', '/pins', '/me', '/about', pub]) { await go(page, at); assert.deepStrictEqual(await bar(), was, at); }
  await go(page, '/pins');
  assert.strictEqual(await page.getAttribute('#to-mine', 'aria-current'), 'page');
  await go(page, '/cli');
  await page.evaluate(() => scrollTo(0, 1000));
  assert.strictEqual(await page.$eval('#top', (e) => Math.round(e.getBoundingClientRect().y)), 0);
  for (const w of [1041, 780, 360]) {
    await page.setViewportSize({ width: w, height: 800 });
    await go(page, `${base}${priv}`);
    const over = await page.$eval('.pinbar', (b) => { const r = b.getBoundingClientRect(); return [...b.querySelectorAll('.acts > :not([hidden]), h1')].filter((x) => x.getBoundingClientRect().right > r.right + 1 || x.getBoundingClientRect().width < 24).map((x) => x.id); });
    assert.deepStrictEqual(over, [], `squeezed out of the bar at ${w}`);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  ok('one bar, the same on every page and always in view, and nothing is squeezed out of the bar of a pin');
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
  await page.click('#theme');
  await turned(light);
  await go(page, '/me');
  assert.strictEqual(await back(), light, 'the choice holds on the next page');
  await page.emulateMedia({ colorScheme: 'light' });
  await page.click('#theme');
  await turned(dark);
  ok('the theme follows the system until it is switched, and the choice is kept');

  // --- One column: whatever a page shows, it starts and ends in the same place
  const { link: rs } = await pin(page, 'main.rs', 'fn main() {}\n');
  const { link: web } = await pin(page, 'index.html', '<h1>hi</h1>\n');
  const { link: plain } = await pin(page, 'notes.txt', 'plain\n');
  for (const w of [1440, 1000]) {
    await page.setViewportSize({ width: w, height: 900 });
    const edges = {};
    for (const [url, ...sels] of [[note, '#kind-icon', '.doc h1'], [csv, '#kind-icon', '.as-table'], [rs, '#kind-icon', '#rendered'], [web, '#kind-icon', '#rendered'], [plain, '#kind-icon'], [pub, '#kind-icon', '#files'],
      ['/', '.card'], ['/pins', '.search svg', '#pinlist svg'], ['/me', '#ways'], ['/cli', '.doc h1'], ['/plans', '.doc h1']]) {
      await go(page, url);
      for (const sel of sels) edges[`${url} ${sel}`] = await page.$eval(sel, (e) => Math.round(e.getBoundingClientRect().left));
    }
    assert.strictEqual(new Set(Object.values(edges)).size, 1, `at ${w}: ${JSON.stringify(edges, null, 1)}`);
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  ok('every page keeps to one column, with the same edge');
  await u.clean();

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
  await p.waitForSelector('#share-link');
  assert.strictEqual((await focus()).id, 'copy-landed');
  await tabTo((f) => f.id === 'keep-open');
  await p.keyboard.press('Enter');
  assert.strictEqual((await focus()).id, 'keep-passkey');
  await p.keyboard.press('Enter');
  await p.waitForFunction(() => /Kept with your passkey/.test(document.querySelector('#keep-it').textContent));
  await p.focus('#share-link');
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
  await tabTo((f) => f.id === 'share-open');
  await p.keyboard.press('Enter');
  await tabTo((f) => f.id === 'make-link');
  await p.keyboard.press('Enter');
  await p.waitForSelector('#made-text');
  await p.waitForFunction(() => document.querySelectorAll('#links li').length === 2);
  await tabTo((f) => /^Turn off the link/.test(f.words));
  await p.keyboard.press('Enter');
  assert(await p.evaluate(() => document.activeElement.matches('.no')), 'the focus is on no');
  await tabTo((f) => /^Turn off the link/.test(f.words), 'Shift+Tab');
  await p.keyboard.press('Enter');
  await p.waitForFunction(() => document.querySelectorAll('#links li').length === 1);
  ok(`all ${missed.length} controls of a pin page are reached with Tab, each with a visible focus; a link is made, copied and revoked`);

  await go(p, '/me');
  await tabTo((f) => f.id === 'sign-out');
  await p.keyboard.press('Enter');
  await p.waitForFunction(() => document.activeElement.matches('.no'));
  await tabTo((f) => /^Sign out/.test(f.words), 'Shift+Tab');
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
  await tabTo((f) => f.id === 'pick-folder');
  const [picker] = await Promise.all([p.waitForEvent('filechooser'), p.keyboard.press('Enter')]);
  await picker.setFiles(dir);
  await p.waitForSelector('#folder .picks');
  await p.focus('#fname');
  await tabTo((f) => f.words.includes('README.md'));
  await p.keyboard.press('Space');
  await p.waitForFunction(() => /^1 files?$/.test(document.querySelector('.folderbar .count').textContent.trim()));
  await tabTo((f) => f.id === 'publish');
  await p.keyboard.press('Enter');
  await p.waitForSelector('#open-pin');
  await go(p, await p.getAttribute('#open-pin', 'href'));
  await verdict(p);
  assert.deepStrictEqual(await p.$$eval('#listing > li', (l) => l.map((x) => x.dataset.name)), ['src']);
  ok('a folder is picked, a file unticked and the rest uploaded, from the keyboard alone');
  await k.clean();

  fs.rmSync(dir, { recursive: true, force: true });
});
