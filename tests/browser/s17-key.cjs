// What a page knows before it is painted: that this browser holds a key, and
// how many rows its lists had. Not whose key it is. It is written when a key
// is made or restored and taken away with it, and whoever comes to the device
// after that sees the page of a stranger at once.
//
// Usage: node s17-key.cjs <base-url>
const { base, person, go, ready, pin, cliFor, verdict, run, assert } = require('./lib.cjs');

/// Runs in the page: what each frame shows, from the first one on.
function watch() {
  if (window.top !== window || !/^https?:$/.test(location.protocol)) return;
  window.looks = [];
  const shown = (s) => [...document.querySelectorAll(s)].some((e) => e.checkVisibility({ visibilityProperty: true }));
  const look = (t) => {
    if (document.querySelector('main')) {
      const now = [['private', shown('#private-pin')], ['signed out', shown('.side [data-when="out"], #official') || (shown('.side .signin') && !shown('.side .holder'))], ['content', shown('#rendered')], ['outline', shown('.outline.page')]].filter(([, on]) => on).map(([n]) => n).join(', ');
      if (window.looks.at(-1) !== now) window.looks.push(now);
    }
    if (t < 3000) requestAnimationFrame(look);
  };
  requestAnimationFrame(look);
}

run('s17-key', async (browser, ok) => {
  const flag = (p) => p.evaluate(() => [localStorage.getItem('kunai-key'), localStorage.getItem('kunai-rows')]);
  const all = (p) => p.evaluate(() => Object.fromEntries(Object.entries(localStorage)));
  const seen = async (p, to) => { await go(p, to); await p.waitForTimeout(400); return p.evaluate(() => window.looks); };

  // Nobody yet.
  const me = await person(browser);
  const { page } = me;
  await page.addInitScript(watch);
  await go(page, '/');
  assert.deepStrictEqual(await flag(page), [null, null]);

  // A key that a first pin makes, and nothing else keeps.
  const note = await pin(page, 'Harbour plan.md', '# Harbour plan\n\nQuiet words.\n', { share: false });
  await pin(page, 'Second.md', '# Second\n\nMore.\n', { share: false });
  assert.strictEqual((await flag(page))[0], 'only');
  await go(page, '/pins');
  await page.waitForFunction(() => /^2 /.test(localStorage.getItem('kunai-rows') || ''));
  ok('a first pin makes a key, and the flag says that only this browser has it');

  // Everything that is kept for the first paint is a word or five digits.
  const kept = await all(page);
  assert.match(kept['kunai-key'], /^(kept|only)$/);
  assert.match(kept['kunai-rows'], /^\d( \d){4}$/);
  const words = JSON.stringify(kept);
  for (const secret of ['Harbour', 'Second', 'Quiet', '/s/', 'kunai-seed-v1']) assert(!words.includes(secret), `${secret} is in the browser's storage`);
  ok('what is stored for it is one word and five digits: no name, title, link or key');

  // The owner's page, from its first frame; and from one pin to another.
  assert((await seen(page, note.own)).every((l) => !/private|signed out/.test(l)));
  await page.click('#mine-list a:has-text("Second")');
  await page.waitForURL((u) => !u.href.includes(note.pin));
  await ready(page);
  await page.waitForTimeout(400);
  const looks = await page.evaluate(() => window.looks);
  assert(looks.length && looks.every((l) => !/private|signed out/.test(l)), JSON.stringify(looks));
  ok('no frame of an own pin says "private" or signed out, nor does one on the way from pin to pin');

  // The key is kept elsewhere too: the flag says so. Then it leaves the browser.
  const k = await cliFor(page);
  assert(k);
  await go(page, '/me');
  const [file] = await Promise.all([page.waitForEvent('download'), page.click('#seed-export')]);
  await page.waitForFunction(() => localStorage.getItem('kunai-key') === 'kept');
  await page.click('#sign-out');
  await page.click('#really-out');
  await page.waitForURL(`${base}/`);
  await ready(page);
  assert.deepStrictEqual(await flag(page), [null, null]);
  ok('a saved copy is known to the next page, and signing out takes the flag and the counts away');

  // Whoever comes next on this device: today's page, at once, and one look.
  assert.deepStrictEqual(await seen(page, note.own), ['private, signed out']);
  assert.deepStrictEqual(await page.evaluate(() => Object.keys(document.documentElement.dataset).filter((n) => /^(key|wait|own|n[A-Z])/.test(n))), []);
  const stranger = await person(browser);
  await stranger.page.addInitScript(watch);
  const plain = (p) => p.evaluate(() => [document.documentElement.className, JSON.stringify(document.documentElement.dataset), document.querySelector('main').innerText]);
  assert.deepStrictEqual(await seen(stranger.page, note.own), ['private, signed out']);
  assert.deepStrictEqual(await plain(page), await plain(stranger.page));
  ok('a stranger on a device that held the key sees the same page as on any other, from the first frame');

  // Restored from the file.
  await go(page, '/signin');
  await page.setInputFiles('#seed-import', await file.path());
  await page.waitForURL(`${base}/pins`);
  await ready(page);
  await page.waitForFunction(() => /^(kept|only)$/.test(localStorage.getItem('kunai-key')) && localStorage.getItem('kunai-rows'));
  assert((await seen(page, note.own)).every((l) => !/private|signed out/.test(l)));
  assert.strictEqual((await verdict(page)).state, 'verified');
  ok('restoring the key sets the flag again');

  // A flag that is wrong: the key is gone and storage still says it is there.
  await page.evaluate(() => new Promise((done, no) => {
    const r = indexedDB.open('kunai', 1);
    r.onsuccess = () => { const t = r.result.transaction('kv', 'readwrite'); t.objectStore('kv').clear(); t.oncomplete = () => { r.result.close(); done(); }; t.onerror = no; };
  }));
  const wrong = await seen(page, note.own);
  assert.strictEqual(wrong.filter((l) => /private/.test(l)).length, 1, JSON.stringify(wrong));
  assert(/private/.test(wrong.at(-1)), JSON.stringify(wrong));
  assert.deepStrictEqual(await flag(page), [null, null]);
  ok('when the key turns out to be gone the "private" page is shown then, once, and the flag is taken away');

  // Somebody else's pin, with a key: the same, once.
  await pin(page, 'Third.md', '# Third\n', { share: false });
  const other = await person(browser);
  const theirs = await pin(other.page, 'Not yours.md', '# Not yours\n', { share: false });
  const not = await seen(page, theirs.own);
  assert.strictEqual(not.filter((l) => /private/.test(l)).length, 1, JSON.stringify(not));
  assert(/private/.test(not.at(-1)), JSON.stringify(not));
  ok('somebody else\'s pin says "private" once');
  me.clean();
  stranger.clean();
  other.clean();
});
