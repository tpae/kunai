// What the browser tests of the app share: people with their own browser
// profile, a watch on everything the pages do that they must not, and the
// checks every screen has to pass. Not a test itself.
const { chromium } = require('playwright');
const { execFileSync } = require('child_process');
const assert = require('assert');
const fs = require('fs');
const os = require('os');
const path = require('path');

const base = process.argv[2];

// Lookups of unused pin indices answer 404; the tests cause the rest.
const EXPECTED = /status of (404|403|410|429|503)/;

const people = [];

/// Every token a test has seen, in any browser: as text and as its bytes.
const tokens = new Set();
const TOKEN = /\/s\/([A-Za-z0-9_-]{43})(?=[/?#\s"]|$)/g;
const learn = (s) => { for (const m of String(s).matchAll(TOKEN)) tokens.add(m[1]); };

/// Names of branches and tags, which no request may carry in any spelling.
const names = new Set();
const sealed = (...some) => some.forEach((n) => names.add(n));

/// Where the requests of a person carry a token or a name they must not.
function leaks(requests) {
  const bad = [];
  for (const n of names) {
    const b = Buffer.from(n);
    const forms = [n, encodeURIComponent(n), encodeURIComponent(encodeURIComponent(n)), b.toString('hex'), b.toString('base64').replace(/.{0,1}=*$/, '')];
    for (const r of requests) if (forms.some((f) => r.rest.includes(f))) bad.push(`the name ${n} in ${r.what}`);
  }
  for (const t of tokens) {
    const forms = [Buffer.from(t), Buffer.from(t, 'base64url')];
    for (const r of requests) if (forms.some((f) => r.rest.includes(f))) bad.push(`a token in ${r.what}`);
  }
  return bad;
}

/// A person: a browser profile of their own. `watch` collects what no page
/// may do: console errors, broken content policy, requests to other hosts,
/// and the token of a share link in any request but one to the link's own
/// address.
async function person(browser, { signedIn = false, theme = null, viewport = { width: 1440, height: 900 }, scale = 1, phone = false, expected = null, bodies = true, blocksAt = null } = {}) {
  const ctx = await browser.newContext({ viewport, deviceScaleFactor: scale, hasTouch: phone, acceptDownloads: true, colorScheme: 'dark' });
  await ctx.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: base });
  const bad = [];
  const me = { ctx, bad, requests: [], sent: [] };
  // A page that is left while it writes the account's list, and the next one
  // that writes it too: the later gets a 409, merges and publishes again. So
  // a refused publish is fine if a later one was taken, and no other 409 is.
  let refused = null;
  ctx.on('response', (r) => {
    if (r.request().method() !== 'POST' || new URL(r.url()).pathname !== '/api/v1/publish') return;
    if (r.status() === 409) refused = 'a refused publish that was not made again';
    else if (r.ok()) refused = null;
  });
  // Playwright does not see a body that is sent as a Blob, which is how a
  // folder goes up: each is handed over here before it is sent.
  if (bodies) {
    await ctx.exposeBinding('sentBlob', (_, url, b64) => {
      const b = Buffer.from(b64, 'base64');
      me.requests.push(b);
      me.sent.push({ what: `the body of ${url}`, rest: b });
    });
    await ctx.addInitScript(() => {
      const real = window.fetch;
      window.fetch = async (url, o) => {
        if (o && o.body instanceof Blob) {
          const text = await new Promise((done) => { const r = new FileReader(); r.onload = () => done(r.result); r.readAsDataURL(o.body); });
          await window.sentBlob(String(url), text.slice(text.indexOf(',') + 1));
        }
        return real(url, o);
      };
    });
  }
  ctx.on('request', (r) => {
    const u = r.url();
    me.requests.push(Buffer.concat([Buffer.from(`${u} `), r.postDataBuffer() || Buffer.alloc(0)]));
    if (/^(data|blob):/.test(u)) return;
    if (new URL(u).origin !== base && !(blocksAt && u.startsWith(`${blocksAt}/ipfs/`) && r.method() === 'GET')) bad.push(`request to another host: ${u}`);
    if (/[?&#]k=/.test(u)) bad.push(`a key in an address: ${u}`);
    const { pathname } = new URL(u);
    learn(pathname);
    const ref = r.headers().referer;
    if (ref) bad.push(`a referrer: ${ref}`);
    // What is left of a request to a link's own address must not repeat it.
    const own = pathname.match(/^\/s\/[^/]*/)?.[0];
    const rest = own ? u.replace(own, '') : u;
    me.sent.push({ what: `${r.method()} ${rest}`, rest: Buffer.concat([Buffer.from(`${rest} ${JSON.stringify(r.headers())} `), r.postDataBuffer() || Buffer.alloc(0)]) });
  });
  ctx.on('page', (p) => {
    p.on('console', (m) => { if (m.type() === 'error' && !(/status of 409/.test(m.text()) && m.location().url === `${base}/api/v1/publish`) && !EXPECTED.test(m.text()) && !(expected && expected.test(m.text()))) bad.push(m.text()); });
    p.on('pageerror', (e) => bad.push(String(e.stack || e)));
  });
  await ctx.addInitScript((t) => {
    document.addEventListener('securitypolicyviolation', (e) => console.error(`CSP violation: ${e.violatedDirective} ${e.blockedURI} ${e.sourceFile}:${e.lineNumber}`));
    try { if (t && !localStorage.getItem('kunai-theme')) localStorage.setItem('kunai-theme', t); } catch { /* about:blank */ }
  }, theme);
  const page = await ctx.newPage();
  people.push({ page, bad });
  page.setDefaultTimeout(15000);
  const auth = await passkeys(ctx, page);
  // The page may still be merging and publishing when a test has seen all it wants.
  const clean = async (what) => {
    for (let i = 0; refused && i < 50; i++) await new Promise((r) => setTimeout(r, 100));
    assert.deepStrictEqual([...bad, ...(refused ? [refused] : []), ...leaks(me.sent)], [], what || 'no console errors, broken policy, foreign requests or tokens in requests');
  };
  Object.assign(me, { page, auth, clean });
  if (signedIn) {
    await go(page, '/signin');
    await page.click('#passkey-new');
    await page.waitForFunction(() => /kept with your passkey/.test(document.querySelector('#key-status').textContent));
  }
  return me;
}

/// A virtual authenticator that can hold a kunai key.
async function passkeys(ctx, page) {
  const cdp = await ctx.newCDPSession(page);
  await cdp.send('WebAuthn.enable');
  const { authenticatorId } = await cdp.send('WebAuthn.addVirtualAuthenticator', {
    options: { protocol: 'ctap2', ctap2Version: 'ctap2_1', transport: 'internal', hasResidentKey: true, hasUserVerification: true, isUserVerified: true, automaticPresenceSimulation: true, hasPrf: true },
  });
  return { cdp, authenticatorId };
}

const ready = (page) => page.waitForSelector('html[data-ready]', { timeout: 30000 });

/// Open a page and wait until its scripts are done. A link that differs
/// only after the # is loaded anew, as from outside.
async function go(page, to) {
  const url = to.startsWith('http') ? to : base + to;
  if (page.url().split('#')[0] === url.split('#')[0]) await page.goto('about:blank');
  await page.goto(url);
  await ready(page);
}

/// Put a text in the page and press the one button, as a person would:
/// `{ pin, own, link }`. `share` false leaves the link out of the answer.
async function pin(page, name, text, { share = true, anyway = false } = {}) {
  await go(page, '/');
  await page.fill('#fname', name);
  await page.fill('#text', text);
  if (anyway) {
    await page.waitForSelector('#note[data-note="secret"]');
    await page.click('#anyway');
  } else await page.click('#publish');
  return landed(page, share);
}

/// The screen after the press: what was pinned, and its link.
async function landed(page, share = true, timeout = 15000) {
  await page.waitForSelector('.landing', { timeout });
  const id = await page.getAttribute('.landing', 'data-pin');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout });
  const link = await page.getAttribute('#share-link', 'href');
  learn(link);
  return { pin: id, own: `/p/${id}`, link: share ? link : null };
}

/// Make a link in the owner's panel, on a pin's page that is open. `ends`: 1h, 1d, 7d or never.
async function newLink(page, { whole = false, ends = '7d' } = {}, wait = true) {
  await sharing(page);
  if (whole && await page.locator('#link-what').count()) await page.click('#link-what button >> nth=0');
  await page.selectOption('#link-ends', ends === 'never' ? '' : ends);
  await page.click('#make-link');
  if (!wait) return null;
  await page.waitForSelector('#made-text');
  const link = await page.textContent('#made-text');
  learn(link);
  return link;
}

async function newVersion(page, pin, text) {
  await go(page, `/#new-version=${pin}`);
  await page.waitForSelector('html[data-change=""]', { state: 'attached' });
  await page.fill('#text', text);
  await page.click('#publish');
  await page.waitForURL(`**/p/${pin}`);
  await ready(page);
}

/// The page's verdict on the pin it shows.
async function verdict(page) {
  // An own pin that fails before anything can be shown stays a notice.
  await page.waitForFunction(() => document.querySelector('#private-pin[data-state="failed"]') || ['verified', 'failed'].includes(document.querySelector('#verified').dataset.state), null, { timeout: 30000 });
  const notice = page.locator('#private-pin');
  if (await notice.count()) return { state: 'failed', words: await notice.locator('h1').textContent(), problem: await notice.locator('p').first().textContent() };
  return page.$eval('#verified', (v) => ({ state: v.dataset.state, words: document.querySelector('#verified-status').textContent, problem: document.querySelector('#verify-problem').textContent }));
}

/// What was shut has left: it fades for 100 ms, and no longer.
const gone = (page, what) => page.waitForSelector(what, { state: 'hidden', timeout: 400 });

/// Open the owner's panel of share links, if it is not open already.
async function sharing(page) {
  if (!(await page.isVisible('#share'))) await page.click('#share-open');
}

/// Press a button that asks first, and then yes, which stands in its place.
async function sure(page, button) {
  await page.click(button);
  await page.click('.asks .yes');
}

/// Delete the pin whose page is open.
async function unpin(page) {
  await sure(page, '#unpin');
  await page.waitForURL('**/pins');
}

/// The CLI holding the key of a browser profile.
async function cliFor(page) {
  const seed = await page.evaluate(async () => {
    const k = await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js'));
    await k.ready;
    return k.K.seed_to_text(await k.getSeed());
  });
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kunai-cli-'));
  fs.writeFileSync(path.join(dir, 'seed'), `${seed}\n`, { mode: 0o600 });
  return cliIn(dir);
}

function cliIn(dir) {
  const env = { ...process.env, KUNAI_CONFIG_DIR: dir };
  const run = (...args) => execFileSync(process.env.KUNAI_CLI, ['--instance', base, ...args], { encoding: 'utf8', env, maxBuffer: 1 << 28 });
  run.env = env;
  return run;
}

/// The CLI with the key scripts/browser-test.sh gave it.
const cli = (args, input) => {
  const out = execFileSync(process.env.KUNAI_CLI, ['--json', '--instance', base, ...args], { input, encoding: 'utf8', maxBuffer: 1 << 28, stdio: ['pipe', 'pipe', 'ignore'] });
  learn(out);
  return out;
};
/// Publish with that key and make a link: `{ pin, own, link, ... }`.
const publish = (what, input, ...more) => {
  const p = JSON.parse(cli(['publish', '--share', '7d', '--allow-secrets', ...more, what], input));
  return { ...p, own: `/p/${p.pin}`, link: p.share.link };
};

/// A module of the page, to call what the page calls.
const kunai = (page) => page.evaluateHandle(() => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js')));
/// Whether the body of a publish is the account's own list of pins, which the
/// page saves in its own time after a pin has landed: `(body) => boolean`.
async function listOf(page) {
  const id = await (await kunai(page)).evaluate(async (k) => k.K.pin_id(await k.ensureSeed(), k.K.account_number(0)));
  let n = 0n;
  for (const c of id.slice(1)) n = n * 36n + BigInt(parseInt(c, 36));
  const key = Buffer.from(n.toString(16).padStart(80, '0').slice(-64), 'hex');
  return (body) => Boolean(body) && body.includes(key);
}
const text = async (url) => (await fetch(url, { headers: { accept: 'text/plain' } })).text();
const seen = (page, pin) => page.evaluate((p) => localStorage.getItem(`kunai-seen-seq:${p}`), pin);

/// Write files into a new folder: `{ 'a/b.txt': 'text' }`.
function folder(name, files) {
  const dir = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'kunai-folder-')), name);
  for (const [p, data] of Object.entries(files)) {
    const f = path.join(dir, p);
    fs.mkdirSync(path.dirname(f), { recursive: true });
    fs.writeFileSync(f, data);
  }
  return dir;
}

/// What every screen owes its reader: names on everything that can be
/// pressed, also in words where it is only an icon, text that stands out 4.5 to 1 (3 to 1 when large), and nothing
/// hanging over the side.
async function accessible(page, name) {
  const found = await page.evaluate(() => {
    const out = [];
    const shown = (e) => {
      if (!e.checkVisibility({ visibilityProperty: true, opacityProperty: true })) return false;
      const r = e.getBoundingClientRect();
      return r.width > 1 && r.height > 1;
    };
    const rgba = (s) => { const m = s.match(/[\d.]+/g).map(Number); return m.length < 4 ? [...m, 1] : m; };
    const lum = ([r, g, b]) => { const f = (c) => { c /= 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
    const behind = (e) => {
      for (let x = e; x; x = x.parentElement) { const c = rgba(getComputedStyle(x).backgroundColor); if (c[3] === 1) return c; }
      return [255, 255, 255, 1];
    };
    for (const e of document.querySelectorAll('a[href],button,summary,input,select,textarea,[role=button],[role=checkbox]')) {
      if (!shown(e)) continue;
      const label = e.getAttribute('aria-label') || (e.labels && [...e.labels].map((l) => l.textContent).join('')) || e.textContent.trim() || e.title || [...e.querySelectorAll('[aria-label]')].map((x) => x.getAttribute('aria-label')).join('');
      if (!label) out.push(`no name: ${e.outerHTML.slice(0, 120)}`);
      // An icon alone says what it does to a screen reader and under the pointer.
      if (e.matches('a,button,summary') && e.querySelector('svg') && !e.innerText.trim() && !(e.getAttribute('aria-label') && e.title)) out.push(`an icon without a label and a title: ${e.outerHTML.slice(0, 120)}`);
    }
    const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    const seen = new Set();
    for (let n = walk.nextNode(); n; n = walk.nextNode()) {
      const e = n.parentElement;
      if (!n.textContent.trim() || seen.has(e) || e.closest('svg,noscript,[aria-hidden=true]') || e.closest(':disabled') || !shown(e)) continue;
      seen.add(e);
      const s = getComputedStyle(e);
      const a = lum(rgba(s.color));
      const b = lum(behind(e));
      const ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
      const px = parseFloat(s.fontSize);
      const need = px >= 24 || (px >= 18.66 && Number(s.fontWeight) >= 700) ? 3 : 4.5;
      if (ratio < need) out.push(`contrast ${ratio.toFixed(2)}: ${s.color} "${n.textContent.trim().slice(0, 40)}" .${e.className}`);
    }
    if (document.documentElement.scrollWidth > innerWidth + 1) out.push(`the page is ${document.documentElement.scrollWidth} wide in a window of ${innerWidth}`);
    return out;
  });
  assert.deepStrictEqual(found, [], name);
}

/// What is on the clipboard. The app may only write there, so this asks from
/// a page of the same address without the app's policy.
async function clipboard(page) {
  const blank = await page.context().newPage();
  const at = `${base}/clipboard-of-the-test`;
  await blank.route(at, (r) => r.fulfill({ contentType: 'text/html', body: '' }));
  await blank.goto(at);
  const got = await blank.evaluate(() => navigator.clipboard.readText());
  await blank.close();
  await page.bringToFront();
  return got;
}

/// Run a test file's body with a browser, count its checks, and fail loudly.
function run(name, body) {
  let checks = 0;
  const ok = (msg) => { checks++; console.log('ok  ', msg); };
  (async () => {
    const browser = await chromium.launch({ env: { ...process.env, LC_ALL: 'C.UTF-8' } });
    await body(browser, ok);
    await browser.close();
    console.log(`${name}: ${checks} checks passed`);
  })().catch(async (e) => {
    console.error(String(e.stack || e).slice(0, 4000));
    // What each person had in front of them, to see why.
    for (const { page, bad } of people) {
      if (page.isClosed()) continue;
      console.error(`--- at ${page.url().split('#')[0]}`, bad);
      console.error((await page.evaluate(() => document.body.innerText).catch(() => '')).replace(/\s+/g, ' ').slice(0, 1200));
      if (process.env.KUNAI_FAILED) await page.screenshot({ path: process.env.KUNAI_FAILED }).catch(() => {});
    }
    process.exit(1);
  });
}

module.exports = { base, gone, sealed, person, passkeys, ready, go, pin, landed, newLink, newVersion, publish, learn, tokens, verdict, sharing, sure, unpin, cli, kunai, listOf, text, seen, cliFor, cliIn, folder, accessible, clipboard, run, assert, fs, os, path, execFileSync };
