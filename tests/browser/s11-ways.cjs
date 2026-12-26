// The ways back into an account: the recovery phrase, offered at the first
// pin and checked; signing in with it; a second passkey, the list of them,
// and taking one away. In a theme, at desktop and at phone width.
// Usage: node s11-ways.cjs <base-url> [dark|light]
const { base, person, go, pin: publish, kunai, cliFor, accessible, run, assert, path } = require('./lib.cjs');

const theme = process.argv[3] || 'dark';
const WORDS = /^([a-z]{3,8} ){23}[a-z]{3,8}$/;
const read = (page) => page.$$eval('#phrase-words li', (l) => l.map((x) => x.textContent).join(' '));
/// Type the words that are asked for, as `say` has them.
async function answer(page, say) {
  for (const i of await page.$$('#phrase-check input')) await i.fill(say(Number(await i.getAttribute('data-word')) - 1));
  await page.click('#phrase-try');
}
const seed = async (page) => (await kunai(page)).evaluate(async (k) => [...await k.getSeed()].join());
const says = (page, sel, re) => page.waitForFunction(([s, r]) => new RegExp(r).test(document.querySelector(s)?.textContent), [sel, re.source]);

run(`s11-ways ${theme}`, async (browser, ok) => {
  const look = async (page, name) => {
    for (const [size, w] of [['App', 1280], ['M', 390]]) {
      await page.setViewportSize({ width: w, height: 860 });
      await page.waitForTimeout(250);
      await accessible(page, `${name} in ${theme} at ${w}`);
      if (process.env.KUNAI_SCREENS) await page.screenshot({ path: path.join(process.env.KUNAI_SCREENS, `${size}${name}${theme === 'light' ? 'Light' : ''}.png`) });
    }
    await page.setViewportSize({ width: 1280, height: 860 });
  };
  const u = await person(browser, { theme, expected: /InvalidStateError|NotAllowedError|status of 401/ });
  const { page } = u;

  // --- At the first pin
  const { own } = await publish(page, 'first.md', '# First\n', { share: false });
  const before = await seed(page);
  await page.click('#keep-open');
  await page.waitForSelector('#keep-passkey');
  await page.click('#keep-phrase');
  await page.waitForSelector('#phrase-words');
  const phrase = await read(page);
  assert.match(phrase, WORDS);
  assert.match(await page.textContent('#phrase-box'), /These 24 words are your key itself/);
  await look(page, 'LandedPhrase');
  await page.click('#phrase-written');
  assert.strictEqual(await page.locator('#phrase-words').count(), 0, 'the words are gone while they are asked for');
  await answer(page, () => 'zebra');
  assert.match(await page.textContent('#phrase-wrong'), /^Word \d+ is not right/);
  await look(page, 'LandedPhraseCheck');
  await answer(page, (n) => ` ${phrase.split(' ')[n].toUpperCase()} `);
  await says(page, '#keep-it', /on paper/);
  await page.waitForSelector('#phrase-box', { state: 'hidden' });
  assert.strictEqual(await page.locator('#keep-phrase:visible').count(), 0);
  ok('at the first pin the key is offered as 24 words, shown once, and three of them are asked for');

  // It is nowhere else: not in storage, not sent.
  const kept = await page.evaluate(() => JSON.stringify([{ ...localStorage }, { ...sessionStorage }]));
  const some = phrase.split(' ').slice(0, 3).join(' ');
  assert(!kept.includes(some) && !u.requests.some((b) => b.includes(some)));
  await go(page, '/me');
  assert.match(await page.textContent('#ways-title'), /^1 way back/);
  assert.match(await page.textContent('#ways-words'), /^If you lose it and this browser.*Add another\. Whether/);
  assert.strictEqual(await page.getAttribute('#ways-count', 'data-ways'), '1');
  assert.strictEqual(await page.textContent('#phrase-state'), 'Written down');
  await look(page, 'WaysOne');
  ok('the account says that there is one way back, and warns');

  // --- Signing in with it
  const v = await person(browser, { theme, expected: /status of 401/ });
  await go(v.page, '/signin');
  await v.page.click('#phrase-go');
  const typed = phrase.split(' ');
  await v.page.fill('#phrase-text', [...typed.slice(0, 7), 'aple', ...typed.slice(8)].join(' '));
  await v.page.click('#phrase-use');
  await says(v.page, '#key-status', /^Word 8 \("aple"\)/);
  await look(v.page, 'PhraseSignin');
  await v.page.fill('#phrase-text', typed.map((w, i) => `${i + 1}. ${w}`).join('\n'));
  await v.page.click('#phrase-use');
  await v.page.waitForURL(`${base}/pins`);
  await v.page.waitForSelector('#pinlist li:not(.wait)');
  assert.match(await v.page.textContent('#pinlist'), /first\.md/);
  assert.strictEqual(await seed(v.page), before, 'the same seed, not another');
  const cli = await cliFor(v.page);
  assert.strictEqual(cli('get', `${base}${own}`), '# First\n');
  ok('signing in with the phrase brings the same key and finds the pin; a mistyped word is named');

  // --- Passkeys: one on each device
  await page.click('#passkey-create');
  await page.waitForSelector('#ways-list li');
  assert.match(await page.textContent('#ways-title'), /^2 ways back/);
  assert.strictEqual(await page.getAttribute('#ways-count', 'data-ways'), '2');
  assert.match(await page.textContent('#ways-list'), /This browser/);
  await page.click('#passkey-create');
  await says(page, '#key-status', /already has a passkey/);
  await go(v.page, '/me');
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
  await page.click('#keep-passkeys');
  assert.strictEqual(await page.locator('#ways-list li').count(), 2);
  await other.locator('button').click();
  await page.click('#really-remove');
  await page.waitForFunction(() => document.querySelectorAll('#ways-list li').length === 1 && !document.querySelector('#removing'));
  await go(v.page, '/me');
  assert.doesNotMatch(await v.page.textContent('#ways-list'), /This browser/, 'the other device sees that its passkey is off');
  await v.page.click('#sign-out');
  await v.page.click('#really-out');
  await v.page.waitForURL(`${base}/`);
  await go(v.page, '/signin');
  await v.page.click('#passkey-go');
  await says(v.page, '#key-status', /No kunai key is stored with this passkey/);
  ok('a passkey is removed from another device, and signs nobody in from then on');

  // --- The last one has stronger words, and "Keep it" is in the hand
  await page.click('#ways-list button');
  await page.waitForSelector('#remove-last');
  assert.match(await page.textContent('#removing'), /last passkey.*recovery phrase/s);
  assert.strictEqual(await page.locator('#ways-list li').count(), 1, 'nothing happened yet');
  assert.strictEqual(await page.evaluate(() => document.activeElement.id), 'keep-passkeys');
  await look(page, 'WaysLast');
  await page.click('#remove-last');
  await says(page, '#ways-title', /^1 way back/);
  ok('removing the last passkey says that it is the last, and what is left');

  // --- A browser that holds the only copy
  const w = await person(browser, { theme });
  await publish(w.page, 'x.md', 'x\n', { share: false });
  await go(w.page, '/me');
  assert.match(await w.page.textContent('#ways-title'), /^No way back/);
  assert.match(await w.page.textContent('#ways-words'), /only copy of your key/);
  await look(w.page, 'WaysNone');
  await w.page.click('#phrase-row');
  await w.page.waitForSelector('#phrase-words');
  await look(w.page, 'Phrase');
  await w.page.click('#phrase-written');
  await w.page.waitForSelector('#phrase-check');
  await look(w.page, 'PhraseCheck');
  await w.page.click('#phrase-again');
  await w.page.click('#phrase-later');
  assert.strictEqual(await w.page.textContent('#phrase-state'), 'Not set up');
  assert.match(await w.page.textContent('#ways-title'), /^No way back/, '"Not now" counts for nothing');
  ok('with no way back the account says so plainly, until there is one');
  u.clean(); v.clean(); w.clean();
});
