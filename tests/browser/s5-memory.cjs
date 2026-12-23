// What uploading a folder costs in memory: the same for one of 24 MiB as for
// one of 96 MiB, near the free plan's limit, or the page is holding the
// folder. Usage: node s5-memory.cjs <base-url>
const { base, go, folder, run, assert, fs, os, path } = require('./lib.cjs');
const { chromium } = require('playwright');
const { spawn } = require('child_process');
const crypto = require('crypto');

/// How many MB a page grows while it uploads a folder. A debugger attached
/// to a page keeps up to 100 MB of what the page sends, so this runs in a
/// browser of its own with none attached.
async function memory(dir) {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'kunai-chrome-'));
  const chrome = spawn(chromium.executablePath(), ['--headless', '--no-sandbox', '--disable-background-networking', '--disable-component-update', '--remote-debugging-port=0', `--user-data-dir=${profile}`, 'about:blank'], { stdio: 'ignore', env: { ...process.env, LC_ALL: 'C.UTF-8' } });
  const nap = (ms) => new Promise((r) => setTimeout(r, ms));
  try {
    const port = path.join(profile, 'DevToolsActivePort');
    for (let i = 0; i < 100 && !fs.existsSync(port); i++) await nap(100);
    const at = `http://127.0.0.1:${fs.readFileSync(port, 'utf8').split('\n')[0]}`;
    const one = await chromium.connectOverCDP(at);
    const page = await one.contexts()[0].newPage();
    await go(page, '/');
    await page.setInputFiles('#dir', dir);
    await page.waitForSelector('#folder .picks');
    await page.evaluate(() => setTimeout(() => document.querySelector('#publish').click(), 1500));
    await one.close(); // lets go; the browser and its page go on
    // The largest page process of this browser, as the system sees it.
    const rss = () => Math.max(0, ...fs.readdirSync('/proc').filter((x) => /^\d+$/.test(x)).map((x) => {
      try {
        const line = fs.readFileSync(`/proc/${x}/cmdline`, 'latin1');
        if (!line.includes('--type=renderer') || !line.includes(profile)) return 0;
        return Number(/VmRSS:\s+(\d+)/.exec(fs.readFileSync(`/proc/${x}/status`, 'latin1'))[1]) / 1024;
      } catch { return 0; }
    }));
    await nap(1000);
    const idle = rss();
    assert(idle > 20, `the page's process was not found (${idle})`);
    let peak = 0;
    for (let i = 0; i < SECONDS * 10; i++) { peak = Math.max(peak, rss()); await nap(100); }
    const two = await chromium.connectOverCDP(at);
    const done = two.contexts()[0].pages().find((x) => x.url().startsWith(base));
    await done.waitForSelector('.landing', { timeout: 30000 });
    await two.close();
    return peak - idle;
  } finally {
    chrome.kill();
    await new Promise((r) => { if (chrome.exitCode !== null || chrome.signalCode) r(); else chrome.once('exit', r); });
    // Its helper processes go a little later, and still write until then.
    const left = () => fs.readdirSync('/proc').some((x) => { try { return /^\d+$/.test(x) && fs.readFileSync(`/proc/${x}/cmdline`, 'latin1').includes(profile); } catch { return false; } });
    for (let i = 0; i < 100 && left(); i++) await nap(100);
    fs.rmSync(profile, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
  }
}

const SECONDS = 25; // long enough for the larger one on this machine; checked at the end

run('s5-memory', async (_, ok) => {
  const files = (n) => Object.fromEntries([...Array(n).keys()].map((i) => [`large/${i}.bin`, crypto.randomBytes(12 * 1024 * 1024 - 70_000)]));
  const [two, eight] = [folder('two', files(2)), folder('eight', files(8))];
  const [small, large] = await Promise.all([memory(two), memory(eight)]);
  assert(large - small < 40, `uploading 24 MiB took ${small.toFixed(0)} MB, 96 MiB took ${large.toFixed(0)} MB`);
  ok(`memory does not follow the size of the folder: the page grew by ${small.toFixed(0)} MB for 24 MiB and ${large.toFixed(0)} MB for 96 MiB`);
  for (const d of [two, eight]) fs.rmSync(d, { recursive: true, force: true });
});
