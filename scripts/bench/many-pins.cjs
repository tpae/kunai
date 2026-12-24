// What an account with many pins costs, in a browser and in the CLI.
// scripts/many-pins.sh starts this; the numbers go to stdout as JSON lines
// and the exit status says whether every target was met.
//   node many-pins.cjs <base-url> <port behind it> <number of pins>
const { chromium } = require('playwright');
const net = require('net');
const { spawn } = require('child_process');
const fs = require('fs');

const [base, behind, count] = [process.argv[2], Number(process.argv[3]), Number(process.argv[4])];
const CLI = process.env.KUNAI_CLI;
const MANY = process.env.KUNAI_MANY;
const RUNS = 5;
const LAST = String(count - 1).padStart(5, '0'); // in the name of one pin only

// Everything goes through here, so that the CLI's bytes can be counted:
// commands are signed for the instance's address, so it has to be the same.
const wire = { up: 0, down: 0 };
const proxy = net.createServer({ noDelay: true }, (a) => {
  const b = net.connect({ port: behind, host: '127.0.0.1', noDelay: true });
  a.on('data', (d) => { wire.up += d.length; }); b.on('data', (d) => { wire.down += d.length; });
  a.pipe(b); b.pipe(a);
  a.on('error', () => b.destroy()); b.on('error', () => a.destroy());
});
const run = (cmd, args, extra = {}) => new Promise((done, fail) => {
  const from = { ...wire }; const t = process.hrtime.bigint();
  const p = spawn(cmd, args, { env: { ...process.env, KUNAI_CONFIG_DIR: `${process.env.WORK}/cli`, ...extra }, stdio: ['ignore', 'pipe', 'inherit'] });
  let out = '';
  p.stdout.on('data', (d) => { out += d; });
  p.on('close', (code) => (code ? fail(new Error(`${cmd} ${args.join(' ')}: ${code}`)) : done({ out, ms: Number(process.hrtime.bigint() - t) / 1e6, up: wire.up - from.up, down: wire.down - from.down })));
});
const cli = (...a) => run(CLI, ['--instance', base, ...a]);
const mid = (l) => [...l].sort((x, y) => x - y)[Math.floor(l.length / 2)];
const r1 = (x) => Math.round(x * 10) / 10;

let missed = 0;
/// One line. With a target, a number at or above it is a miss.
function say(what, value, unit, target, note) {
  const met = target === undefined ? undefined : value < target;
  if (met === false) missed++;
  console.log(JSON.stringify({ what, value: r1(value), unit, ...(target === undefined ? {} : { target, met }), ...(note ? { note } : {}) }));
}

const usable = (min) => document.querySelectorAll('#pinlist li:not(.wait)').length >= min || document.querySelectorAll('#mine-list li:not(.wait)').length >= min;

async function person(browser) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await ctx.newPage();
  const cdp = await ctx.newCDPSession(page);
  await cdp.send('Network.enable');
  const got = new Map(); const sent = [];
  cdp.on('Network.requestWillBeSent', (e) => { got.set(e.requestId, { path: new URL(e.request.url).pathname, bytes: 0 }); });
  cdp.on('Network.loadingFinished', (e) => { const g = got.get(e.requestId); if (g) g.bytes = e.encodedDataLength; });
  page.on('request', (r) => { if (r.method() === 'POST') sent.push({ path: new URL(r.url()).pathname, bytes: (r.postDataBuffer() || []).length }); });
  return { ctx, page, cdp, sent, api: () => { const l = [...got.values()].filter((g) => /^\/(api|ipfs)\//.test(g.path)); return { requests: l.length, bytes: l.reduce((n, g) => n + g.bytes, 0) }; } };
}

/// Sign in with the key file: from the moment the file is chosen to rows in
/// the list, in a browser that has nothing of kunai but its page.
async function signIn(browser, seed) {
  const p = await person(browser);
  await p.page.goto(`${base}/signin`);
  await p.page.waitForSelector('html[data-ready]');
  await p.page.evaluate(() => {
    // Kept over the navigation to /pins.
    document.querySelector('#seed-import').addEventListener('change', () => sessionStorage.setItem('t0', String(performance.timeOrigin + performance.now())), { capture: true });
  });
  await p.page.setInputFiles('#seed-import', { name: 'k.txt', mimeType: 'text/plain', buffer: Buffer.from(seed) });
  await p.page.waitForURL(`${base}/pins`);
  await p.page.waitForFunction(usable, 10, { polling: 'raf' });
  const ms = await p.page.evaluate(() => performance.timeOrigin + performance.now() - Number(sessionStorage.getItem('t0')));
  return { ...p, ms };
}

/// The page's process as the system sees it, after a collection of garbage.
async function memory(browser, p) {
  await p.cdp.send('HeapProfiler.enable');
  await p.cdp.send('HeapProfiler.collectGarbage');
  const heap = await p.cdp.send('Runtime.getHeapUsage');
  const b = await browser.newBrowserCDPSession();
  const { processInfo } = await b.send('SystemInfo.getProcessInfo');
  const rss = Math.max(...processInfo.filter((x) => x.type === 'renderer').map((x) => Number(require('child_process').execFileSync('ps', ['-o', 'rss=', '-p', String(x.id)], { encoding: 'utf8' })) / 1024));
  return { rss, heap: heap.usedSize / 1048576, nodes: await p.page.evaluate(() => document.querySelectorAll('*').length) };
}

async function inBrowser(label, seed) {
  // --- Sign-in, each time in a new browser profile
  const first = []; let bytes; let last;
  for (let i = 0; i < RUNS; i++) {
    const b = await chromium.launch();
    const p = await signIn(b, seed);
    await p.page.waitForLoadState('networkidle');
    first.push(p.ms); bytes = p.api();
    last = { b, p };
    if (i < RUNS - 1) await b.close();
  }
  say(`${label}: browser, sign-in to a usable panel, fetching the account pin included`, mid(first), 'ms', 1000, `${r1(Math.min(...first))} to ${r1(Math.max(...first))}`);
  say(`${label}: browser, downloaded to open the panel`, bytes.bytes / 1000, 'kB', undefined, `${bytes.requests} requests for records and blocks`);
  const { b, p } = last;
  const { page } = p;
  say(`${label}: browser, memory of the page, first rows shown`, (await memory(b, p)).rss, 'MB');

  // --- Coming back
  const again = [];
  for (let i = 0; i < RUNS; i++) {
    await page.goto(`${base}/pins`);
    await page.waitForFunction(usable, 10, { polling: 'raf' });
    again.push(await page.evaluate(() => performance.now()));
    await page.waitForLoadState('networkidle');
  }
  say(`${label}: browser, opening /pins again, from navigation to rows`, mid(again), 'ms', undefined, `${r1(Math.min(...again))} to ${r1(Math.max(...again))}`);

  // --- Search
  const from = p.api();
  const load = await page.evaluate(async () => {
    const q = document.querySelector('#pq');
    const t = performance.now();
    q.focus();
    while (q.dataset.ready !== 'true') await new Promise((r) => setTimeout(r, 1));
    return performance.now() - t;
  });
  await page.waitForTimeout(300);
  const to = p.api();
  say(`${label}: browser, reading the rest of the list when search is opened`, load, 'ms', undefined, `${to.requests - from.requests} requests, ${r1((to.bytes - from.bytes) / 1000)} kB`);
  const find = await page.evaluate(async () => {
    const q = document.querySelector('#pq');
    const times = [];
    for (const w of ['t', 'ti', 'tid', 'tides', 'tides 0', 'tides 09', 'nothing-like-it', '00999', 'garden orbit', '']) {
      const t = performance.now();
      q.value = w;
      q.dispatchEvent(new Event('input'));
      document.body.getBoundingClientRect(); // the layout is part of it
      times.push(performance.now() - t);
    }
    return times;
  });
  say(`${label}: browser, one search over all names, drawn`, mid(find), 'ms', undefined, `slowest of ${find.length}: ${r1(Math.max(...find))}`);
  const hit = await page.evaluate((w) => { const q = document.querySelector('#pq'); q.value = w; q.dispatchEvent(new Event('input')); return [...document.querySelectorAll('#pinlist .name')].map((x) => x.textContent); }, LAST);
  if (hit.length !== 1 || !hit[0].includes(LAST)) throw new Error(`the search found ${hit}`);
  const m = await memory(b, p);
  say(`${label}: browser, memory of the page, all pins read and searched`, m.rss, 'MB', undefined, `JavaScript heap ${r1(m.heap)} MB, ${m.nodes} elements`);

  // --- One pin more
  await page.goto(base);
  await page.waitForSelector('html[data-ready]');
  await page.waitForLoadState('networkidle');
  p.sent.length = 0;
  await page.fill('#text', '# One more\n');
  const t = Date.now();
  await page.click('#publish');
  await page.waitForSelector('.landing');
  const out = Date.now() - t;
  await page.waitForFunction(() => document.querySelector('#to-mine .count').textContent !== '');
  await page.evaluate(async () => { const m = await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'book.js')); await m.sync(true); });
  const own = p.sent.findIndex((x) => x.path === '/api/v1/publish');
  const all = p.sent.reduce((n, x) => n + x.bytes, 0);
  say(`${label}: browser, uploaded when one pin is added`, all / 1000, 'kB', 100, `the list alone ${r1((all - p.sent.slice(0, own + 1).reduce((n, x) => n + x.bytes, 0)) / 1000)} kB; the pin was out after ${out} ms`);
  await b.close();
}

async function inCli(label) {
  const list = []; let r;
  for (let i = 0; i < RUNS; i++) { r = await cli('pins'); list.push(r.ms); }
  const n = r.out.trim().split('\n').length;
  if (n < count) throw new Error(`${n} pins are listed`);
  say(`${label}: CLI, kunai pins, all of them`, mid(list), 'ms', undefined, `downloads ${r1(r.down / 1000)} kB`);
  const search = [];
  for (let i = 0; i < RUNS; i++) { r = await cli('pins', '--search', LAST); search.push(r.ms); }
  if (r.out.trim().split('\n').length !== 1) throw new Error(r.out);
  say(`${label}: CLI, kunai pins --search`, mid(search), 'ms');
  fs.writeFileSync(`${process.env.WORK}/one.md`, '# One more, from the CLI\n');
  r = await cli('publish', `${process.env.WORK}/one.md`);
  say(`${label}: CLI, uploaded when one pin is added`, r.up / 1000, 'kB', 100, `HTTP headers included; ${Math.round(r.ms)} ms, ${r1(r.down / 1000)} kB down`);
}

(async () => {
  await new Promise((done) => proxy.listen(Number(new URL(base).port), '127.0.0.1', done));
  const b = await chromium.launch();
  const none = await person(b);
  await none.page.goto(`${base}/pins`);
  await none.page.waitForLoadState('networkidle');
  say('browser, memory of the page without a key or pins', (await memory(b, none)).rss, 'MB');
  await b.close();
  const made = await run(MANY, [base, '0', String(count)]);
  say(`${count} pins published by script`, made.ms / 1000, 's');
  const found = await cli('pins', '--rebuild');
  if (found.out.trim().split('\n').length !== count) throw new Error('the rebuild did not find every pin');
  say('CLI, the list found again from the seed (kunai pins --rebuild)', found.ms / 1000, 's', undefined, `${r1(found.down / 1e6)} MB down, ${r1(found.up / 1e6)} MB up`);
  const seed = fs.readFileSync(`${process.env.WORK}/cli/seed`, 'utf8');
  await inBrowser('pins made in order', seed);
  await inCli('pins made in order');
  // The newest changes in as many different files as there can be: the
  // worst case for a list in small files.
  await run(MANY, [base, 'touch', String(count), '200']);
  await inBrowser('200 old pins changed since', seed);
  await inCli('200 old pins changed since');
  proxy.close();
  console.log(JSON.stringify({ targets: missed ? `${missed} missed` : 'all met' }));
  process.exit(missed ? 1 : 0);
})().catch((e) => { console.error(e); process.exit(2); });
