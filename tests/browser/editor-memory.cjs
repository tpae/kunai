// What the editor costs in memory before there is any pin; and that a page which only informs does
// not load the module that seals and opens pins.
// Usage: node editor-memory.cjs <base-url>
const { base, person, go, run, assert } = require('./lib.cjs');
const fs = require('fs');

/// MB of memory only the page's own process holds, and all it maps.
async function cost(browser, url) {
  const c = await browser.newContext();
  const page = await c.newPage();
  await page.goto(url);
  await page.waitForTimeout(2500);
  const cdp = await browser.newBrowserCDPSession();
  const { processInfo } = await cdp.send('SystemInfo.getProcessInfo');
  const all = processInfo.filter((p) => p.type === 'renderer').map(({ id }) => {
    const t = fs.readFileSync(`/proc/${id}/smaps_rollup`, 'utf8');
    const mb = (k) => +new RegExp(`^${k}:\\s+(\\d+)`, 'm').exec(t)[1] / 1024;
    return { own: mb('Private_Dirty') + mb('Private_Clean'), all: mb('Rss') };
  }).sort((a, b) => b.own - a.own)[0];
  await c.close();
  return all;
}

run('editor-memory', async (browser, ok) => {
  const { page, clean } = await person(browser);
  const asked = [];
  page.on('request', (r) => asked.push(new URL(r.url()).pathname));
  for (const at of ['/about', '/plans', '/pins']) await go(page, at);
  assert(!asked.some((p) => p.endsWith('.wasm')), `without a key: ${asked.filter((p) => p.endsWith('.wasm'))}`);
  ok('a visitor without a key reads the pages that inform without loading any WebAssembly');
  await go(page, '/');
  assert(asked.some((p) => p.endsWith('/kunai_wasm_bg.wasm')), 'the editor loads the module');
  await clean();
  await page.context().close();

  if (process.platform !== 'linux') return;
  const { own, all } = await cost(browser, `${base}/`);
  assert(own < 60, `the editor holds ${own.toFixed(0)} MB of its own`);
  ok(`the editor before any pin: ${own.toFixed(0)} MB of its own, ${all.toFixed(0)} MB with the browser's code, which its pages share`);
});
