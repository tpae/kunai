// Share links in a real browser: the one that the press makes; the owner's list; a link for one folder; ends and revoking; the secret
// warning; and proof that neither a key nor a token leaves the author's
// browser. Usage: node m6-links.cjs <base-url>
const { base, person, go, pin: publish, landed, newLink, newVersion, verdict, sharing, folder, cliFor, kunai, listOf, text, tokens, run, clipboard, assert, fs } = require('./lib.cjs');

const AWS = 'AKIA' + 'Q'.repeat(16);

run('m6-links', async (browser, ok) => {
  const A = await person(browser); // the author
  const B = await person(browser); // a reader with links only
  const { page } = A;
  const grants = () => A.requests.filter((r) => /\/api\/v1\/grants /.test(r.toString('latin1'))).length;

  // --- One press: a pin and its link
  await go(page, '/');
  await page.evaluate(() => navigator.clipboard.writeText('before'));
  const { pin, own, link } = await publish(page, 'plan.md', '# Plan v1\n\nalpha\n');
  assert.strictEqual(await page.locator('.landing .go').count(), 1);
  assert.strictEqual(grants(), 1);
  const cli = await cliFor(page);
  assert.strictEqual(await clipboard(page), link);
  const [row] = JSON.parse(cli('--json', 'links', `${base}${own}`)).links;
  const week = row.ends - Date.now() / 1000;
  assert(week > 7 * 86400 - 120 && week <= 7 * 86400, `ends in ${week} s`);
  assert.strictEqual(row.path, '');
  ok('one press makes one link, which ends in 7 days and is copied');
  assert.strictEqual(cli('get', link), '# Plan v1\n\nalpha\n');
  assert.strictEqual(await text(link), '# Plan v1\n\nalpha\n');
  ok('the link opens in kunai get and as plain text');

  // What a reader sees.
  await go(B.page, link);
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  assert.match(await B.page.textContent('#rendered'), /alpha/);
  assert.strictEqual(await B.page.locator('#new-version, #unpin, #share-open, #links, .revoke').count(), 0);
  ok("a reader sees the pin, checked, and none of the owner's controls");
  await newVersion(page, pin, '# Plan v2\n\nbeta\n');
  await go(B.page, link);
  assert.match(await B.page.textContent('#rendered'), /beta/);
  await go(B.page, `${link}/v/1`);
  assert.match(await B.page.textContent('#rendered'), /alpha/);
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  ok('the link follows the latest version; older ones open below it');

  // --- The panel
  await go(page, own);
  await sharing(page);
  await page.waitForSelector('#links li');
  const words = async (n = 0) => (await page.locator('#links li').nth(n).innerText()).replace(/\s+/g, ' ').trim();
  assert.match(await words(), /^plan\.md 7d$/);
  const forever = await newLink(page, { ends: 'never' });
  assert.strictEqual(await clipboard(page), forever);
  await page.waitForFunction(() => document.querySelectorAll('#links li').length === 2);
  assert.strictEqual(await words(), 'plan.md ∞');
  await go(page, own);
  await sharing(page);
  await page.waitForSelector('#links li');
  assert(!(await page.content()).includes(forever.split('/s/')[1]), 'the page knows an old token');
  ok('the panel lists what each link shows and how long it lives; a link is shown only when it is made');
  await newLink(page, { ends: '1h' });
  await page.waitForFunction(() => document.querySelectorAll('#links li').length === 3);
  assert.match(await words(), /^plan\.md (59m|1h)$/);
  assert.deepStrictEqual(await page.$$eval('#link-ends option', (l) => l.map((b) => b.textContent)), ['1h', '1d', '7d', '∞']);

  // --- Revoking
  const never = page.locator('#links li', { hasText: '∞' });
  await never.locator('.revoke').click();
  await page.click('.asks .no');
  assert.strictEqual(await text(forever), '# Plan v2\n\nbeta\n');
  await never.locator('.revoke').click();
  await page.click('.asks .yes');
  await page.waitForFunction(() => document.querySelectorAll('#links li').length === 2);
  await go(B.page, forever);
  assert(await B.page.isVisible('#turned-off'));
  assert.match(await B.page.textContent('main'), /This link was turned off/);
  const dead = await B.page.textContent('main');
  await go(B.page, `${base}/s/${'A'.repeat(20)}`);
  assert.match(await B.page.textContent('main'), /This link is not complete/);
  await go(B.page, `${base}/s/${'A'.repeat(43)}`);
  assert.strictEqual(await B.page.textContent('main'), dead);
  await go(B.page, link);
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  ok('revoking asks first; then that link shows "turned off", like one that never existed, and the others still open');

  // --- One folder of a folder
  const dir = folder('notes', { 'README.md': '# Notes\n', 'shared/a.md': '# A\n\nshared words\n', 'shared/deep/b.txt': 'b\n', 'private/salary.txt': 'hush\n' });
  await go(page, '/');
  await page.setInputFiles('#dir', dir);
  await page.waitForSelector('#folder .picks');
  await page.click('#publish');
  const f = await landed(page, false);
  await go(page, `${f.own}#/shared`);
  assert.strictEqual((await verdict(page)).state, 'verified');
  assert.deepStrictEqual(await page.$$eval('#listing > li', (l) => l.map((x) => x.dataset.name)), ['deep', 'a.md']);
  const part = await newLink(page);
  await page.waitForFunction(() => document.querySelectorAll('#links li').length === 2);
  assert.match(await words(), /^shared 7d$/);
  await go(B.page, part);
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  assert.strictEqual(await B.page.textContent('#pin-title'), 'shared');
  const html = await B.page.content();
  assert(!/salary|README|notes/.test(html), 'something beside the folder shows');
  await B.page.click('#listing a >> text=a.md');
  await B.page.waitForURL(/files\/a\.md$/);
  await B.page.waitForSelector('html[data-ready]');
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  assert.match(await B.page.textContent('#rendered'), /shared words/);
  assert.strictEqual((await fetch(`${part}/raw/private/salary.txt`)).status, 404);
  assert.strictEqual((await fetch(`${part}/raw/salary.txt`)).status, 404);
  await go(page, `${f.own}#/shared/a.md`);
  await verdict(page);
  const one = await newLink(page, {});
  await go(B.page, one);
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  assert.match(await B.page.textContent('#rendered'), /shared words/);
  assert.strictEqual(await text(one), '# A\n\nshared words\n');
  ok('a link for the folder or file in view shows that and nothing beside or above it, and is checked against the signed version');
  assert(!A.requests.some((r) => r.includes('salary') || r.includes('shared')), 'a request of the author names a file');
  ok("no name in the folder was in any of the author's requests");

  // --- The secret warning, before anything is sent and again for another link
  const leaky = `# Deploy\n\nexport AWS_ACCESS_KEY_ID=${AWS}\n`;
  const list = await listOf(page);
  const publishes = () => A.requests.filter((r) => r.includes('/api/v1/publish') && !list(r)).length;
  await go(page, '/');
  const before = publishes();
  await page.fill('#text', leaky);
  await page.keyboard.press('Control+Enter');
  await page.waitForSelector('#note[data-note="secret"]');
  const said = await page.textContent('#note');
  assert(said.includes('Line 3') && said.includes('AWS access key ID') && !said.includes(AWS), said);
  await page.keyboard.press('Control+Enter');
  await page.waitForTimeout(300);
  assert(await page.isDisabled('#publish'));
  assert.strictEqual(publishes(), before);
  await page.click('#anyway');
  const s = await landed(page, false);
  assert.strictEqual(publishes(), before + 1);
  ok('a secret is named by line and kind, never repeated; nothing is sent until "Share anyway"');
  // Taken out in version 2, it is still in version 1, which a link opens.
  await newVersion(page, s.pin, '# Deploy\n\nnothing here\n');
  await go(page, s.own);
  const made = grants();
  await newLink(page, {}, false);
  await page.waitForSelector('#link-form #share-secrets');
  assert.match(await page.textContent('#share-secrets'), /Line 3 in v1: AWS access key ID/);
  assert.strictEqual(grants(), made);
  await page.click('#anyway');
  await page.waitForSelector('#made-text');
  assert.strictEqual(grants(), made + 1);
  ok('a secret that only an older version has is named before another link, since a link opens older versions');
  const { pin: fine } = await publish(page, 'ok.md', 'nothing to see\n', { share: false });
  await go(page, `/#new-version=${fine}`);
  await page.waitForSelector('html[data-change=""]', { state: 'attached' });
  await page.fill('#text', leaky);
  const was = publishes();
  await page.keyboard.press('Control+Enter');
  await page.waitForSelector('#note[data-note="secret"]');
  assert.strictEqual(publishes(), was);
  assert.strictEqual((await page.textContent('#anyway')).trim(), 'Publish anyway');
  await page.click('#anyway');
  await page.waitForURL(`${base}/p/${fine}`);
  assert.strictEqual(publishes(), was + 1);
  assert(A.requests.some((r) => r.includes('/api/v1/publish') && list(r)), 'the list is told apart');
  ok('a new version is scanned too');

  // --- A server that refuses a link
  await page.route('**/api/v1/grants', (r) => r.fulfill({ status: 413, contentType: 'application/json', body: '{"error":"plan_limit","message":"this pin has 25 share links"}' }));
  await go(page, own);
  await newLink(page, {}, false);
  await page.waitForFunction(() => /No link was made: this pin has 25/.test(document.querySelector('#link-problem')?.textContent));
  assert.strictEqual(await page.locator('#made-text').count(), 0);
  await page.unroute('**/api/v1/grants');
  assert.match(A.bad.pop(), /413/); // the refusal this test made up
  ok('a refused link says why and is never shown');

  // Nothing secret left the author's browser in any request, URL or body:
  // not the seed, a pin's signing, owner or root key, a token or what is
  // derived from it. Keys are derived here the way kunai-core does.
  const crypto = require('crypto');
  const seedText = await (await kunai(page)).evaluate((k) => k.exportSeed());
  const seedRaw = Buffer.from(seedText.replace('kunai-seed-v1:', ''), 'base64url');
  const from = (key, info) => Buffer.from(crypto.hkdfSync('sha256', key, Buffer.alloc(0), info, 32));
  const secrets = [seedRaw];
  for (let i = 0; i < 6; i++) secrets.push(from(seedRaw, `kunai/v2/pin/${i}`), from(seedRaw, `kunai/v2/enc/${i}/0`), from(seedRaw, `kunai/v2/own/${i}`));
  assert(tokens.size >= 6);
  let lookups = 0;
  for (const t of tokens) {
    const raw = Buffer.from(t, 'base64url');
    secrets.push(raw, from(raw, 'kunai/v2/grant/wrap'));
    const id = from(raw, 'kunai/v2/grant/lookup');
    lookups += A.requests.some((r) => r.includes(id)) ? 1 : 0;
  }
  assert(lookups >= 5, 'the derivation matches the lookup IDs that were sent');
  for (const x of [...secrets]) secrets.push(Buffer.from(x.toString('base64url')));
  assert(A.requests.length > 50 && A.requests.some((b) => b.length > 1000), 'the requests were recorded');
  for (const x of secrets) assert(!A.requests.some((b) => b.includes(x)), 'a request from the author carried a seed, key or token');
  ok(`no seed, key or token in any of the author's ${A.requests.length} requests`);
  for (const u of [A, B]) await u.clean();
  fs.rmSync(dir, { recursive: true, force: true });
});
