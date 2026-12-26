// A key and its passkey, in a real browser with a virtual authenticator
// that supports PRF: publish without signing in, keep the pin with a
// passkey, lose the device's storage, sign in again, carry on; the key
// file; signing out. Usage: node m4-passkey.cjs <base-url>
const { base, person, passkeys, go, ready, pin: publish, verdict, cliFor, kunai, shares, text, run, assert, fs } = require('./lib.cjs');

run('m4-passkey', async (browser, ok) => {
  const u = await person(browser, { expected: /NotAllowedError/ });
  const { page, auth } = u;
  const seed = async () => (await kunai(page)).evaluate((k) => k.exportSeed());

  const md = '# From the browser\n\nSigned and sealed in WASM.\n';
  const { pin, own, link } = await publish(page, 'browser.md', md);
  assert.match(link, /\/s\/[A-Za-z0-9_-]{43}$/);
  const cli = await cliFor(page);
  assert.strictEqual(cli('get', link), md);
  assert.strictEqual(cli('get', `${base}${own}`), md);
  ok('a pin made in the page opens with the CLI, by its link and with the same key');
  const r = await page.request.get(link);
  assert.strictEqual(r.headers()['cache-control'], 'no-store');
  assert.strictEqual(await r.text().then((t) => t.includes('Signed and sealed')), true);
  ok('the link answers a plain request with the text, and is not cacheable');

  // "Add a passkey to keep it".
  const before = await (await kunai(page)).evaluate((k) => k.getSeed().then((s) => [...s]));
  assert.match(await page.textContent('#under-line'), /^Kept until \d{4}-\d\d-\d\d\. Add a passkey to keep it\.$/);
  await page.click('#keep-it');
  await page.waitForURL(`${base}/me`);
  await ready(page);
  await page.click('#passkey-create');
  await page.waitForFunction(() => /browser\.md is in your account now, and stays/.test(document.querySelector('#key-status').textContent));
  const creds = await auth.cdp.send('WebAuthn.getCredentials', { authenticatorId: auth.authenticatorId });
  assert.strictEqual(creds.credentials.length, 1);
  await go(page, '/me');
  assert.match(await page.textContent('#ownership'), /kept with a passkey/);
  ok('"Add a passkey to keep it" leads to one; the key is stored encrypted under it and the pin is in the account');

  // A new device: this origin's storage gone, the passkey still there.
  await page.click('#sign-out');
  await page.click('#really-out');
  await page.waitForURL(`${base}/`);
  await ready(page);
  await go(page, '/me');
  assert.match(await page.textContent('#ownership'), /not pinned anything/);
  ok('signing out leaves no key in the browser');
  await go(page, '/signin');
  await page.click('#passkey-go');
  await page.waitForURL(`${base}/pins`);
  await page.waitForSelector('#pinlist li:not(.wait)');
  assert.match(await page.textContent('#pinlist'), /browser\.md/);
  const after = await (await kunai(page)).evaluate((k) => k.getSeed().then((s) => [...s]));
  assert.deepStrictEqual(after, before);
  ok('signing in with the passkey brings back the same key and finds the pin, name and all');

  const v = await (await kunai(page)).evaluate((k, p) => k.publishVersion(p, 'version two\n', 'text', 'browser.md'), pin);
  assert.strictEqual(v.n, 2);
  assert.strictEqual(await text(link), 'version two\n');
  ok('the restored key publishes version 2; the link shows it');

  // The key file: saved here, used in another browser.
  const seedText = await seed();
  assert.match(seedText, /^kunai-seed-v1:[A-Za-z0-9_-]{43}$/);
  await go(page, '/me');
  const [file] = await Promise.all([page.waitForEvent('download'), page.click('#seed-export')]);
  assert.strictEqual(file.suggestedFilename(), 'kunai-key.txt');
  assert.strictEqual(fs.readFileSync(await file.path(), 'utf8'), `${seedText}\n`);
  const other = await person(browser);
  await go(other.page, '/signin');
  await other.page.setInputFiles('#seed-import', { name: 'photo.jpg', mimeType: 'image/jpeg', buffer: Buffer.from('not a key') });
  await other.page.waitForSelector('#key-status[data-state="bad"]');
  await other.page.setInputFiles('#seed-import', await file.path());
  await other.page.waitForURL(`${base}/pins`);
  await other.page.waitForSelector('#pinlist li:not(.wait)');
  await go(other.page, own);
  assert.strictEqual((await verdict(other.page)).state, 'verified');
  assert.match(await other.page.textContent('#rendered'), /version two/);
  await shares(other.page);
  assert.strictEqual(await other.page.locator('#links li').count(), 1);
  ok('the key file opens the pins in another browser, which lists their links; a file that is no key says so');

  // Another passkey has nothing to restore with.
  await auth.cdp.send('WebAuthn.removeVirtualAuthenticator', { authenticatorId: auth.authenticatorId });
  await passkeys(u.ctx, page);
  const msg = await (await kunai(page)).evaluate(async (k) => { try { await k.passkeyRestore(); return 'restored'; } catch (e) { return e.name; } });
  assert.strictEqual(msg, 'NotAllowedError');
  ok('a different authenticator has no credential to sign in with');
  u.clean();
  other.clean();
});
