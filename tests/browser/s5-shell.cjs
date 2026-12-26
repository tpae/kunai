// What is around every page: the one line at the bottom, its verbs, panels
// and keys, search, the versions at the edge, the theme, the one column, what
// works with scripts off, and the whole app from the keyboard alone.
// Usage: node s5-shell.cjs <base-url>
const { base, person, go, ready, pin, newVersion, verdict, verb, publish, folder, text, run, assert, fs, accessible } = require('./lib.cjs');

run('s5-shell', async (browser, ok) => {
  const dir = folder('demo', { 'README.md': '# Demo\n', 'src/main.rs': 'fn main() {}\n' });
  const pub = publish(dir, undefined, '--title', 'demo').link;
  const u = await person(browser, { signedIn: true });
  const { page } = u;
  const { link: note, own, pin: notePin } = await pin(page, 'notes.md', '# Notes\n\nhello\n\nthe end\n');
  const { link: csv, own: csvOwn } = await pin(page, 'rows.csv', 'name,n\nb,10\na,9\n');
  const { own: priv } = await pin(page, 'deploy-plan.md', '# Plan\n\nhush\n', { share: false });

  // --- Scripts off
  const off = await browser.newContext({ javaScriptEnabled: false });
  const o = await off.newPage();
  await o.goto(note);
  assert.match(await o.innerText('main'), /Notes\s+hello/);
  assert.match(await o.innerText('#line'), /notes\.md/);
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
    const dead = await o.$$eval('button', (bs) => bs.filter((b) => b.checkVisibility() && !b.popoverTargetElement).map((b) => b.id || b.textContent));
    assert.deepStrictEqual(dead, [], `buttons without scripts at ${url}`);
  }
  await off.close();
  ok('with scripts off: title, text and line are there, a table and a folder too, a pin without a link says that it is private, and no dead buttons');
  assert.strictEqual(await text(note), '# Notes\n\nhello\n\nthe end\n');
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

  // --- The line: its verbs and their keys
  const active = () => page.evaluate(() => document.activeElement.id || document.activeElement.tagName);
  const verbs = () => page.$$eval('#panel .verbs button', (bs) => bs.map((b) => b.textContent.trim()));
  await go(page, own); await verdict(page);
  assert.strictEqual(await page.getAttribute('#line', 'role'), 'toolbar');
  await page.keyboard.press('t');
  assert(await page.isHidden('#panel'), 'a key does something while the line is closed');
  await page.focus('#share-link');
  await page.keyboard.press('/');
  await page.waitForSelector('#panel .verbs');
  assert.deepStrictEqual((await verbs()).map((v) => v[0]).sort(), [...'NSDVETFXPU'].sort(), `verbs of an own text: ${await verbs()}`);
  assert.strictEqual(await page.getAttribute('#panel', 'role'), 'dialog');
  await accessible(page, 'The open line');
  await page.keyboard.press('Escape');
  assert.strictEqual(await active(), 'share-link', 'Escape gives the focus back');
  for (const [key, panel] of [['s', 'share'], ['t', 'signature'], ['v', 'versions'], ['x', 'unpin']]) {
    await verb(page, key);
    await page.waitForSelector(`#panel[data-panel="${panel}"]`);
    assert.strictEqual(await page.locator('[role=dialog]:visible, [role=alertdialog]:visible').count(), 1, 'one panel at a time');
    await accessible(page, `The panel ${panel}`);
    await page.keyboard.press('Escape');
    assert(await page.isHidden('#panel'));
  }
  await go(page, note);
  await page.click('#line-key');
  assert(!(await verbs()).some((v) => /^[ESX]/.test(v)), `a reader's verbs: ${await verbs()}`);
  await page.keyboard.press('Escape');
  ok('the line opens with "/"; each verb has its key, only while it is open, and Escape gives the focus back');

  // --- Search, in this browser only
  const names = () => page.$$eval('#found .name', (l) => l.map((x) => x.textContent));
  await go(page, note);
  await page.keyboard.press('Control+k');
  // All of the list is read before the first letter.
  await page.waitForSelector('#line-field[data-ready]');
  const before = u.requests.length;
  assert.strictEqual(await active(), 'line-field');
  await page.waitForFunction(() => document.querySelectorAll('#found li').length === 3);
  assert.deepStrictEqual(await page.$$eval('#found a', (l) => l.map((a) => a.dataset.n)), ['1', '2', '3'], 'the newest are there, numbered');
  await page.keyboard.type('PLAN dep');
  assert.deepStrictEqual(await names(), ['deploy-plan.md']);
  assert(await page.isHidden('#panel .verbs'), 'typing hides the verbs');
  await accessible(page, 'Search');
  await page.fill('#line-field', 'nothing like it');
  assert.deepStrictEqual(await names(), []);
  assert(await page.isVisible('#found-none'));
  await page.mouse.click(20, 100);
  assert(await page.isHidden('#panel'), 'a press beside the line shuts it');
  await page.waitForTimeout(300);
  assert.strictEqual(u.requests.length, before, 'searching sent a request');
  await page.keyboard.press('Control+k');
  await page.fill('#line-field', 'csv');
  await page.keyboard.press('Enter');
  await page.waitForURL(`${base}${csvOwn}`);
  await ready(page);
  await page.click('#line-text');
  await page.waitForSelector('#found a[data-n="1"]');
  await page.keyboard.press('1');
  await page.waitForURL(`${base}${priv}`);
  await ready(page);
  ok('search filters your own pins in the browser and sends nothing; Enter opens the first, a digit the one of that number');
  await verb(page, 'n');
  await page.waitForURL(`${base}/`);
  await ready(page);
  await page.fill('#text', 'draft');
  await page.keyboard.press('/');
  assert.strictEqual(await page.inputValue('#text'), 'draft/', 'the slash is a letter while one writes');
  await page.evaluate(() => document.activeElement.blur());
  await page.keyboard.press('Alt+n');
  await page.waitForTimeout(200);
  assert.strictEqual(await page.inputValue('#text'), 'draft/', 'a draft survives the shortcut');
  ok('the shortcut opens a new pin, and never throws a draft away');

  // --- Versions at the edge
  await newVersion(page, notePin, '# Notes\n\nhello\n\nsomething new\n\nthe end\n');
  await newVersion(page, notePin, '# Notes\n\nhello\n\nsomething new\n\nthe end\n\nand more\n');
  const third = u.requests.length;
  for (const url of [own, note]) {
    await go(page, url); await verdict(page);
    await page.waitForSelector('#ticks a');
    assert.deepStrictEqual(await page.$$eval('#ticks a[data-n]', (l) => l.map((a) => [a.dataset.n, a.getAttribute('aria-current')])), [['3', 'true'], ['2', null], ['1', null]]);
    await page.click('#ticks a[data-n="2"]');
    await page.waitForSelector('#newer');
    await ready(page);
    await verdict(page);
    assert.strictEqual(await page.textContent('#newer'), 'Back to v3');
    assert.match(await page.textContent('#line-text'), /^v2 {2}· {2}\d{4}-\d\d-\d\d/);
    assert.strictEqual(await page.textContent('#version-chip'), 'v2');
    await page.waitForSelector('.late');
    assert.match(await page.textContent('.late'), /and more/);
    assert.match(await page.textContent('#content'), /\+ v3/);
    await page.waitForFunction(() => /\+2 −0|\+2/.test(document.querySelector('#line-text').textContent));
    await accessible(page, 'An older version');
    await page.click('#line-key');
    assert(await page.isHidden('#ticks'), 'the versions stay beside an open panel');
    await page.keyboard.press('Escape');
    await page.click('#newer');
    await page.waitForSelector('#newer', { state: 'detached' });
    await ready(page);
    assert.strictEqual(await page.locator('.late').count(), 0);
  }
  assert(u.requests.length > third);
  ok('a version is one press at the edge, for the owner and at a link: in place, with what came later greyed and marked');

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
  await page.emulateMedia({ colorScheme: 'light' });
  await go(page, note);
  assert.strictEqual(await back(), 'rgb(255, 255, 255)');
  await page.emulateMedia({ colorScheme: 'dark' });
  assert.strictEqual(await back(), 'rgb(0, 0, 0)');
  await go(page, '/me');
  await page.click('#theme');
  assert.strictEqual(await back(), 'rgb(255, 255, 255)');
  await go(page, note);
  assert.strictEqual(await back(), 'rgb(255, 255, 255)', 'the choice holds on the next page');
  await go(page, '/me');
  await page.emulateMedia({ colorScheme: 'light' });
  await page.click('#theme');
  assert.strictEqual(await back(), 'rgb(0, 0, 0)');
  ok('the theme follows the system until it is switched, and the choice is kept');

  // --- One column: whatever a page shows, it starts and ends in the same place
  const { link: rs } = await pin(page, 'main.rs', 'fn main() {}\n');
  const { link: web } = await pin(page, 'index.html', '<h1>hi</h1>\n');
  for (const w of [1440, 1000]) {
    await page.setViewportSize({ width: w, height: 900 });
    const edges = {};
    const edge = (sel) => page.$eval(sel, (e) => { const b = e.getBoundingClientRect(); const s = getComputedStyle(e); const [l, r] = e.id === 'text' ? [parseFloat(s.paddingLeft), parseFloat(s.paddingRight)] : [0, 0]; return [b.left + l, b.right - r].map(Math.round).join('-'); });
    for (const url of [note, csv, rs, web, pub, '/', '/pins', '/me', '/cli', '/plans', '/about', '/signin']) {
      await go(page, url);
      edges[`${url} the line`] = await edge('#line');
      edges[`${url} the page`] = await edge(url === '/' ? '#text' : '#main .crumbs');
    }
    assert.strictEqual(new Set(Object.values(edges)).size, 1, `at ${w}: ${JSON.stringify(edges, null, 1)}`);
    const [l, r] = Object.values(edges)[0].split('-').map(Number);
    assert.strictEqual(r - l, 760);
    assert(Math.abs(l - (w - r)) <= 1, 'the column is centred');
  }
  await page.setViewportSize({ width: 1440, height: 900 });
  ok('every page and the line keep to one column of 760, centred');

  // --- Less motion
  await page.emulateMedia({ reducedMotion: 'reduce' });
  for (const url of [own, '/', '/pins', '/me']) {
    await go(page, url);
    const moving = await page.evaluate(() => [...document.querySelectorAll('*')].flatMap((e) => [null, '::before', '::after'].map((p) => getComputedStyle(e, p))).filter((s) => parseFloat(s.transitionDuration) > 0.01 || (s.animationName !== 'none' && parseFloat(s.animationDuration) > 0.01)).length);
    assert.strictEqual(moving, 0, url);
  }
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  ok('with less motion asked for nothing moves');
  u.clean();

  // --- The keyboard alone: a new pin, a passkey, reading, a folder
  const k = await person(browser);
  const p = k.page;
  const focus = () => p.evaluate(() => {
    const e = document.activeElement;
    const s = getComputedStyle(e);
    const f = e.closest('#line,label') || e;
    return { id: e.id, tag: e.tagName, dock: !!e.closest('#dock'), line: !!e.closest('#line'), words: (e.getAttribute('aria-label') || e.textContent || e.value || '').trim().slice(0, 40), visible: e === document.body || e.matches('main,#text') || (s.outlineStyle !== 'none' && parseFloat(s.outlineWidth) > 0) || s.borderBottomStyle !== 'none' || getComputedStyle(f).outlineStyle !== 'none' };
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
  /// Into the line with Tab, and along it with the arrows.
  const along = async (id) => {
    if (!await p.evaluate(() => !!document.activeElement.closest('#line'))) await tabTo((f) => f.line);
    await p.keyboard.press('Home');
    for (let i = 0; i < 8 && (await focus()).id !== id; i++) await p.keyboard.press('ArrowRight');
    const f = await focus();
    assert.strictEqual(f.id, id);
    assert(f.visible, `no visible focus on ${id}`);
  };
  await go(p, '/');
  await p.keyboard.type('# By hand\n\nNo mouse.\n');
  await along('publish');
  await p.keyboard.press('Enter');
  await p.waitForSelector('html[data-ready] #copy-share');
  assert.match(await p.textContent('#said'), /^Pinned as by-hand\.md/, 'the result is announced');
  await along('copy-share');
  await p.keyboard.press('Enter');
  await p.waitForSelector('#copy-landed');
  assert.strictEqual((await focus()).id, 'copy-landed');
  await p.evaluate(() => document.activeElement.blur());
  await tabTo((f) => f.id === 'keep-it');
  await p.keyboard.press('Enter');
  await p.waitForURL(`${base}/me`);
  await ready(p);
  await tabTo((f) => f.id === 'passkey-create');
  await p.keyboard.press('Enter');
  await p.waitForFunction(() => /is in your account now/.test(document.querySelector('#key-status').textContent));
  await p.keyboard.press('Escape');
  await p.keyboard.press('/');
  await p.waitForSelector('#found a[data-n="1"]');
  await p.keyboard.press('1');
  await p.waitForURL(/\/p\//);
  await ready(p);
  await verdict(p);
  ok('a new pin, its link, its passkey and opening it, from the keyboard alone');

  // Every control on the page is reached; the line is one stop.
  await p.evaluate(() => { document.activeElement.blur(); });
  const all = await p.evaluate(() => [...document.querySelectorAll('a[href],button,input,textarea,summary')].filter((e) => e.checkVisibility() && !e.disabled && e.tabIndex >= 0 && !e.closest('[inert]')).map((e, i) => { e.dataset.reach = i; return i; }));
  assert.strictEqual(await p.locator('#line [data-reach]').count(), 1, 'the line is one tab stop');
  const reached = new Set();
  for (let i = 0; i < all.length + 5; i++) {
    await p.keyboard.press('Tab');
    const r = await p.evaluate(() => document.activeElement.dataset.reach);
    if (r !== undefined) reached.add(Number(r));
    assert((await focus()).visible, `no visible focus on ${JSON.stringify(await focus())}`);
  }
  assert.deepStrictEqual(await p.evaluate((l) => l.map((i) => document.querySelector(`[data-reach="${i}"]`).outerHTML.slice(0, 100)), all.filter((i) => !reached.has(i))), []);
  await along('share-link');
  await p.keyboard.press('Enter');
  await p.waitForSelector('#panel[data-loaded]');
  assert.strictEqual((await focus()).id, 'link-ends');
  await p.keyboard.press('Enter');
  assert.strictEqual(await p.textContent('#link-ends'), 'you end it');
  await tabTo((f) => { assert(f.dock, 'the focus left the panel'); return f.id === 'link-label'; });
  await p.keyboard.type('By hand');
  await along('make-link');
  await p.keyboard.press('Enter');
  await p.waitForSelector('#made-text');
  await tabTo((f) => f.words === 'End By hand');
  await p.keyboard.press('Enter');
  assert.strictEqual((await focus()).id, 'really-revoke');
  await p.keyboard.press('Enter');
  await p.waitForFunction(() => /^Ended/.test(document.querySelector('#links-note').textContent));
  await p.keyboard.press('Escape');
  assert.strictEqual((await focus()).id, 'share-link');
  ok(`all ${all.length} controls of a pin page are reached, each with a visible focus; a link is made, copied and ended from the keyboard alone`);

  await go(p, '/me');
  await along('sign-out');
  await p.keyboard.press('Enter');
  // The question comes once the key's state is known, and takes the focus.
  await p.waitForFunction(() => document.activeElement.id === 'really-out');
  assert((await focus()).visible, 'no visible focus on the question');
  await p.keyboard.press('Enter');
  await p.waitForURL(`${base}/`);
  await go(p, '/signin');
  await along('passkey-go');
  await p.keyboard.press('Enter');
  await p.waitForURL(`${base}/pins`);
  await p.waitForSelector('#pinlist li:not(.wait)');
  ok('signing out and in with a passkey, from the keyboard alone');

  await go(p, '/');
  p.on('filechooser', () => {}); // catches it from here on, not only once Enter is on its way
  await along('add-files');
  await p.keyboard.press('Enter');
  await tabTo((f) => f.id === 'pick-folder');
  const [picker] = await Promise.all([p.waitForEvent('filechooser'), p.keyboard.press('Enter')]);
  await picker.setFiles(dir);
  await p.waitForSelector('#folder .picks');
  await tabTo((f) => f.words.includes('README.md'));
  await p.keyboard.press('Space');
  await p.waitForFunction(() => /^1 item /.test(document.querySelector('#line-text .s').textContent));
  await along('publish');
  await p.keyboard.press('Enter');
  await p.waitForURL(/\/p\//);
  await ready(p);
  await verdict(p);
  assert.deepStrictEqual(await p.$$eval('#listing > li', (l) => l.map((x) => x.dataset.name)), ['src']);
  ok('a folder is picked, a file unticked and the rest uploaded, from the keyboard alone');
  k.clean();

  // --- On a phone: the panel holds the focus, and everything is large enough
  const m = await person(browser, { phone: true, viewport: { width: 390, height: 844 } });
  const h = m.page;
  /// What a finger is given: the box of a control, or of the row it fills.
  const small = () => h.evaluate(() => [...document.querySelectorAll('button,a[href],input,select,summary,[role=checkbox]')].filter((e) => e.checkVisibility() && !e.disabled && !e.closest('#rendered,p,.skip,.sentence'))
    .map((e) => { const l = e.closest('label') || e; const r = l.getBoundingClientRect(); const a = getComputedStyle(l, '::after'); const more = a.position === 'absolute' && a.content !== 'none'; return [e.id || e.className || e.textContent.trim().slice(0, 20), Math.round(more ? Math.max(r.width, parseFloat(a.width)) : r.width), Math.round(more ? Math.max(r.height, parseFloat(a.height)) : r.height)]; })
    .filter(([, w, t]) => w > 1 && (w < 44 || t < 44)));
  const tiny = {};
  for (const url of [note, csv, pub, '/', '/pins', '/signin', '/me', '/plans']) {
    await go(h, url);
    const some = await small();
    if (some.length) tiny[url] = some;
  }
  assert.deepStrictEqual(tiny, {}, 'too small for a finger');
  await go(h, note);
  await h.click('#line-text');
  await h.waitForSelector('#panel .verbs');
  assert.deepStrictEqual(await small(), [], 'too small for a finger in the open line');
  for (let i = 0; i < 12; i++) {
    await h.keyboard.press('Tab');
    assert(await h.evaluate(() => !!document.activeElement.closest('#dock')), 'focus left the open panel');
  }
  await h.keyboard.press('Escape');
  assert.strictEqual(await h.evaluate(() => document.activeElement.id), 'line-text');
  await verb(h, 'v');
  assert(await h.$eval('#panel', (e) => e.getBoundingClientRect().height <= innerHeight * 0.7 + 1), 'a panel takes more than 70% of a phone');
  await h.keyboard.press('Escape');
  ok('on a phone every control is 44 points or more, a panel holds the focus and leaves 30% of the page, and Escape gives the focus back');
  m.clean();
  fs.rmSync(dir, { recursive: true, force: true });
});
