// Repositories in a real browser (headless Chromium): the repository
// browser one directory at a time, file views, the verified panel checking
// the path from the signed root, a server that lies about a listing, and a
// private repository opened only in the browser with its #k= link.
// Usage: node m7-repo.cjs <base-url>   (base must use "localhost";
// KUNAI_CLI and KUNAI_CONFIG_DIR as set by scripts/browser-test.sh)
const { chromium } = require('playwright');
const assert = require('assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync } = require('child_process');

const base = process.argv[2];
let checks = 0;
const ok = (msg) => { checks++; console.log('ok  ', msg); };
const EXPECTED = /status of (404|403)/;

function cli(...args) {
  return execFileSync(process.env.KUNAI_CLI, ['--instance', base, '--json', ...args], { encoding: 'utf8' });
}

function makeRepo() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'kunai-repo-'));
  const w = (p, d) => { fs.mkdirSync(path.dirname(path.join(dir, p)), { recursive: true }); fs.writeFileSync(path.join(dir, p), d); };
  w('README.md', '# Demo repo\n\nHello from a *repository*.\n');
  w('src/main.rs', 'fn main() {\n    println!("hi");\n}\n');
  w('src/deep/notes.txt', 'deep notes\n');
  w('docs/a b.md', '# Spaced name\n');
  w('data/small.bin', Buffer.from([0, 1, 2, 3, 255]));
  const big = Buffer.alloc(2 * 1024 * 1024 + 99);
  for (let i = 0; i < big.length; i++) big[i] = (i * 2654435761) >>> 24;
  w('data/big.bin', big);
  fs.symlinkSync('README.md', path.join(dir, 'link'));
  return { dir, big };
}

async function newUser(browser) {
  const ctx = await browser.newContext({ acceptDownloads: true });
  const errors = [];
  ctx.on('page', (p) => {
    p.on('console', (m) => { if (m.type() === 'error' && !EXPECTED.test(m.text())) errors.push(m.text()); });
    p.on('pageerror', (e) => errors.push(String(e)));
  });
  await ctx.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (e) => console.error(`CSP violation: ${e.violatedDirective} ${e.sourceFile}:${e.lineNumber}`));
  });
  const page = await ctx.newPage();
  return { ctx, page, errors };
}

const verified = async (page) => {
  await page.waitForSelector('#verified[data-state]', { timeout: 30000 });
  const state = await page.getAttribute('#verified', 'data-state');
  const text = await page.textContent('#verified-status');
  return { state, text };
};

(async () => {
  const { dir, big } = makeRepo();
  const pub = JSON.parse(cli('publish', dir, '--public', '--title', 'Demo repo'));
  const priv = JSON.parse(cli('publish', dir));
  const pin = pub.pin;
  const browser = await chromium.launch();
  const u = await newUser(browser);
  const { page } = u;

  // The root of a public repository: a server-rendered listing that the
  // browser checks entry by entry against the verified root.
  await page.goto(`${base}/p/${pin}`);
  let v = await verified(page);
  assert.equal(v.state, 'verified', v.text);
  await page.waitForSelector('#verified-path-step', { state: 'attached', timeout: 30000 });
  assert.match(await page.textContent('#verified-path-step'), /Path \/: 1 directory checked/);
  const rows = await page.$$eval('#listing tbody tr', (trs) => trs.map((t) => t.dataset.name));
  assert.deepEqual(rows, ['README.md', 'data', 'docs', 'link', 'src']);
  assert.match(await page.textContent('#verified-steps'), /gives the signed commit/);
  ok('repository root: listing verified against the signed root and commit');

  // One directory at a time, down to a file.
  await page.click('#listing a.dir >> text=src/');
  await page.waitForURL(`${base}/p/${pin}/files/src`);
  await page.waitForSelector('#verified-path-step', { state: 'attached', timeout: 30000 });
  assert.match(await page.textContent('#verified-path-step'), /Path \/src: 2 directories checked/);
  assert.match(await page.textContent('#crumbs'), /root \/ src/);
  await page.click('#listing a >> text=main.rs');
  await page.waitForSelector('#verified-file-step', { state: 'attached', timeout: 30000 });
  assert.match(await page.textContent('#rendered'), /println!\("hi"\)/);
  assert.match(await page.textContent('#verified-file-step'), /git blob ID checked/);
  ok('directory then file: path and file bytes verified in the browser');

  // Names that need escaping, binary files, symlinks.
  await page.goto(`${base}/p/${pin}/files/docs/a%20b.md`);
  await page.waitForSelector('#verified-file-step', { state: 'attached', timeout: 30000 });
  assert.match(await page.textContent('#rendered'), /Spaced name/);
  await page.goto(`${base}/p/${pin}/files/data/big.bin`);
  await page.waitForSelector('#binary');
  v = await verified(page);
  assert.equal(v.state, 'verified', v.text);
  assert.equal(await page.getAttribute('#download', 'href'), `/p/${pin}/raw/data/big.bin`);
  const resp = await page.request.get(`${base}/p/${pin}/raw/data/big.bin`);
  assert.equal(resp.headers()['content-type'], 'application/octet-stream');
  assert.match(resp.headers()['content-disposition'], /^attachment/);
  assert.equal((await resp.body()).length, big.length);
  await page.goto(`${base}/p/${pin}/files/link`);
  assert.match(await page.textContent('#symlink'), /README\.md/);
  ok('escaped names, binary download as an attachment, symlinks');

  // A server that drops a file from a listing is caught.
  await page.route(`${base}/p/${pin}/files/src`, async (route) => {
    const r = await route.fetch();
    const body = (await r.text()).replace(/<tr data-kind="file" data-name="main.rs">.*?<\/tr>/s, '');
    await route.fulfill({ response: r, body });
  });
  await page.goto(`${base}/p/${pin}/files/src`);
  v = await verified(page);
  assert.equal(v.state, 'failed');
  assert.match(v.text, /different entries/);
  await page.unroute(`${base}/p/${pin}/files/src`);
  ok('a listing that differs from the verified directory fails verification');

  // A private repository: only the browser reads it, with the #k= key.
  const plink = priv.browser_link;
  assert.ok(plink.includes('#k='));
  const key = plink.split('#k=')[1];
  await page.goto(plink);
  v = await verified(page);
  assert.equal(v.state, 'verified', v.text);
  await page.waitForSelector('#listing[data-source="browser"]');
  const prows = await page.$$eval('#listing tbody tr', (trs) => trs.map((t) => t.dataset.name));
  assert.deepEqual(prows, ['README.md', 'data', 'docs', 'link', 'src']);
  const served = await (await page.request.get(`${base}/p/${priv.pin}`, { headers: { accept: 'text/html' } })).text();
  assert.ok(!served.includes('README') && !served.includes('main.rs'), 'the server page holds no names');
  await page.click('#listing a.dir >> text=src/');
  await page.waitForURL(new RegExp(`/p/${priv.pin}/files/src#k=`));
  await page.waitForSelector('#listing[data-source="browser"]');
  await page.click('#listing a >> text=main.rs');
  await page.waitForSelector('#rendered[data-source="browser"]');
  assert.match(await page.textContent('#rendered'), /println!\("hi"\)/);
  await page.goto(`${base}/p/${priv.pin}/files/data/big.bin#k=${key}`);
  await page.waitForSelector('#download');
  const [dl] = await Promise.all([page.waitForEvent('download'), page.click('#download')]);
  assert.equal(dl.suggestedFilename(), 'big.bin');
  assert.ok(Buffer.compare(fs.readFileSync(await dl.path()), big) === 0, 'downloaded bytes match');
  assert.equal(await page.$('#raw-link'), null, 'no server raw link for a private repository');
  ok('private repository: listing, text and binary download decrypted in the browser');

  // Without the key, nothing is shown, and the server will not read it.
  const other = await newUser(browser);
  await other.page.goto(`${base}/p/${priv.pin}/files/src`);
  await verified(other.page);
  assert.ok(await other.page.$('#locked'));
  assert.match(await other.page.textContent('#verified-steps'), /private: its #k= link opens it/);
  const raw = await other.page.request.get(`${base}/p/${priv.pin}/raw/src/main.rs?k=${key}`);
  assert.equal(raw.status(), 403);
  ok('private repository without its key: locked; the server refuses even with ?k=');

  assert.deepEqual(u.errors, [], u.errors.join('\n'));
  assert.deepEqual(other.errors, [], other.errors.join('\n'));
  ok('no console errors or CSP violations');
  await browser.close();
  fs.rmSync(dir, { recursive: true, force: true });
  console.log(`repo browser: ${checks} checks passed`);
})().catch((e) => { console.error(e); process.exit(1); });
