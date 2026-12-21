// Milestone 5 in a real browser (headless Chromium): the editor, the pin
// page, the verified panel, versions with diff, and "your pins".
// Usage: node m5-web.cjs <base-url>   (base must use "localhost")
const { chromium } = require('playwright');
const assert = require('assert');

const base = process.argv[2];
let checks = 0;
const ok = (msg) => { checks++; console.log('ok  ', msg); };

// Errors the test causes on purpose: injected 503s, tampered blocks,
// pin-index probing (404) and a wrong key (403).
const EXPECTED = /status of (503|404|403)|NotAllowedError/;

async function newUser(browser) {
  const ctx = await browser.newContext();
  await ctx.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: base });
  const errors = [];
  const csp = [];
  ctx.on('page', (p) => watch(p));
  function watch(p) {
    p.on('console', (m) => { if (m.type() === 'error' && !EXPECTED.test(m.text())) errors.push(m.text()); });
    p.on('pageerror', (e) => errors.push(String(e)));
  }
  await ctx.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (e) => console.error(`CSP violation: ${e.violatedDirective} ${e.sourceFile}:${e.lineNumber}`));
  });
  const page = await ctx.newPage();
  return { ctx, page, errors, csp };
}

// One .cm-line per document line (exact for short documents, which
// CodeMirror does not virtualize).
const editorText = (page) => page.evaluate(() => [...document.querySelector('#editor-mount').shadowRoot.querySelectorAll('.cm-line')].map((l) => l.textContent).join('\n'));

async function typeInto(page, text) {
  await page.click('.cm-content');
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.press('Delete');
  await page.keyboard.insertText(text);
}

async function paste(page, text) {
  await page.evaluate((t) => {
    const c = document.querySelector('#editor-mount').shadowRoot.querySelector('.cm-content');
    c.focus();
    const dt = new DataTransfer();
    dt.setData('text/plain', t);
    c.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
  }, text);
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
  await page.waitForFunction(() => ['verified', 'failed'].includes(document.querySelector('#verified').dataset.state), null, { timeout: 20000 });
  return page.$eval('#verified', (d) => ({ state: d.dataset.state, status: d.querySelector('#verified-status').textContent }));
}

(async () => {
  const browser = await chromium.launch();
  const A = await newUser(browser);
  const page = A.page;

  // --- Editor ---------------------------------------------------------------------------
  await page.goto(base + '/');
  await page.waitForSelector('.cm-content');
  assert.strictEqual(await page.evaluate(() => document.activeElement.id), 'editor-mount');
  assert(await page.evaluate(() => document.querySelector('#editor-mount').shadowRoot.activeElement?.classList.contains('cm-content')));
  ok('the editor is focused on load');
  const styled = await page.evaluate(() => {
    const r = document.querySelector('#editor-mount').shadowRoot;
    return { sheets: r.adoptedStyleSheets.length, display: getComputedStyle(r.querySelector('.cm-editor')).display, textarea: document.querySelector('#text').hidden };
  });
  assert(styled.sheets > 0 && styled.display === 'flex' && styled.textarea, JSON.stringify(styled));
  ok('CodeMirror is styled (constructable style sheets, no CSP violation) and replaces the textarea');
  await paste(page, 'fn main() {\n    let x = 1;\n}\n');
  assert.strictEqual(await page.inputValue('#lang'), 'rust');
  ok('pasting sets the language guess (rust)');
  await page.selectOption('#lang', 'python');
  await paste(page, '# heading\n\nprose\n');
  assert.strictEqual(await page.inputValue('#lang'), 'python');
  ok('a language the user chose is not overridden by later pastes');
  await page.goto(base + '/');
  await page.waitForSelector('.cm-content');
  await page.click('.cm-content');
  await page.keyboard.insertText('{"typed": true}');
  assert.strictEqual(await page.inputValue('#lang'), 'json');
  ok('typing also updates the guess until the user picks a language');

  // --- Publish: link shown and copied before the upload is confirmed; retried on failure -------
  let fails = 2;
  await page.route('**/api/v1/publish', (r) => (fails-- > 0 ? r.fulfill({ status: 503, contentType: 'application/json', body: '{"error":"busy","message":"busy"}' }) : r.continue()));
  await page.goto(base + '/');
  await page.waitForSelector('.cm-content');
  const md1 = '# First pin\n\nHello **world**.\n\n```rust\nfn main() {}\n```\n';
  await typeInto(page, md1);
  await page.fill('#title', 'First');
  await page.check('#public');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="unpublished"]', { timeout: 10000 });
  const shown = await page.textContent('#share-link');
  assert.strictEqual(await page.evaluate(() => navigator.clipboard.readText()), shown);
  assert.strictEqual((await page.request.get(shown, { headers: { Accept: 'text/plain' } })).status(), 404, 'not live yet');
  ok('the link is shown and copied before the upload succeeds, and marked not live');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 15000 });
  assert.strictEqual(await page.textContent('#share-link'), shown, 'same link after retries');
  assert.match(await page.textContent('#sealed'), /Sealed\. Version 1, .*fingerprint \S+/);
  assert.strictEqual(await (await page.request.get(shown, { headers: { Accept: 'text/plain' } })).text(), md1);
  ok('after two failed uploads it retries, then shows "Sealed" with time and fingerprint');
  await page.unroute('**/api/v1/publish');
  const pin1 = new URL(shown).pathname.split('/')[2];

  // A publish that keeps failing ends as "Not published", with a retry of the same pin.
  await page.route('**/api/v1/publish', (r) => r.fulfill({ status: 503, contentType: 'application/json', body: '{"error":"busy","message":"server busy"}' }));
  await page.goto(base + '/');
  await page.waitForSelector('.cm-content');
  await typeInto(page, 'second pin, private\n');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="failed"]', { timeout: 20000 });
  const failedLink = await page.textContent('#share-link');
  await page.unroute('**/api/v1/publish');
  await page.click('#retry');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 15000 });
  assert.strictEqual(await page.textContent('#share-link'), failedLink);
  assert.strictEqual(await (await page.request.get(failedLink, { headers: { Accept: 'text/plain' } })).text(), 'second pin, private\n');
  ok('a publish that fails for good is never shown as live; "Retry upload" publishes the same link');
  assert(await page.$('#passkey-prompt'), 'passkey prompt on the second pin');
  ok('the passkey prompt is offered on the second pin');
  await page.click('#passkey-prompt-dismiss');
  assert.strictEqual(await page.$('#passkey-prompt'), null);

  // --- Pin page: rendered, verified in the browser ---------------------------------------------
  await page.goto(`${base}/p/${pin1}`);
  assert.strictEqual(await page.textContent('#rendered h1'), 'First pin');
  assert(await page.$('#rendered span[class^="hl-"]'), 'code highlighted');
  let v = await verified(page);
  assert.strictEqual(v.state, 'verified', v.status);
  ok(`the pin page renders Markdown and code, and verifies in the browser ("${v.status}")`);
  await page.click('#verified summary');
  await page.click('#show-verified');
  assert.strictEqual(await page.textContent('#verified-text'), md1);
  assert(await page.$eval('#rendered', (e) => e.hidden));
  ok('"Show the verified text" shows exactly the bytes the browser checked');

  // Tampering: the server serves different content bytes. The panel must fail.
  const info = await (await page.request.get(`${base}/api/v1/pins/${pin1}`)).json();
  const contentCid = info.versions[0].content_cid;
  await page.route(`**/api/v1/blocks/${contentCid}`, async (r) => {
    const res = await r.fetch();
    const body = Buffer.from(await res.body());
    body[body.length - 2] ^= 1;
    r.fulfill({ response: res, body });
  });
  await page.goto(`${base}/p/${pin1}`);
  v = await verified(page);
  assert.strictEqual(v.state, 'failed', v.status);
  assert(await page.$eval('#verified', (d) => d.open));
  ok(`tampered content bytes fail verification ("${v.status}")`);
  await page.unroute(`**/api/v1/blocks/${contentCid}`);
  // A server that describes a different version than the one that verifies.
  await page.route(`**/p/${pin1}`, async (r) => {
    const res = await r.fetch();
    const html = (await res.text()).replace(/data-n="1"/, 'data-n="7"');
    r.fulfill({ response: res, body: html });
  });
  await page.goto(`${base}/p/${pin1}`);
  v = await verified(page);
  assert.strictEqual(v.state, 'failed', v.status);
  ok('a page that misdescribes the version fails verification');
  await page.unroute(`**/p/${pin1}`);

  // --- New version, with a diff, offered to the owner only ------------------------------------
  await page.goto(`${base}/p/${pin1}`);
  await page.waitForSelector('#new-version-link');
  await page.click('#new-version-link');
  await page.waitForFunction(() => document.querySelector('#publish').textContent === 'Review changes');
  assert.strictEqual(await editorText(page), md1);
  assert.strictEqual(await page.inputValue('#title'), 'First');
  assert.strictEqual(await page.inputValue('#lang'), 'markdown');
  assert(await page.$eval('#public', (e) => e.checked && e.disabled));
  ok('"New version" opens the editor with the current text, title and language');
  const md2 = md1.replace('Hello **world**.', 'Hello **everyone**.') + '\nA new line.\n';
  await typeInto(page, md2);
  await page.click('#publish');
  await page.waitForSelector('#diff .diff');
  const diff = await page.$$eval('#diff .diff div', (ds) => ds.map((d) => [d.className, d.textContent]));
  assert(diff.some(([c, t]) => c === 'del' && t.includes('Hello **world**.')), JSON.stringify(diff));
  assert(diff.some(([c, t]) => c === 'add' && t.includes('Hello **everyone**.')));
  assert(diff.some(([c, t]) => c === 'add' && t.includes('A new line.')));
  assert.strictEqual(await page.textContent('#publish'), 'Publish version 2');
  assert.strictEqual(await (await page.request.get(`${base}/p/${pin1}`, { headers: { Accept: 'text/plain' } })).text(), md1, 'nothing published yet');
  ok('a diff is shown before publishing, and nothing is published until confirmed');
  await page.keyboard.insertText('Edited after review.');
  await page.keyboard.press('Enter');
  await page.waitForFunction(() => document.querySelector('#publish').textContent === 'Review changes');
  ok('editing after the review asks for a new review');
  await page.click('#publish');
  await page.waitForSelector('#diff .diff');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 20000 });
  assert.match(await page.textContent('#sealed'), /Version 2/);
  const v2text = await (await page.request.get(`${base}/p/${pin1}`, { headers: { Accept: 'text/plain' } })).text();
  assert.strictEqual(v2text, md2 + 'Edited after review.\n');
  ok('version 2 is published; the latest link follows it');
  assert.strictEqual(await page.$('#passkey-prompt'), null, 'prompt shown once only, already dismissed');
  ok('the passkey prompt is not shown again once dismissed');

  await page.goto(`${base}/p/${pin1}/v/1`);
  assert.match(await page.textContent('#newer'), /latest \(version 2\)/);
  assert.strictEqual(await page.getAttribute('#newer a', 'href'), `/p/${pin1}`);
  v = await verified(page);
  assert.strictEqual(v.state, 'verified', v.status);
  await page.goto(`${base}/p/${pin1}`);
  assert.strictEqual(await page.$('#newer'), null);
  assert.deepStrictEqual(await page.$$eval('#history li', (ls) => ls.map((l) => l.dataset.n)), ['2', '1']);
  ok('version 1 says a newer version exists and links to it; history lists both');

  // --- Private pins ---------------------------------------------------------------------
  const secret = '# Launch plan\n\nShip on **Tuesday**.\n';
  const share = await publish(page, { text: secret, title: 'Plan' });
  assert(share.includes('?k='));
  const pin3 = new URL(share).pathname.split('/')[2];
  const key = new URL(share).searchParams.get('k');
  const browserLink = await page.getAttribute('#sealed a[href*="#k="]', 'href');
  assert(browserLink.endsWith(`#k=${key}`));
  // The owner, with no key in the URL, reads it with their own key.
  await page.goto(`${base}/p/${pin3}`);
  await page.waitForSelector('#rendered[data-source="browser"] h1');
  assert.strictEqual(await page.textContent('#pin-title'), 'Plan');
  assert(await page.$('#new-version-link'));
  ok('the owner reads their private pin without a key in the link (decrypted in the browser)');

  // Someone else, with the #k= link: decrypted and rendered in the browser,
  // and no request carries the key.
  const B = await newUser(browser);
  const seen = [];
  B.page.on('request', (r) => seen.push(r.url() + ' ' + (r.postData() || '')));
  await B.page.goto(browserLink);
  await B.page.waitForSelector('#rendered[data-source="browser"] h1');
  assert.strictEqual(await B.page.textContent('#rendered h1'), 'Launch plan');
  assert.strictEqual(await B.page.textContent('#rendered strong'), 'Tuesday');
  v = await verified(B.page);
  assert.strictEqual(v.state, 'verified', v.status);
  assert(!seen.some((u) => u.includes(key)), 'a request carried the key');
  assert(seen.some((u) => u.includes('kunai_render_wasm_bg.wasm')), 'renderer loaded on demand');
  ok('a #k= link is verified, decrypted and rendered in the browser; no request carries the key');
  assert.strictEqual(await B.page.$eval('#owner-actions', (e) => e.children.length), 0);
  assert.strictEqual(await B.page.getAttribute('#raw-link', 'href'), `/p/${pin3}/v/1/raw#k=${key}`);
  ok('no owner actions for a reader; links on the page carry the #k= key');
  const bSeed = await B.page.evaluate(async () => (await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js'))).getSeed());
  assert.strictEqual(bSeed, undefined);
  ok('viewing pins does not create a key on the reader\'s device');
  // The ?k= link: rendered by the server, still verified in the browser.
  await B.page.goto(share);
  assert.strictEqual(await B.page.textContent('#rendered h1'), 'Launch plan');
  assert.strictEqual(await B.page.getAttribute('#rendered', 'data-source'), null, 'server-rendered');
  v = await verified(B.page);
  assert.strictEqual(v.state, 'verified', v.status);
  assert.strictEqual(await B.page.getAttribute('#permalink', 'href'), `/v/${await B.page.getAttribute('#pin', 'data-version')}?k=${key}`);
  ok('a ?k= link is rendered by the server and verified in the browser; links carry ?k=');
  // A wrong #k= key.
  const s2 = [];
  B.page.on('request', (r) => s2.push(r.url()));
  await B.page.goto(`${base}/p/${pin3}#k=${'A'.repeat(43)}`);
  await B.page.waitForFunction(() => /does not open/.test(document.querySelector('#content').textContent));
  ok('a wrong #k= key says so');
  // Without any key, a reader sees nothing.
  await B.page.goto(`${base}/p/${pin3}`);
  v = await verified(B.page);
  assert.strictEqual(v.state, 'verified', v.status);
  assert(!(await B.page.textContent('body')).includes('Launch plan'));
  ok('without the key a reader sees no content, but can still verify the signatures');

  // --- Your pins ------------------------------------------------------------------------
  await page.goto(base + '/me');
  await page.waitForSelector('#pins table');
  const rows = await page.$$eval('#pins tr[data-pin]', (rs) => rs.map((r) => [r.dataset.pin, r.querySelector('td').textContent, r.children[1].textContent]));
  assert.strictEqual(rows.length, 3, JSON.stringify(rows));
  assert.deepStrictEqual(rows.find((r) => r[0] === pin1).slice(1), ['First', 'public']);
  assert.deepStrictEqual(rows.find((r) => r[0] === pin3).slice(1), ['Plan', 'private']);
  assert.match(await page.textContent('#ownership'), /this device only/);
  ok('"Your pins" lists every pin from this device with title and visibility');
  await page.waitForSelector('#plan table');
  const plan = await page.textContent('#plan');
  assert.match(plan, /Plan\s*free/, plan);
  assert.match(plan, /Linked pins\s*0/, plan);
  assert.match(plan, /Largest file\s*25 MiB/, plan);
  ok('"Your pins" shows the account\'s plan and usage, from a request signed in the browser');

  // --- Passkey prompt on the first new version, for someone with one pin ----------------------
  const C = await newUser(browser);
  const cLink = await publish(C.page, { text: 'one pin only\n', pub: true });
  assert.strictEqual(await C.page.$('#passkey-prompt'), null, 'no prompt on the first pin');
  const cPin = new URL(cLink).pathname.split('/')[2];
  await C.page.goto(`${base}/#new-version=${cPin}`);
  await C.page.waitForFunction(() => document.querySelector('#publish').textContent === 'Review changes');
  await typeInto(C.page, 'one pin, two versions\n');
  await C.page.click('#publish');
  await C.page.waitForSelector('#diff .diff');
  await C.page.click('#publish');
  await C.page.waitForSelector('#share-link[data-status="live"]', { timeout: 20000 });
  assert(await C.page.$('#passkey-prompt'), 'prompt on the first new version');
  ok('no passkey prompt on the first pin; offered on the first new version');

  // --- Removing a version from the pin page ------------------------------------------------
  page.once('dialog', (d) => d.accept());
  await page.goto(`${base}/p/${pin1}/v/1`);
  await page.waitForSelector('#unpin-version');
  await Promise.all([page.waitForNavigation(), page.click('#unpin-version')]);
  assert.strictEqual(new URL(page.url()).pathname, `/p/${pin1}`, 'taken to the latest version');
  assert.strictEqual((await page.request.get(`${base}/p/${pin1}/v/1/raw`)).status(), 410);
  assert.match(await page.textContent('#history li[data-n="1"]'), /removed by its author/);
  v = await verified(page);
  assert.strictEqual(v.state, 'verified', v.status);
  ok('"Remove this version" removes it; the history shows it as removed and still verifies');

  for (const [name, u] of [['A', A], ['B', B], ['C', C]]) assert.deepStrictEqual(u.errors, [], `console errors for ${name}`);
  ok('no console errors and no CSP violations on any page');
  await browser.close();
  console.log(`milestone 5 browser checks passed (${checks})`);
})().catch((e) => { console.error(e); process.exit(1); });
