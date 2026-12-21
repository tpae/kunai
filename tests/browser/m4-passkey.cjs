// Milestone 4 in a real browser (headless Chromium):
//  1. publish from the page: the pin is prepared, signed and encrypted in
//     WASM, and the CLI then verifies and decrypts it independently;
//  2. the passkey flow with a virtual authenticator that supports PRF:
//     protect the key, lose the device's storage, restore from the passkey.
// Usage: node m4-passkey.cjs <base-url>   (base must use "localhost")
const { chromium } = require('playwright');
const { execFileSync } = require('child_process');
const assert = require('assert');

const base = process.argv[2];
const cli = process.env.KUNAI_CLI;

(async () => {
  const browser = await chromium.launch();
  const ctx = await browser.newContext();
  const page = await ctx.newPage();
  const errors = [];
  page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
  page.on('pageerror', (e) => errors.push(String(e)));

  // 1. Publish from the page.
  await page.goto(base + '/');
  await page.waitForFunction(() => document.querySelector('#lang').options.length > 0);
  // The editor is CodeMirror; type into it as a person would.
  await page.waitForSelector('.cm-content');
  await page.click('.cm-content');
  await page.keyboard.insertText('# From the browser\n\nSigned and sealed in WASM.\n');
  await page.fill('#title', 'Browser pin');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 20000 });
  const link = await page.textContent('#share-link');
  assert(link.includes('?k='), 'private by default');
  console.log('ok   published from the page:', link);
  if (cli) {
    const out = execFileSync(cli, ['get', link], { encoding: 'utf8' });
    assert.strictEqual(out, '# From the browser\n\nSigned and sealed in WASM.\n');
    console.log('ok   the CLI verified and decrypted the browser-made pin');
  }
  const r = await page.request.get(link);
  assert.strictEqual(r.headers()['cache-control'], 'no-store');

  // 2. Passkey with PRF.
  const cdp = await ctx.newCDPSession(page);
  await cdp.send('WebAuthn.enable');
  const { authenticatorId } = await cdp.send('WebAuthn.addVirtualAuthenticator', {
    options: { protocol: 'ctap2', ctap2Version: 'ctap2_1', transport: 'internal', hasResidentKey: true,
      hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true, hasPrf: true },
  });
  await page.goto(base + '/me');
  await page.waitForSelector('#pins table');
  const seedBefore = await page.evaluate(async () => (await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js'))).exportSeed());
  await page.click('#passkey-create');
  await page.waitForFunction(() => /protected by a passkey/.test(document.querySelector('#key-status').textContent)
    || document.querySelector('#key-status').className === 'bad', { timeout: 20000 });
  const st = await page.textContent('#key-status');
  assert(/protected by a passkey/.test(st), st);
  console.log('ok   passkey created; key stored on the server encrypted under its PRF output');
  const creds = await cdp.send('WebAuthn.getCredentials', { authenticatorId });
  assert.strictEqual(creds.credentials.length, 1);

  // Simulate a new device: wipe this origin's IndexedDB, keep the passkey.
  // Delete from a page with no open connection, and wait for real success:
  // a delete that is "blocked" by an open connection has not happened yet.
  await page.goto(base + '/healthz');
  const del = await page.evaluate(() => new Promise((res) => {
    const r = indexedDB.deleteDatabase('kunai');
    r.onsuccess = () => res('deleted'); r.onerror = () => res('error'); r.onblocked = () => res('blocked');
  }));
  assert.strictEqual(del, 'deleted');
  await page.goto(base + '/me');
  await page.waitForFunction(() => /not published anything/.test(document.querySelector('#ownership').textContent), null, { timeout: 10000 });
  await page.click('#passkey-restore');
  await page.waitForFunction(() => document.querySelector('#key-status').textContent.length > 0, { timeout: 20000 });
  const rs = await page.textContent('#key-status');
  assert.match(rs, /Key restored\. Found 1 pin/, rs);
  const seedAfter = await page.evaluate(async () => (await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js'))).exportSeed());
  assert.strictEqual(seedAfter, seedBefore, 'same seed after restore');
  await page.waitForSelector('#pins table');
  console.log('ok   restored the same key from the passkey and rediscovered the pin');

  // The restored key can publish a new version of the old pin.
  const pin = new URL(link).pathname.split('/')[2];
  const v = await page.evaluate(async (pin) => (await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js'))).publishVersion(pin, 'version two\n', 'text', 'Browser pin'), pin);
  assert.strictEqual(v.n, 2);
  const r2 = await page.request.get(link);
  assert.strictEqual(await r2.text(), 'version two\n');
  console.log('ok   the restored key published version 2; the old share link still opens it');

  // A different passkey cannot read this keychain.
  await cdp.send('WebAuthn.removeVirtualAuthenticator', { authenticatorId });
  await cdp.send('WebAuthn.addVirtualAuthenticator', {
    options: { protocol: 'ctap2', ctap2Version: 'ctap2_1', transport: 'internal', hasResidentKey: true,
      hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true, hasPrf: true },
  });
  const msg = await page.evaluate(async () => { try { await (await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js'))).passkeyRestore(); return 'restored'; } catch (e) { return e.message; } });
  assert.notStrictEqual(msg, 'restored');
  // This fails inside WebAuthn (the new authenticator has no credential for
  // this site), so it never reaches the server. The server-side check, a GET
  // or PUT signed by another passkey's keys gets 401, is in the server's
  // keychain_endpoints test.
  console.log('ok   a different authenticator has no credential to restore with:', msg.slice(0, 60));

  assert.deepStrictEqual(errors.filter((e) => !/NotAllowedError|status of 404/.test(e)), [], 'no console errors (including CSP violations)');
  await browser.close();
  console.log('milestone 4 browser checks passed');
})().catch((e) => { console.error(e); process.exit(1); });
