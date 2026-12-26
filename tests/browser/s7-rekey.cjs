// "Lock out past readers" in a real browser: a key a reader kept opens
// nothing from the next version on, and the page says what it does not undo.
// Usage: node s7-rekey.cjs <base-url>
const { base, person, go, pin: publish, landed, newLink, verdict, shares, folder, cliFor, kunai, text, accessible, run, assert } = require('./lib.cjs');

run('s7-rekey', async (browser, ok) => {
  const A = await person(browser);
  const B = await person(browser);
  const { page } = A;
  const words = '#links li';
  // Digits by chance: they take half of their size when compressed.
  const big = Array.from({ length: 700_000 }, () => `${String(Math.floor(Math.random() * 1e7)).padStart(7, '0')} `).join('');
  const dir = folder('plans', { 'README.md': '# Plans\n', 'team/a.md': '# A\n\nteam words\n', 'team/deep/b.txt': 'b\n', 'team/big.txt': big, 'other/keep.txt': 'kept\n' });
  await go(page, '/');
  await page.setInputFiles('#dir', dir);
  await page.waitForSelector('#folder .picks');
  await page.click('#publish');
  const f = await landed(page, false, 30000);
  const cli = await cliFor(page);
  await go(page, f.own);
  const all = await newLink(page, { label: 'Everything' });
  await go(page, `${f.own}#/team`);
  const team = await newLink(page, { label: 'Team' });
  await go(page, `${f.own}#/team/a.md`);
  const one = await newLink(page, { label: 'One file' });

  // What `kunai get` or git clone keeps: the grant, opened.
  await go(B.page, team);
  const kept = await B.page.evaluateHandle(async (t) => {
    const k = await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js'));
    return { k, access: await k.sharedAccess(t) };
  }, team.split('/s/')[1]);
  const opens = (n) => kept.evaluate(async ({ k, access }, at) => {
    const info = await k.getJSON(`/api/v1/pins/${access.pin()}`);
    const v = await k.olderVersion(access, info.versions.find((x) => x.n === at).cid);
    try { return !!(await k.resolvePath(v, '')).result; } catch (e) { return String(e.message); }
  }, n);
  assert.strictEqual(await opens(1), true);

  // --- Beside "End it", for each link
  await page.waitForFunction(() => document.querySelectorAll('#links li').length === 3);
  const row = page.locator(words, { has: page.locator('.label', { hasText: /^Team$/ }) });
  assert.strictEqual((await row.locator('.lockout').textContent()).trim(), 'Lock out past readers');
  await row.locator('.lockout').click();
  await page.waitForFunction(() => /MB/.test(document.querySelector('#ask')?.textContent));
  const said = await page.textContent('#ask');
  assert.match(said, /team/);
  assert.match(said, /up to 5\.\d MB is uploaded again/);
  assert.match(said, /2 links to it end/);
  assert.match(said, /Versions? .*already published stays? readable/);
  await accessible(page, 'the question');
  await page.click('#ask >> text=Keep it');
  assert.strictEqual(await opens(1), true);
  assert.strictEqual(await text(`${team}/raw/a.md`), '# A\n\nteam words\n');
  ok('"Lock out past readers" is beside "End it"; it says what it does, what it uploads, which links end and what stays readable; "Keep it" does nothing');

  const before = A.requests.length;
  await row.locator('.lockout').click();
  await page.click('#really-lock');
  await page.waitForFunction(() => /new keys/.test(document.querySelector('#links-note')?.textContent), null, { timeout: 30000 });
  assert.match(await page.textContent('#links-note'), /^v2 seals team under new keys/);
  assert.match(await page.textContent('#links-note'), /Everything.*still opens it/);
  await page.waitForFunction(() => document.querySelectorAll('#links li').length === 1);
  assert.strictEqual(await page.getAttribute('#pin', 'data-n'), '2');
  assert.strictEqual((await verdict(page)).state, 'verified');
  assert.strictEqual(await opens(1), true, 'what was published before stays readable');
  assert.notStrictEqual(await opens(2), true, 'the kept key opens the version after');
  for (const l of [team, one]) assert.strictEqual((await fetch(l)).status, 404);
  assert.strictEqual(await text(`${all}/raw/team/a.md`), '# A\n\nteam words\n');
  assert.strictEqual((await text(`${all}/raw/team/big.txt`)).length, big.length);
  assert.strictEqual(await text(`${all}/raw/other/keep.txt`), 'kept\n');
  const sent = A.requests.slice(before);
  const bytes = sent.reduce((n, b) => n + b.length, 0);
  assert(bytes > 2_500_000 && bytes < 3_600_000, `${bytes} bytes sent`);
  for (const r of sent) assert(!/team|other|keep\.txt/.test(r.toString('latin1')), 'a request names a path');
  ok('the next version locks the kept key out; links to the path end, one to the folder above goes on; only the path is uploaded');

  // A link made on this page now opens the new version, and only from it on.
  await go(page, `${f.own}#/team`);
  const again = await newLink(page, { label: 'Again' });
  await go(B.page, again);
  assert.strictEqual((await verdict(B.page)).state, 'verified');
  assert.strictEqual(await text(`${again}/raw/a.md`), '# A\n\nteam words\n');
  assert.strictEqual((await fetch(`${again}/v/1`)).status, 404);

  // --- The whole pin, and a pin of one file
  await go(page, f.own);
  await shares(page);
  await page.waitForSelector(words);
  await page.locator(words, { hasText: 'Everything' }).locator('.lockout').click();
  await page.click('#really-lock');
  await page.waitForFunction(() => /^v3 seals the whole pin under new keys/.test(document.querySelector('#links-note')?.textContent), null, { timeout: 30000 });
  assert.strictEqual(await page.locator(words).count(), 0);
  assert.strictEqual(await page.textContent('#pin-title'), 'plans');
  assert.strictEqual((await fetch(all)).status, 404);
  const whole = await newLink(page, {});
  await go(B.page, whole);
  assert.strictEqual((await verdict(B.page)).state, 'verified', 'a link does not reach the version before the re-key, and says so without alarm');
  assert.match(await B.page.textContent('#listing'), /README\.md/);
  cli('verify', whole);
  assert.strictEqual(cli('get', `${whole}/files/other/keep.txt`), 'kept\n');
  const single = await publish(page, 'one.md', 'one\n');
  await go(page, single.own);
  await shares(page);
  await page.waitForSelector(words);
  await page.click(`${words} .lockout`);
  await page.click('#really-lock');
  await page.waitForFunction(() => /^v2 seals/.test(document.querySelector('#links-note')?.textContent));
  assert.strictEqual((await fetch(single.link)).status, 404);
  assert.match(await page.textContent('#rendered'), /one/);
  assert.strictEqual(cli('get', `${base}${single.own}`), 'one\n');
  ok('a whole folder and a pin of one file are locked the same way, and keep their names');

  A.clean();
  B.clean();
  ok('no console errors, foreign requests or tokens in requests');
});
