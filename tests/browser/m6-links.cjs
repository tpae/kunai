// Share links in a real browser: none exists until it is asked for; the
// owner's list; a link for one folder; ends and revoking; the secret
// warning; and proof that neither a key nor a token leaves the author's
// browser. Usage: node m6-links.cjs <base-url>
const { base, person, go, pin: publish, landed, newLink, copyShare, newVersion, verdict, sharing, folder, cliFor, kunai, text, tokens, run, clipboard, assert, fs } = require('./lib.cjs');

const AWS = 'AKIA' + 'Q'.repeat(16);

run('m6-links', async (browser, ok) => {
  const A = await person(browser); // the author
  const B = await person(browser); // a reader with links only
  const { page } = A;
  const grants = () => A.requests.filter((r) => /\/api\/v1\/grants /.test(r.toString('latin1'))).length;

  // --- Just pinned: one main button, and no link before it is pressed
  const { pin, own } = await publish(page, 'plan.md', '# Plan v1\n\nalpha\n', { share: false });
  assert.strictEqual(await page.locator('.landing .big').count(), 1);
  assert.strictEqual((await page.textContent('#copy-share')).trim(), 'Copy share link');
  assert.strictEqual(grants(), 0);
  const cli = await cliFor(page);
  assert.deepStrictEqual(JSON.parse(cli('--json', 'links', `${base}${own}`)).links, []);
  await page.evaluate(() => navigator.clipboard.writeText('before'));
  const link = await copyShare(page);
  assert.strictEqual(await clipboard(page), link);
  let [row] = JSON.parse(cli('--json', 'links', `${base}${own}`)).links;
  const week = row.ends - Date.now() / 1000;
  assert(week > 7 * 86400 - 120 && week <= 7 * 86400, `ends in ${week} s`);
  assert.strictEqual(row.path, '');
  ok('"Copy share link" is the one main button; no link exists until it is pressed; it ends in 7 days and is copied');
  assert.strictEqual(cli('get', link), '# Plan v1\n\nalpha\n');
  assert.strictEqual(await text(link), '# Plan v1\n\nalpha\n');
  ok('the link opens in kunai get and as plain text');

  // What a reader sees.
  await go(B.page, link);
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  assert.match(await B.page.textContent('#rendered'), /alpha/);
  assert.match(await B.page.textContent('#author'), /^Shared with you$/);
  assert.match(await B.page.textContent('#author-sub'), /^by k51q…\w{4} · v\d+ · \d{4}-\d\d-\d\d$/);
  await B.page.click('#details-toggle');
  assert.strictEqual(await B.page.locator('#new-version-link, #unpin, #new-link, #links, .revoke').count(), 0);
  assert.match(await B.page.textContent('#link-note'), /latest version/);
  ok("a reader sees the pin, checked, the key once in the author line and none of the owner's controls");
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
  const words = async (n = 0) => (await page.locator('#links li').nth(n).innerText()).replace(/\s+/g, ' ');
  assert.match(await words(), /^Link [\w-]+ Revoke The whole pin Ends in \d days? Last used /);
  const forever = await newLink(page, { ends: 'Never', label: 'For the team' });
  assert.strictEqual(await clipboard(page), forever);
  await page.waitForFunction(() => document.querySelectorAll('#links li').length === 2);
  assert.match(await words(), /^For the team Revoke The whole pin No end Not used yet/);
  assert.match(await page.textContent('#link-count'), /2 of 25/);
  await go(page, own);
  await page.waitForSelector('#links li', { state: 'attached' });
  assert(!(await page.content()).includes(forever.split('/s/')[1]), 'the page knows an old token');
  ok('the panel lists links with label, what they cover, end and last use; a link is shown only when it is made');
  const quick = await newLink(page, { ends: '1 hour', window: true, label: 'Quick' });
  assert.match(await words(), /^Quick Revoke The whole pin Ends in (59 minutes|1 hour), or 10 minutes after it is first opened/);
  await go(B.page, quick);
  await go(page, own);
  await sharing(page);
  await page.waitForSelector('#links li');
  assert.match(await words(), /^Quick Revoke The whole pin Ends in (9|10) minutes Last used just now/);
  ok('"ends 10 minutes after it is first opened" starts at the first opening');
  assert.deepStrictEqual(await page.evaluate(() => { document.querySelector('#new-link').click(); return [...document.querySelectorAll('#link-ends button')].map((b) => b.textContent); }), ['1 hour', '1 day', '7 days', 'Never']);
  assert(!/one-time|once/i.test(await page.textContent('#link-form')));
  await page.click('#link-cancel');

  // --- Revoking
  await page.locator('#links li', { hasText: 'For the team' }).locator('.revoke').click();
  assert.match(await page.textContent('#ask'), /may have kept what they read/);
  await page.click('#ask >> text=Cancel');
  assert.strictEqual(await text(forever), '# Plan v2\n\nbeta\n');
  await page.locator('#links li', { hasText: 'For the team' }).locator('.revoke').click();
  await page.click('#really-revoke');
  await page.waitForFunction(() => document.querySelectorAll('#links li').length === 2);
  await go(B.page, forever);
  assert(await B.page.isVisible('#turned-off'));
  assert.match(await B.page.textContent('main'), /This link was turned off/);
  const dead = await B.page.textContent('main');
  await go(B.page, `${base}/s/${'A'.repeat(20)}`);
  assert.match(await B.page.textContent('main'), /This link is not complete.*Part of the address is missing/);
  await go(B.page, `${base}/s/${'A'.repeat(43)}`);
  assert.strictEqual(await B.page.textContent('main'), dead);
  await go(B.page, link);
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  ok('Revoke asks first; then that link shows "turned off", like one that never existed, and the others still open');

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
  const part = await newLink(page, { label: 'Just this' });
  assert.match(await words(), /^Just this Revoke shared Ends in/);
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

  // --- The secret warning, at pin time and again when sharing
  const leaky = `# Deploy\n\nexport AWS_ACCESS_KEY_ID=${AWS}\n`;
  const publishes = () => A.requests.filter((r) => r.includes('/api/v1/publish')).length;
  await go(page, '/');
  const before = publishes();
  await page.fill('#text', leaky);
  await page.click('#publish');
  await page.waitForSelector('#note[data-note="secret"]');
  const said = await page.textContent('#note');
  assert(said.includes('Line 3') && said.includes('AWS access key ID') && !said.includes(AWS), said);
  assert.strictEqual(publishes(), before);
  assert.strictEqual((await page.textContent('#publish')).trim(), 'Pin anyway');
  await page.click('#publish');
  const s = await landed(page, false);
  ok('a secret is named by line and kind, never repeated; nothing is sent until "Pin anyway"');
  const made = grants();
  await page.click('#copy-share');
  await page.waitForSelector('#share-secrets');
  assert.match(await page.textContent('#share-secrets'), /Line 3 in v1: AWS access key ID/);
  assert.strictEqual((await page.textContent('#copy-share')).trim(), 'Share anyway');
  assert.strictEqual(grants(), made);
  await copyShare(page);
  assert.strictEqual(grants(), made + 1);
  ok('and again when a link is made: no link until "Share anyway"');
  // Taken out in version 2, it is still in version 1, which a link opens.
  await newVersion(page, s.pin, '# Deploy\n\nnothing here\n');
  await go(page, s.own);
  await sharing(page, true);
  await page.click('#make-link');
  await page.waitForSelector('#link-form #share-secrets');
  assert.match(await page.textContent('#share-secrets'), /Line 3 in v1/);
  assert.strictEqual(grants(), made + 1);
  await page.click('#make-link');
  await page.waitForSelector('#made-text');
  ok('a secret that only an older version has is named too, since the link opens older versions');
  const { pin: fine } = await publish(page, 'ok.md', 'nothing to see\n', { share: false });
  await go(page, `/#new-version=${fine}`);
  await page.fill('#text', leaky);
  const was = publishes();
  await page.keyboard.press('Control+Enter');
  await page.waitForSelector('#note[data-note="secret"]');
  assert.strictEqual(publishes(), was);
  await page.click('#dismiss');
  assert.strictEqual((await page.textContent('#publish')).trim(), 'Pin v2');
  await page.click('#publish');
  await page.waitForSelector('.landing');
  ok('a new version is scanned too, and asks once');

  // --- A server that refuses a link
  await page.route('**/api/v1/grants', (r) => r.fulfill({ status: 413, contentType: 'application/json', body: '{"error":"plan_limit","message":"this pin has 25 share links"}' }));
  await go(page, own);
  await sharing(page, true);
  await page.click('#make-link');
  await page.waitForFunction(() => /No link was made: this pin has 25/.test(document.querySelector('#link-problem').textContent));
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
  for (const u of [A, B]) u.clean();
  fs.rmSync(dir, { recursive: true, force: true });
});
