// Private pins in a real browser: every link form with the key after the
// #, a new key and what the old one still opens, turning the link off, the
// secret warning, and proof that no key leaves the author's browser.
// Usage: node m6-private.cjs <base-url>
const { base, person, go, ready, pin: publish, idOf, cli, kunai, run, assert, execFileSync } = require('./lib.cjs');

const AWS = 'AKIA' + 'Q'.repeat(16);

run('m6-private', async (browser, ok) => {
  const A = await person(browser); // the author
  const B = await person(browser); // a reader with links only
  const { page } = A;
  const share = await publish(page, 'plan.md', '# Plan v1\n\nalpha\n');
  const pin = idOf(share);
  const key = share.split('#k=')[1];
  assert.strictEqual(key.length, 43);
  const seedText = await (await kunai(page)).evaluate((k) => k.exportSeed());
  const update = (link, text) => execFileSync(process.env.KUNAI_CLI, ['--instance', base, 'update', link, '-'], { input: text, env: { ...process.env, KUNAI_SEED: seedText } });
  update(share, '# Plan v2\n\nbeta\n');
  ok('the CLI updates a browser-made pin with the exported key');
  const alias = (await (await fetch(`${base}/api/v1/alias`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ pin }) })).json()).url;

  // What a reader sees at a link: the text, or which notice.
  async function read(url) {
    await go(B.page, url);
    const v = await B.page.$eval('#verified', (x) => ({ state: x.dataset.state }));
    const r = B.page.locator('#rendered');
    return {
      ...v,
      text: (await r.count()) ? await r.textContent() : null,
      source: (await r.count()) ? await r.getAttribute('data-source') : null,
      off: (await B.page.locator('#turned-off:visible').count()) > 0,
      asked: (await B.page.locator('#locked[data-state="asked"]').count()) > 0,
      art: await B.page.$eval('#pin', (a) => ({ ...a.dataset })),
    };
  }

  const first = await read(`${base}/p/${pin}/v/1#k=${key}`);
  const cid1 = first.art.version;
  const forms = {
    latest: `${base}/p/${pin}#k=${key}`,
    numbered: `${base}/p/${pin}/v/1#k=${key}`,
    permanent: `${base}/v/${cid1}#k=${key}`,
    alias: `${alias}#k=${key}`,
  };
  for (const [name, url] of Object.entries(forms)) {
    const r = await read(url);
    assert.strictEqual(r.state, 'verified', name);
    assert.strictEqual(r.source, 'browser', name);
    assert(r.text.includes(name === 'latest' || name === 'alias' ? 'beta' : 'alpha'), `${name}: ${r.text}`);
  }
  assert(!B.requests.some((r) => r.includes(key)), 'a request carried the key');
  ok(`#k= opens latest, numbered, permanent and alias links; the key was in none of the reader's ${B.requests.length} requests`);
  await read(forms.numbered);
  const hist = await B.page.$$eval('#history a.keep-key', (as) => as.map((a) => a.getAttribute('href')));
  assert(hist.length === 2 && hist.every((h) => h.endsWith(`#k=${key}`)), hist.join(' '));
  const kept = await B.page.$$eval('a.keep-key', (as) => as.map((a) => a.getAttribute('href')).filter(Boolean));
  assert(kept.every((h) => h.endsWith(`#k=${key}`) && !h.includes('?k=')), kept.join(' '));
  ok('links on the page keep the key after the #');
  await B.page.click('#raw-link');
  ok('a reader can download the text the browser opened');

  // --- A new key
  await go(page, `/p/${pin}/v/1`);
  assert.strictEqual(await page.textContent('#link-a') + await page.textContent('#link-b'), `${share.replace(/^https?:\/\//, '').replace(/#.*/, '')}#k=${key}`);
  await page.click('#details-toggle');
  await page.click('#new-key');
  const warning = await page.textContent('#ask');
  for (const s of ['stops working', 'may have kept what they read', 'old head record']) assert(warning.includes(s), `the question lacks "${s}": ${warning}`);
  await page.click('#ask >> text=Cancel');
  assert((await read(forms.latest)).text.includes('beta'));
  ok('the owner sees the link; the question states the limits plainly, and Cancel changes nothing');
  await page.click('#new-key');
  await page.click('#really-new-key');
  await page.waitForFunction(() => /New link/.test(document.querySelector('#link-note').textContent));
  const newKey = (await page.textContent('#link-b')).replace('#k=', '');
  assert(newKey.length === 43 && newKey !== key);
  for (const [name, url] of Object.entries(forms)) {
    const r = await read(url);
    assert.strictEqual(r.text, null, `${name}: the old key still opens`);
    assert(r.off, `${name}: not told that the link was turned off`);
    const raw = url.replace(`#k=${key}`, '').replace(/^(.*\/(p|v|a)\/.*)$/, '$1/raw') + `?k=${key}`;
    assert.strictEqual((await fetch(raw)).status, 403, `${name}: old ?k= at ${raw}`);
    const n = await read(url.replace(key, newKey));
    assert.deepStrictEqual([n.state, n.source], ['verified', 'browser'], `${name}: new key`);
  }
  const oldQ = await fetch(`${base}/p/${pin}?k=${key}`, { headers: { accept: 'text/html' } });
  assert.strictEqual(oldQ.status, 403);
  assert.strictEqual(oldQ.headers.get('cache-control'), 'no-store');
  ok('after a new key: the old one fails on every form, as #k= and as ?k=; the new one opens every form');
  const after = await read(`${base}/v/${cid1}#k=${newKey}`);
  assert.deepStrictEqual([after.art.version, after.art.content], [cid1, first.art.content]);
  assert(after.text.includes('alpha'));
  ok('the permanent link of version 1 opens with the new key; its CIDs are unchanged');
  update(`${base}/p/${pin}#k=${newKey}`, '# Plan v3\n\ngamma\n');
  const v3 = await read(`${base}/p/${pin}#k=${newKey}`);
  assert.strictEqual(v3.art.n, '3');
  assert.strictEqual((await read(`${base}/v/${v3.art.version}#k=${key}`)).text, null);
  ok('version 3, published after the new key, does not open with the old one');

  // --- Turning the link off
  await go(page, `/p/${pin}`);
  await page.click('#turn-off');
  await page.click('#really-turn-off');
  await page.waitForSelector('#link-box[data-state="off"]', { state: 'attached' });
  assert(await page.isDisabled('#copy-link'));
  const offView = await read(`${base}/p/${pin}#k=${newKey}`);
  assert(offView.off && offView.text === null);
  await go(page, `/p/${pin}`);
  assert.match(await page.textContent('#rendered'), /gamma/);
  assert.match(await page.textContent('#link-note'), /turned off/);
  await page.click('#new-key');
  await page.click('#really-new-key');
  await page.waitForSelector('#link-box[data-state="on"]', { state: 'attached' });
  const third = await page.textContent('#link-b');
  assert((await read(`${base}/p/${pin}${third}`)).text.includes('gamma'));
  ok('a turned-off link opens for nobody but the owner, until the owner makes a new key');

  // --- The secret warning
  const leaky = `# Deploy\n\nexport AWS_ACCESS_KEY_ID=${AWS}\n`;
  const publishes = () => A.requests.filter((r) => r.includes('/api/v1/publish')).length;
  for (const pub of [true, false]) {
    await go(page, '/');
    const before = publishes();
    await page.fill('#text', leaky);
    if (pub) await page.click('#public');
    await page.click('#publish');
    await page.waitForSelector('#note[data-note="secret"]');
    const said = await page.textContent('#note');
    assert(said.includes('Line 3') && said.includes('AWS access key ID') && !said.includes(AWS), said);
    assert.strictEqual(publishes(), before);
    assert.strictEqual((await page.textContent('#publish')).trim(), 'Pin anyway');
  }
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]');
  ok('a secret is named by line and kind, never repeated; nothing is sent until "Pin anyway"');
  const pubPin = idOf(await publish(page, 'ok.md', 'nothing to see\n', { pub: true }));
  await go(page, `/#new-version=${pubPin}`);
  await page.fill('#text', leaky);
  const before = publishes();
  await page.keyboard.press('Control+Enter');
  await page.waitForSelector('#note[data-note="secret"]');
  assert.strictEqual(publishes(), before);
  await page.click('#dismiss');
  assert.strictEqual((await page.textContent('#publish')).trim(), 'Pin v2');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]');
  ok('a new version is scanned too, and asks once');

  // --- An old bare key file, on a new device
  const C = await person(browser);
  await go(C.page, '/signin');
  await C.page.setInputFiles('#seed-import', { name: 'kunai-key.txt', mimeType: 'text/plain', buffer: Buffer.from(`${seedText.replace('kunai-seed-v1:', '')}\n`) });
  await C.page.waitForURL(`${base}/pins`);
  await ready(C.page);
  await go(C.page, `/p/${pin}`);
  assert.strictEqual(await C.page.textContent('#link-b'), third);
  ok('a bare key file from before the prefix still signs in, and shows the current link');

  // Nothing secret left the author's browser in any request, URL or body:
  // not the seed, a pin signing key, a content key or a link key. Keys are
  // derived here the way kunai-core does (HKDF-SHA256, no salt).
  const crypto = require('crypto');
  const seedRaw = Buffer.from(seedText.replace('kunai-seed-v1:', ''), 'base64url');
  const hk = (info) => Buffer.from(crypto.hkdfSync('sha256', seedRaw, Buffer.alloc(0), info, 32));
  assert.strictEqual(hk('kunai/v1/link/0/0').toString('base64url'), key, 'the derivation matches the real link key');
  const secrets = [seedRaw];
  for (let i = 0; i < 6; i++) {
    secrets.push(hk(`kunai/v1/pin/${i}`));
    for (let e = 0; e < 4; e++) secrets.push(hk(`kunai/v1/enc/${i}/${e}`), hk(`kunai/v1/link/${i}/${e}`));
  }
  for (const s of [...secrets]) secrets.push(Buffer.from(s.toString('base64url')));
  assert(A.requests.length > 50 && A.requests.some((b) => b.length > 1000), 'the requests were recorded');
  for (const s of secrets) assert(!A.requests.some((b) => b.includes(s)), 'a request from the author carried a seed or key');
  ok(`no seed, pin key, content key or link key in any of the author's ${A.requests.length} requests`);
  for (const u of [A, B, C]) u.clean();
});
