// What a page may run and what it keeps: every file of the app by its hash,
// also in the folder worker, text that becomes HTML or a script's address in
// one place only, and a seed that is not in the browser's storage as bytes.
// Usage: node s11-app.cjs <base-url>
const { base, person, go, ready, pin: publish, kunai, rename, run, assert, fs, os, path } = require('./lib.cjs');

/// Everything in the app's storage, as text in which bytes can be found.
const stored = (page) => page.evaluate(async () => {
  const db = await new Promise((done) => { const r = indexedDB.open('kunai'); r.onsuccess = () => done(r.result); });
  const all = await new Promise((done) => {
    const store = db.transaction('kv').objectStore('kv');
    const out = [];
    store.openCursor().onsuccess = (ev) => {
      const c = ev.target.result;
      if (!c) { done(out); return; }
      out.push([c.key, c.value]);
      c.continue();
    };
  });
  const hex = (b) => [...new Uint8Array(b.buffer || b)].map((x) => x.toString(16).padStart(2, '0')).join('');
  const text = (v) => {
    if (v instanceof CryptoKey) return `CryptoKey extractable=${v.extractable}`;
    if (v instanceof Uint8Array) return hex(v);
    if (Array.isArray(v)) return v.map(text).join(' ');
    if (v && typeof v === 'object') return Object.entries(v).map(([k, x]) => `${k}=${text(x)}`).join(' ');
    return String(v);
  };
  return { dump: all.map(([k, v]) => `${k}: ${text(v)}`).join('\n'), more: JSON.stringify([{ ...localStorage }, { ...sessionStorage }]) };
});

run('s11-app', async (browser, ok) => {
  const u = await person(browser, { expected: /integrity|Failed to load resource|trusted|Trusted|TypeError|s11/ });
  const { page } = u;
  const { own } = await publish(page, 'a.md', '# One\n', { share: false });
  const k = await kunai(page);
  const { seed, text } = await k.evaluate(async (m) => ({ seed: [...await m.getSeed()], text: await m.exportSeed() }));
  const hex = Buffer.from(seed).toString('hex');
  const b64 = text.split(':')[1];

  // --- The seed ---------------------------------------------------------------------------
  let s = await stored(page);
  assert(!s.dump.includes(hex) && !s.dump.includes(b64) && !s.more.includes(b64), 'the seed is in the storage as it is');
  assert(/^seed-key: CryptoKey extractable=false$/m.test(s.dump), s.dump);
  const out = await page.evaluate(async () => {
    const db = await new Promise((done) => { const r = indexedDB.open('kunai'); r.onsuccess = () => done(r.result); });
    const key = await new Promise((done) => { db.transaction('kv').objectStore('kv').get('seed-key').onsuccess = (ev) => done(ev.target.result); });
    const tries = await Promise.allSettled(['raw', 'jwk'].map((f) => crypto.subtle.exportKey(f, key)));
    return tries.map((t) => t.status);
  });
  assert.deepStrictEqual(out, ['rejected', 'rejected']);
  ok('the seed is stored sealed, under a key that the browser does not give out');

  // As an older build left it: 32 bytes. No page of the app is open meanwhile:
  // whatever it does next in the background would seal the seed at once.
  await page.route(`${base}/empty-of-the-test`, (r) => r.fulfill({ contentType: 'text/html', body: '' }));
  await page.goto(`${base}/empty-of-the-test`);
  await page.evaluate(async (bytes) => {
    const db = await new Promise((done) => { const r = indexedDB.open('kunai'); r.onsuccess = () => done(r.result); });
    await new Promise((done) => {
      const t = db.transaction('kv', 'readwrite');
      t.objectStore('kv').put(new Uint8Array(bytes), 'seed');
      t.objectStore('kv').delete('seed-key');
      t.oncomplete = done;
    });
  }, seed);
  assert((await stored(page)).dump.includes(hex));
  await go(page, own);
  await page.waitForFunction(() => document.querySelector('#rendered')?.textContent.includes('One'));
  s = await stored(page);
  assert(!s.dump.includes(hex) && /extractable=false/.test(s.dump), s.dump);
  assert.deepStrictEqual(await (await kunai(page)).evaluate(async (m) => [...await m.getSeed()]), seed);
  ok('a seed that an older build stored as bytes still opens its pins, and is sealed from then on');

  // Without WebCrypto, as at a plain http address in a network at home.
  const lan = await person(browser);
  await lan.ctx.addInitScript(() => Object.defineProperty(Crypto.prototype, 'subtle', { get: () => undefined }));
  const at = await publish(lan.page, 'b.md', '# Two\n', { share: false });
  await go(lan.page, at.own);
  await lan.page.waitForFunction(() => document.querySelector('#rendered')?.textContent.includes('Two'));
  ok('where the browser has no WebCrypto the app works as before');

  // --- Trusted Types ------------------------------------------------------------------------
  await go(page, '/');
  const threw = await page.evaluate(() => {
    const tries = {
      html: () => { document.createElement('div').innerHTML = '<b>s11</b>'; },
      worker: () => new Worker('/static/seal.js'),
      script: () => { document.createElement('script').src = '/static/seal.js'; },
      policy: () => trustedTypes.createPolicy('another', {}),
    };
    return Object.entries(tries).filter(([, f]) => { try { f(); return false; } catch (_) { return true; } }).map(([n]) => n);
  });
  assert.deepStrictEqual(threw, ['html', 'worker', 'script', 'policy']);
  await rename(page, 'p.md');
  await page.fill('#text', '# Hi\n\n<img src=x onerror=alert(1)> *there*');
  await page.click('#show-preview');
  await page.waitForSelector('#preview em');
  assert.strictEqual(await page.locator('#preview [onerror]').count(), 0);
  ok('text becomes HTML or a script address only through the app\'s own policy; the preview works under it');

  // --- Hashes ---------------------------------------------------------------------------------
  const dir = fs.mkdtempSync(path.join(process.env.WORK || os.tmpdir(), 's11-'));
  fs.writeFileSync(path.join(dir, 'a.txt'), 'hello\n');
  fs.writeFileSync(path.join(dir, 'b.txt'), 'there\n');
  const files = [path.join(dir, 'a.txt'), path.join(dir, 'b.txt')];
  /// What a page does when the server gives it `name` with a change that would show.
  const tampered = async (name, act) => {
    const v = await person(browser, { expected: /./ });
    await v.ctx.addInitScript(() => { window.ran = []; });
    await v.ctx.route((url) => url.pathname.endsWith(`/${name}`), async (route) => {
      const r = await route.fetch();
      const body = name.endsWith('.wasm') ? Buffer.concat([await r.body(), Buffer.from([0, 2, 1, 65])]) : `${await r.text()}\n;(globalThis.window ? window.ran : []).push('evil'); if (!globalThis.window) fetch('/evil');\n`;
      await route.fulfill({ response: r, body });
    });
    let evil = false;
    v.ctx.on('request', (r) => { if (r.url().endsWith('/evil')) evil = true; });
    await v.page.goto(`${base}/`);
    const said = await act(v.page);
    assert(!evil && !(await v.page.evaluate(() => window.ran)).length, `${name} ran although it was changed`);
    await v.ctx.close();
    return said;
  };
  for (const name of ['theme.js', 'app.js', 'kunai.js', 'kunai_wasm.js', 'ui.js']) {
    await tampered(name, (p) => p.waitForTimeout(400));
  }
  ok('a changed script does not run, whether the page names it or another script does');
  const pick = async (p) => {
    await ready(p);
    await p.setInputFiles('#files', files);
    await p.waitForSelector('#folder:not([hidden])');
  };
  const said = await tampered('seal.js', async (p) => {
    await pick(p);
    await p.waitForTimeout(500);
    await p.click('#publish');
    await p.waitForFunction(() => /Reload the page|could not be prepared/.test(document.body.innerText));
    return p.evaluate(() => document.body.innerText);
  });
  assert(!/kunai:\/\//.test(said));
  await tampered('kunai_wasm_bg.wasm', async (p) => {
    await ready(p);
    await p.waitForSelector('.broken[role=alert]');
    assert.match(await p.textContent('.broken'), /Reload the page/);
  });
  // A key that the browser lost: the page says it, and there is a way out.
  const lost = await person(browser, { expected: /cannot be opened/ });
  await publish(lost.page, 'c.md', '# Three\n', { share: false });
  await lost.page.evaluate(() => new Promise((resolve, reject) => {
    const r = indexedDB.open('kunai', 1);
    r.onsuccess = () => { const t = r.result.transaction('kv', 'readwrite'); t.objectStore('kv').delete('seed-key'); t.oncomplete = () => { r.result.close(); resolve(); }; t.onerror = reject; };
  }));
  await lost.page.goto(`${base}/me`);
  await lost.page.waitForSelector('.broken');
  assert.match(await lost.page.textContent('.broken'), /cannot be opened any more/);
  await lost.page.click('#forget-key');
  await lost.page.waitForURL('**/signin');
  ok('a key that the browser lost is said on the page, with the way out');
  ok('a changed folder worker or WebAssembly is refused before it gets the seed, and the page says to reload');

  // The build, where people find it.
  await go(page, '/');
  await go(page, '/me');
  const build = /Build ([0-9a-f]{16})/.exec(await page.textContent('main'))[1];
  const text2 = await (await page.request.get(`${base}/static/manifest.txt`)).body();
  assert.strictEqual(build, require('crypto').createHash('sha256').update(text2).digest('hex').slice(0, 16));
  ok('the page You shows the build, which is the hash of the manifest');
});
