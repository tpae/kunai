// The app in a browser that has nothing of it yet (scripts/bench/net.py).
//   node panel.cjs <base-url> <key file> <share link> <runs>
// One line of JSON for each measurement of each run.
const { chromium } = require('playwright');
const fs = require('fs');

const [base, key, link, runs] = [process.argv[2], fs.readFileSync(process.argv[3], 'utf8'), process.argv[4], Number(process.argv[5])];
const say = (what, v) => console.log(JSON.stringify({ what, ...v }));

async function person(browser) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await ctx.newPage();
  const cdp = await ctx.newCDPSession(page);
  await cdp.send('Network.enable');
  const got = new Map();
  cdp.on('Network.requestWillBeSent', (e) => { got.set(e.requestId, { path: new URL(e.request.url).pathname, bytes: 0 }); });
  cdp.on('Network.loadingFinished', (e) => { const g = got.get(e.requestId); if (g) g.bytes = e.encodedDataLength; });
  return { ctx, page, count: (re) => { const l = [...got.values()].filter((g) => re.test(g.path)); return { requests: l.length, bytes: l.reduce((n, g) => n + g.bytes, 0) }; } };
}
const usable = () => document.querySelectorAll('#pinlist li:not(.wait)').length >= 10 || document.querySelectorAll('#mine-list li:not(.wait)').length >= 10;

(async () => {
  for (let i = 0; i < runs; i++) {
    const b = await chromium.launch();
    // From the key file to rows in the list, with nothing kept.
    let p = await person(b);
    await p.page.goto(`${base}/signin`);
    await p.page.waitForSelector('html[data-ready]');
    await p.page.evaluate(() => {
      document.querySelector('#seed-import').addEventListener('change', () => sessionStorage.setItem('t0', String(performance.timeOrigin + performance.now())), { capture: true });
    });
    await p.page.setInputFiles('#seed-import', { name: 'k.txt', mimeType: 'text/plain', buffer: Buffer.from(key) });
    await p.page.waitForURL(`${base}/pins`);
    await p.page.waitForFunction(usable, null, { polling: 'raf' });
    const ms = await p.page.evaluate(() => performance.timeOrigin + performance.now() - Number(sessionStorage.getItem('t0')));
    await p.page.waitForLoadState('networkidle');
    say('sign in to rows', { ms: Math.round(ms), ...p.count(/^\/(api|ipfs)\//) });
    // The panel again, in the same browser.
    await p.page.goto(`${base}/pins`);
    await p.page.waitForFunction(usable, null, { polling: 'raf' });
    say('panel again', { ms: Math.round(await p.page.evaluate(() => performance.now())) });
    await p.ctx.close();
    // A shared link, as a stranger opens it: until the first paint with its text.
    p = await person(b);
    const at = [];
    await p.page.addInitScript(() => {
      const look = () => {
        if (document.body && document.body.innerText.includes('A note to read')) requestAnimationFrame(() => { window.shown = performance.now(); });
        else requestAnimationFrame(look);
      };
      look();
    });
    p.page.on('request', () => at.push(Date.now()));
    await p.page.goto(link, { waitUntil: 'commit' });
    await p.page.waitForFunction(() => window.shown);
    const now = p.count(/./);
    const shown = Math.round(await p.page.evaluate(() => window.shown));
    await p.page.waitForLoadState('networkidle');
    say('shared link', { one: true, ms: shown, ...now, in_all: p.count(/./) });
    // The empty editor, until one can type.
    await p.page.goto('about:blank');
    await p.ctx.close();
    p = await person(b);
    await p.page.goto(base);
    await p.page.waitForSelector('html[data-ready]');
    const ready = Math.round(await p.page.evaluate(() => performance.now()));
    await p.page.waitForLoadState('networkidle');
    say('start page ready', { one: true, ms: ready, ...p.count(/./) });
    await b.close();
  }
})().catch((e) => { console.error(e); process.exit(2); });
