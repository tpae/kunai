// Milestone 6 in a real browser (headless Chromium): browser-only #k= links
// on every link form, share-link replacement from the pin page, and secret
// scanning before public publishes (new pins and new versions).
// Usage: node m6-private.cjs <base-url>   (base must use "localhost")
const { chromium } = require('playwright');
const assert = require('assert');
const { execFileSync } = require('child_process');

const base = process.argv[2];
let checks = 0;
const ok = (msg) => { checks++; console.log('ok  ', msg); };
// 403: an old key on a ?k= page. 404: pin-index probing.
const EXPECTED = /status of (404|403)/;

async function newUser(browser) {
  const ctx = await browser.newContext();
  await ctx.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: base });
  const errors = [];
  const requests = [];
  const bodies = [];
  ctx.on('page', (p) => {
    p.on('console', (m) => { if (m.type() === 'error' && !EXPECTED.test(m.text())) errors.push(m.text()); });
    p.on('pageerror', (e) => errors.push(String(e)));
  });
  ctx.on('request', (r) => { requests.push(r.url()); bodies.push(Buffer.concat([Buffer.from(r.url()), r.postDataBuffer() || Buffer.alloc(0)])); });
  const page = await ctx.newPage();
  return { ctx, page, errors, requests, bodies };
}

async function typeInto(page, text) {
  await page.click('.cm-content');
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.press('Delete');
  await page.keyboard.insertText(text);
}

async function publish(page, { text, title = '', pub = false }) {
  await page.goto(base + '/');
  await page.waitForSelector('.cm-content');
  await typeInto(page, text);
  await page.fill('#title', title);
  if (pub) await page.check('#public');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 30000 });
  return page.textContent('#share-link');
}

async function verified(page) {
  await page.waitForFunction(() => ['verified', 'failed'].includes(document.querySelector('#verified')?.dataset.state), null, { timeout: 20000 });
  return page.$eval('#verified', (d) => d.dataset.state);
}

// Open a link in a reader's page; return what the page shows.
async function read(page, url) {
  // From a blank page: going from /p/x to /p/x#k=... is only a fragment
  // change, which does not load the page again.
  await page.goto('about:blank');
  await page.goto(url);
  const state = await verified(page);
  await page.waitForFunction(() => document.querySelector('#rendered') || document.querySelector('#locked')?.classList.contains('bad') || document.querySelector('#locked'), null, { timeout: 20000 });
  // #locked is replaced once the browser decrypts; give it the chance.
  await page.waitForFunction(() => document.querySelector('#rendered') || document.querySelector('#locked.bad'), null, { timeout: 20000 }).catch(() => {});
  const art = await page.$eval('#pin', (a) => ({ ...a.dataset }));
  const rendered = await page.$('#rendered');
  return {
    state,
    art,
    text: rendered ? await rendered.textContent() : null,
    source: rendered ? await rendered.getAttribute('data-source') : null,
    locked: await page.$eval('#content', (c) => c.textContent),
  };
}

const cli = (args, input, env = {}) => execFileSync(process.env.KUNAI_CLI, args, { input, env: { ...process.env, KUNAI_INSTANCE: base, ...env }, encoding: 'utf8' }).trim();

(async () => {
  const browser = await chromium.launch();
  const A = await newUser(browser); // the author
  const B = await newUser(browser); // a reader with links only
  const page = A.page;

  // --- A private pin with two versions; the second from the CLI with the exported key ----------
  const share = await publish(page, { text: '# Plan v1\n\nalpha\n', title: 'Plan' });
  const pin = new URL(share).pathname.split('/')[2];
  const key = new URL(share).searchParams.get('k');
  assert(pin && key && key.length === 43);
  const seedText = await page.evaluate(async () => (await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js'))).exportSeed());
  assert(/^kunai-seed-v1:[A-Za-z0-9_-]{43}$/.test(seedText), seedText);
  ok('the browser exports the key as kunai-seed-v1:<b64url>');
  cli(['update', share, '-'], '# Plan v2\n\nbeta\n', { KUNAI_SEED: seedText });
  ok('the CLI updates a browser-made pin with the exported key');
  const alias = (await (await fetch(base + '/api/v1/alias', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ pin }) })).json()).url;
  const v1page = await read(B.page, `${base}/p/${pin}/v/1#k=${key}`);
  const cid1 = v1page.art.version;
  const content1 = v1page.art.content;

  // --- #k= on every link form, and the key never leaves the browser -----------------------------
  B.requests.length = 0;
  const forms = {
    latest: `${base}/p/${pin}#k=${key}`,
    numbered: `${base}/p/${pin}/v/1#k=${key}`,
    permanent: `${base}/v/${cid1}#k=${key}`,
    alias: `${alias}#k=${key}`,
  };
  for (const [name, url] of Object.entries(forms)) {
    const r = await read(B.page, url);
    assert.strictEqual(r.state, 'verified', `${name}: ${r.state}`);
    assert.strictEqual(r.source, 'browser', `${name}: rendered by ${r.source}`);
    assert(r.text.includes(name === 'latest' || name === 'alias' ? 'beta' : 'alpha'), `${name}: ${r.text}`);
  }
  assert(!B.requests.some((u) => u.includes(key)), 'a request carried the key');
  ok('#k= opens latest, numbered (old version), permanent and alias links; decrypted and rendered in the browser');
  ok(`the key was in none of the reader's ${B.requests.length} requests`);
  const latestB = await read(B.page, forms.alias);
  assert.strictEqual(latestB.art.n, '2');
  ok('the alias #k= link lands on the latest version (2), fragment kept across the redirect');

  // The raw link button keeps the key in the fragment form too.
  await read(B.page, forms.numbered);
  assert.strictEqual(await B.page.$eval('#raw-link', (a) => a.getAttribute('href')), `/p/${pin}/v/1/raw#k=${key}`);
  assert.strictEqual(await B.page.$eval('#permalink', (a) => a.getAttribute('href')), `/v/${cid1}#k=${key}`);
  const hist = await B.page.$$eval('#history a.keep-key', (as) => as.map((a) => a.getAttribute('href')));
  assert(hist.length === 2 && hist.every((h) => h.endsWith(`#k=${key}`)), hist.join(' '));
  ok('links on a #k= page keep the key in the fragment');

  // --- Owner: current share links, then replace ------------------------------------------------
  await page.goto(`${base}/p/${pin}/v/1`);
  await page.waitForSelector('#share-links[data-state="current"]');
  const shown = await page.$eval('#share-latest', (s) => s.textContent);
  assert.strictEqual(shown, share);
  assert.strictEqual(await page.$eval('#share-browser', (s) => s.textContent), `${base}/p/${pin}#k=${key}`);
  assert.strictEqual(await page.$eval('#share-permanent', (s) => s.textContent), `${base}/v/${cid1}#k=${key}`);
  ok('the owner sees the current share links (share, browser-only, permanent, numbered)');
  assert(!(await B.page.goto(`${base}/p/${pin}`).then(() => B.page.$('#rotate'))), 'reader sees owner actions');
  ok('a reader sees no owner actions');

  let message = '';
  page.once('dialog', (d) => { message = d.message(); d.dismiss(); });
  await page.click('#rotate');
  await page.waitForTimeout(300);
  for (const s of ['stops working', 'may have kept the text', 'old head record', 'publish after this']) assert(message.includes(s), `warning lacks "${s}": ${message}`);
  assert.strictEqual(await page.$eval('#share-links', (s) => s.dataset.state), 'current');
  assert.strictEqual((await read(B.page, forms.latest)).state, 'verified');
  assert((await read(B.page, forms.latest)).text.includes('beta'));
  ok('the confirmation states the limit plainly; dismissing it changes nothing');

  await page.goto(`${base}/p/${pin}/v/1`);
  await page.waitForSelector('#share-links[data-state="current"]');
  page.once('dialog', (d) => d.accept());
  await page.click('#rotate');
  await page.waitForSelector('#share-links[data-state="replaced"]', { timeout: 20000 });
  const newShare = await page.$eval('#share-latest', (s) => s.textContent);
  const newKey = new URL(newShare).searchParams.get('k');
  assert(newKey && newKey !== key);
  assert.strictEqual(await page.$eval('#share-permanent', (s) => s.textContent), `${base}/v/${cid1}#k=${newKey}`);
  ok('"Replace share link" shows the new links');

  // Old key: fails on every form, in both ?k= and #k=. New key: works on every form.
  for (const [name, url] of Object.entries(forms)) {
    const r = await read(B.page, url);
    assert.strictEqual(r.text, null, `${name}: old #k= still opens`);
    assert(r.locked.includes('does not open'), `${name}: ${r.locked}`);
    // The same key as ?k= on the raw form: the server refuses it.
    const raw = url.replace(`#k=${key}`, '').replace(/^(.*\/(p|v)\/.*)$/, '$1/raw') + `?k=${key}`;
    const res = await fetch(raw, { redirect: 'follow' });
    assert.strictEqual(res.status, 403, `${name}: old ?k= gives ${res.status} at ${raw}`);
    const n = await read(B.page, url.replace(key, newKey));
    assert.strictEqual(n.state, 'verified', `${name} new key`);
    assert.strictEqual(n.source, 'browser');
  }
  // An old ?k= page link: the server says so, in a response nobody caches.
  const oldQ = await B.page.goto(`${base}/p/${pin}?k=${key}`);
  assert.strictEqual(oldQ.status(), 403);
  assert((await B.page.textContent('body')).includes('does not open this pin'));
  assert.strictEqual(oldQ.headers()['cache-control'], 'no-store');
  ok('after replace: old #k= and ?k= links fail on every form; new #k= links open every form');

  const after = await read(B.page, `${base}/v/${cid1}#k=${newKey}`);
  assert.strictEqual(after.art.version, cid1);
  assert.strictEqual(after.art.content, content1);
  assert(after.text.includes('alpha'));
  ok('the permanent link of version 1 opens with the new key; version and content CIDs unchanged');

  // A version published after the replace is out of reach of the old key.
  cli(['update', newShare, '-'], '# Plan v3\n\ngamma\n', { KUNAI_SEED: seedText });
  const v3 = await read(B.page, `${base}/p/${pin}#k=${newKey}`);
  assert.strictEqual(v3.art.n, '3');
  const v3old = await read(B.page, `${base}/v/${v3.art.version}#k=${key}`);
  assert.strictEqual(v3old.text, null);
  ok('version 3, published after the replace, does not open with the old key');

  // --- Secret scanning ----------------------------------------------------------------------
  const AWS = 'AKIA' + 'Q'.repeat(16);
  const leaky = `# Deploy\n\nexport AWS_ACCESS_KEY_ID=${AWS}\n`;
  await page.goto(base + '/');
  await page.waitForSelector('.cm-content');
  await typeInto(page, leaky);
  await page.check('#public');
  const publishes = () => A.requests.filter((u) => u.includes('/api/v1/publish')).length;
  const before = publishes();
  message = '';
  page.once('dialog', (d) => { message = d.message(); d.dismiss(); });
  await page.click('#publish');
  await page.waitForTimeout(500);
  assert(message.includes('looks like it contains a secret'), message);
  assert.strictEqual(await page.$eval('#warnings', (w) => w.textContent.includes('line 3: AWS access key ID')), true);
  assert(!(await page.$eval('#warnings', (w, s) => w.textContent.includes(s), AWS)));
  assert.strictEqual(publishes(), before);
  assert.strictEqual(await page.$('#share-link'), null);
  ok('a public pin with a secret: warned with line and kind (not the secret); dismissing publishes nothing');

  // The same text as a private pin is not scanned.
  let asked = false;
  const onDialog = (d) => { asked = true; d.accept(); };
  page.on('dialog', onDialog);
  await page.uncheck('#public');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 30000 });
  assert(!asked);
  page.off('dialog', onDialog);
  ok('a private pin with the same text publishes without a warning');

  // New version of a public pin: scanned at review, asked once.
  const pubShare = await publish(page, { text: 'nothing to see\n', pub: true });
  const pubPin = new URL(pubShare).pathname.split('/')[2];
  await page.goto(`${base}/#new-version=${pubPin}`);
  await page.waitForFunction(() => document.querySelector('#publish').textContent === 'Review changes');
  await typeInto(page, leaky);
  let dialogs = 0;
  page.once('dialog', (d) => { dialogs++; d.dismiss(); });
  await page.click('#publish');
  await page.waitForTimeout(500);
  assert.strictEqual(dialogs, 1);
  assert(await page.$eval('#diff', (d) => d.hidden), 'diff shown after dismissing');
  ok('a new version of a public pin is scanned; dismissing stops before review');
  const onAccept = (d) => { dialogs++; d.accept(); };
  page.on('dialog', onAccept);
  await page.click('#publish');
  await page.waitForFunction(() => document.querySelector('#publish').textContent === 'Publish version 2');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 30000 });
  page.off('dialog', onAccept);
  assert.strictEqual(dialogs, 2, `asked ${dialogs - 1} times after the dismissal`);
  ok('accepting once reviews and publishes version 2, without asking again');

  // --- An old bare key file imports on a new device ---------------------------------------------
  const C = await newUser(browser);
  await C.page.goto(base + '/me');
  await C.page.setInputFiles('#seed-import', { name: 'kunai-key.txt', mimeType: 'text/plain', buffer: Buffer.from(seedText.replace('kunai-seed-v1:', '') + '\n') });
  await C.page.waitForFunction(() => /Found \d+ pin/.test(document.querySelector('#key-status').textContent), null, { timeout: 30000 });
  const found = await C.page.textContent('#key-status');
  assert(/Found [1-9]\d* pin/.test(found), found);
  await C.page.goto(`${base}/p/${pin}`);
  await C.page.waitForSelector('#share-links');
  assert.strictEqual(await C.page.$eval('#share-latest', (s) => s.textContent), newShare);
  ok('a bare base64url key file (pre-prefix format) imports; that device sees the current share link');

  // Nothing secret left the author's browser in any request, URL or body:
  // not the seed (raw, base64url or as text), not a pin signing key, not a
  // content key. Keys are derived here the way kunai-core does (HKDF-SHA256,
  // no salt). Link keys are left out: a share link the author opens carries
  // one by design.
  const crypto = require('crypto');
  const seedRaw = Buffer.from(seedText.replace('kunai-seed-v1:', ''), 'base64url');
  const hk = (info) => Buffer.from(crypto.hkdfSync('sha256', seedRaw, Buffer.alloc(0), info, 32));
  const secrets = [seedRaw, Buffer.from(seedText), Buffer.from(seedRaw.toString('base64url'))];
  for (let i = 0; i < 6; i++) {
    secrets.push(hk(`kunai/v1/pin/${i}`));
    for (let e = 0; e < 3; e++) secrets.push(hk(`kunai/v1/enc/${i}/${e}`));
  }
  for (const k of secrets.slice(3)) secrets.push(Buffer.from(k.toString('base64url')));
  assert(A.bodies.length > 50 && A.bodies.some((b) => b.length > 1000), 'author requests were recorded');
  for (const s of secrets) assert(!A.bodies.some((b) => b.includes(s)), 'a request from the author carried a seed or key');
  ok(`no seed, pin key or content key in any of the author's ${A.bodies.length} requests (URLs and bodies)`);
  // The check can see a key: the derivation matches the link key in the share link.
  assert.strictEqual(hk('kunai/v1/link/0/0').toString('base64url'), key);

  for (const u of [A, B, C]) assert.deepStrictEqual(u.errors, []);
  ok('no unexpected console errors');
  await browser.close();
  console.log(`m6 browser: ${checks} checks passed`);
})().catch((e) => { console.error(e); process.exit(1); });
