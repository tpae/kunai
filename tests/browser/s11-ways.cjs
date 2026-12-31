// The ways back into an account: signing in with a recovery phrase that
// somebody has on paper, a second passkey, the list of them, and taking one
// away. In a theme, at desktop and at phone width.
// Usage: node s11-ways.cjs <base-url> [dark|light]
const { base, person, go, pin: publish, sure, kunai, cliFor, accessible, run, assert } = require('./lib.cjs');

const theme = process.argv[3] || 'dark';
// The key that is 32 zero bytes, as `kunai key phrase` writes it down.
const PHRASE = `${'abandon '.repeat(23)}art`;
const KEY = `kunai-seed-v1:${'A'.repeat(43)}`;
const seed = async (page) => (await kunai(page)).evaluate(async (k) => [...await k.getSeed()].join());
const says = (page, sel, re) => page.waitForFunction(([s, r]) => new RegExp(r).test(document.querySelector(s)?.textContent), [sel, re.source]);

run(`s11-ways ${theme}`, async (browser, ok) => {
  const look = async (page, name) => {
    for (const w of [1280, 390]) {
      await page.setViewportSize({ width: w, height: 860 });
      await page.waitForTimeout(250);
      await accessible(page, `${name} in ${theme} at ${w}`);
    }
    await page.setViewportSize({ width: 1280, height: 860 });
  };
  const u = await person(browser, { theme, expected: /InvalidStateError|NotAllowedError|status of 401/ });
  const { page } = u;

  await go(page, '/signin');
  await page.setInputFiles('#seed-import', { name: 'k.txt', mimeType: 'text/plain', buffer: Buffer.from(KEY) });
  await page.waitForURL(`${base}/`);
  const { own } = await publish(page, 'first.md', '# First\n', { share: false });
  const before = await seed(page);

  // --- Signing in with it
  const v = await person(browser, { theme, expected: /status of 401/ });
  await go(v.page, '/signin');
  await v.page.click('#phrase-go');
  const typed = PHRASE.split(' ');
  await v.page.fill('#phrase-text', [...typed.slice(0, 7), 'aple', ...typed.slice(8)].join(' '));
  await v.page.click('#phrase-use');
  await says(v.page, '#key-status', /^Word 8 \("aple"\)/);
  await look(v.page, 'PhraseSignin');
  await v.page.fill('#phrase-text', typed.map((w, i) => `${i + 1}. ${w}`).join('\n'));
  await v.page.click('#phrase-use');
  await v.page.waitForURL(`${base}/pins`);
  await v.page.waitForSelector('#pinlist li:not(.wait)');
  const some = typed.slice(0, 3).join(' ');
  assert(!(await v.page.evaluate(() => JSON.stringify([{ ...localStorage }, { ...sessionStorage }]))).includes(some) && !v.requests.some((b) => b.includes(some)));
  assert.match(await v.page.textContent('#pinlist'), /first\.md/);
  assert.strictEqual(await seed(v.page), before, 'the same seed, not another');
  const cli = await cliFor(v.page);
  assert.strictEqual(cli('get', `${base}${own}`), '# First\n');
  ok('signing in with the phrase brings the same key and finds the pin; a mistyped word is named');

  // --- Passkeys: one on each device
  await go(page, '/me');
  assert.match(await page.textContent('#ways-title'), /^1 way back/);
  assert.match(await page.textContent('#ways-words'), /^If you lose it and this browser.*Add another\./);
  assert.strictEqual(await page.getAttribute('#ways-count', 'data-ways'), '1');
  await look(page, 'WaysOne');
  await page.click('#passkey-create');
  await page.waitForSelector('#ways-list li');
  assert.match(await page.textContent('#ways-title'), /^2 ways back/);
  assert.strictEqual(await page.getAttribute('#ways-count', 'data-ways'), '2');
  assert.match(await page.textContent('#ways-list'), /This browser/);
  await page.click('#passkey-create');
  await says(page, '#key-status', /already has a passkey/);
  await go(v.page, '/me');
  assert(await v.page.isVisible('#phrase-way'), 'whoever signed in with a phrase has one');
  await v.page.click('#passkey-create');
  await v.page.waitForFunction(() => document.querySelectorAll('#ways-list li').length === 2);
  await go(page, '/me');
  assert.strictEqual(await page.locator('#ways-list li').count(), 2);
  assert.match(await page.textContent('#ways-title'), /^3 ways back/);
  await look(page, 'WaysThree');
  ok('a second passkey on another device; both devices list both, and one device makes only one');

  // --- Removing: the one of the other device, as when it is lost
  const other = page.locator('#ways-list li', { hasNotText: 'This browser' }).first();
  await other.locator('button').click();
  await look(page, 'WaysRemove');
  await page.click('.asks .no');
  assert.strictEqual(await page.locator('#ways-list li').count(), 2);
  await other.locator('button').click();
  await page.click('.asks .yes');
  await page.waitForFunction(() => document.querySelectorAll('#ways-list li').length === 1);
  await go(v.page, '/me');
  assert.doesNotMatch(await v.page.textContent('#ways-list'), /This browser/, 'the other device sees that its passkey is off');
  await sure(v.page, '#sign-out');
  await v.page.waitForURL(`${base}/`);
  await go(v.page, '/signin');
  await v.page.click('#passkey-go');
  await says(v.page, '#key-status', /No kunai key is stored with this passkey/);
  ok('a passkey is removed from another device, and signs nobody in from then on');

  // --- The last one has stronger words, and "no" is in the hand
  await page.click('#ways-list button');
  await says(page, '#key-status', /last passkey.*key file/);
  assert.strictEqual(await page.locator('#ways-list li').count(), 1, 'nothing happened yet');
  assert(await page.evaluate(() => document.activeElement.matches('.no')));
  await look(page, 'WaysLast');
  await page.click('.asks .yes');
  await says(page, '#ways-title', /^1 way back/);
  ok('removing the last passkey says that it is the last, and what is left');

  // --- A browser that holds the only copy
  const w = await person(browser, { theme });
  await publish(w.page, 'x.md', 'x\n', { share: false });
  await go(w.page, '/me');
  assert.match(await w.page.textContent('#ways-title'), /^No way back/);
  assert.match(await w.page.textContent('#ways-words'), /only copy of your key/);
  await look(w.page, 'WaysNone');
  await w.page.click('#sign-out');
  await says(w.page, '#key-status', /only copy of your key/);
  await look(w.page, 'SignOutLast');
  await w.page.click('.asks .no');
  ok('with no way back the account says so plainly, and so does signing out');
  await u.clean(); await v.clean(); await w.clean();
});
