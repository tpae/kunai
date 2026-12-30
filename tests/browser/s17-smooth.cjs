// How every page loads, as a person sees it: what is shown and taken away
// again, what moves, and what is built twice. The processor is slowed four
// times. What each word below means is in docs/smoothness.md, and whether the
// content can be read as early as before is s17-times.cjs.
//
// Usage: node s17-smooth.cjs <base-url> [measure|worker|screens <dir>]
//   measure                 only take the numbers, fail on none of them
//   worker                  take the times that s17-times.cjs asks for
//   screens <dir>           pictures of each page, and of the outlines that stand in for it
//   KUNAI_SMOOTH_OUT=<file> write them there, as JSON
//   KUNAI_SMOOTH_RUNS=<n>   look at each load n times (1)
//   KUNAI_SMOOTH_ONLY=<re>  only the loads whose name matches
const { base, person, go, ready, pin: pinText, newVersion, publish, cliFor, folder, run, assert, fs, path, execFileSync } = require('./lib.cjs');
const { record } = require('./recorder.cjs');

const MEASURE = process.argv[3] === 'measure';
const RUNS = Number(process.env.KUNAI_SMOOTH_RUNS || 1);
const ONLY = new RegExp(process.env.KUNAI_SMOOTH_ONLY || '');
const SLOWER = 4;
const WINDOWS = { wide: { width: 1440, height: 900 }, phone: { width: 390, height: 844 } };
/// The three durations of the style sheet; the longest, with a frame to spare.
const LONGEST = 220;

const TEXT = '# Field notes\n\nThe river was high this morning, and the ferry did not run.\n\n- two herons\n- one otter\n\nWe walked back over the hill.\n';
const FILES = { 'README.md': '# Tools\n\nSmall scripts for the boat.\n', 'plan.md': '# Plan\n\nGo.\n', 'src/main.rs': 'fn main() {\n    println!("hi");\n}\n', 'src/lib.rs': 'pub fn a() {}\n', 'data/log.csv': 'day,cm\n1,40\n2,43\n', 'notes.txt': 'rope\n' };

/// Everything the pages of the table show: `{name: {to, readable, who}}`.
async function fixtures(me) {
  const { page } = me;
  for (const n of ['Packing list.md', 'Reading list.md', 'Recipes.md']) await pinText(page, n, `# ${n}\n\nThings.\n`, { share: false });
  const text = await pinText(page, 'Field notes.md', TEXT, { share: false });
  await newVersion(page, text.pin, `${TEXT}\nThe otter came back.\n`);
  await newVersion(page, text.pin, `${TEXT}\nThe otter came back twice.\n`);
  const k = await cliFor(page);
  const own = JSON.parse(k('--json', 'publish', folder('boat', FILES)));
  const dir = folder('ferry', FILES);
  const env = { ...k.env, PATH: `${process.env.GIT_REMOTE_KUNAI_DIR}:${process.env.PATH}`, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' };
  const git = (...a) => execFileSync('git', ['-c', 'user.name=Ann', '-c', 'user.email=ann@example.org', ...a], { cwd: dir, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env });
  git('init', '-q', '-b', 'main');
  for (const n of [1, 2, 3, 4]) {
    fs.writeFileSync(path.join(dir, 'notes.txt'), `rope ${n}\n`);
    git('add', '-A');
    git('commit', '-qm', `Knot ${n}`);
  }
  git('tag', 'v1.0');
  git('branch', 'winter');
  const url = k('new').trim().split(/\s+/).find((w) => w.startsWith('kunai'));
  git('remote', 'add', 'origin', url);
  git('push', '-q', '--all', 'origin');
  git('push', '-q', '--tags', 'origin');
  const repo = url.match(/k51[a-z0-9]+/)[0];
  const theirs = publish('-', '# A letter\n\nThe harbour is quiet in winter, and the boats are up on the slip.\n');
  // What a person who uses it has: a name, a favorite, a saved link.
  await go(page, '/me');
  await page.click('#edit-profile');
  await page.fill('#profile-name', 'Ada Moor');
  await page.click('#save-profile');
  await page.waitForFunction(() => document.querySelector('#me-name').textContent === 'Ada Moor');
  await go(page, new URL(theirs.link).pathname);
  await page.click('#save-link');
  await page.fill('#save-name', 'The letter');
  await page.click('#save-it');
  await page.waitForSelector('#save-link[aria-pressed="true"]');
  await go(page, '/pins');
  await page.click('#pinlist li:has-text("Reading list") .star');
  await page.waitForSelector('#page-favorites li');
  // Each once, so that what is learned on a first visit is in the list, and the list up.
  for (const to of [text.own, `/p/${own.pin}`, `/p/${repo}`, '/pins', '/me', '/']) { await go(page, to); await page.waitForTimeout(600); }
  const link = new URL(theirs.link).pathname;
  return {
    home: { to: '/', readable: '#text' },
    text: { to: text.own, readable: '#rendered', own: true },
    folder: { to: `/p/${own.pin}`, readable: '#listing .name', own: true },
    repository: { to: `/p/${repo}`, readable: '#listing .name', own: true },
    pins: { to: '/pins', readable: '#pinlist .name' },
    account: { to: '/me', readable: '#ways-title' },
    'link, stranger': { to: link, readable: '#rendered', stranger: true },
    'link, with a key': { to: link, readable: '#rendered' },
    "somebody else's pin": { to: theirs.own, readable: '#private-pin h1', private: true },
  };
}

/// Refresh a page that was open, and say what was seen.
async function load(who, at, { window, theme, cold, light }) {
  const p = await who.ctx.newPage();
  const cdp = await who.ctx.newCDPSession(p);
  await p.setViewportSize(WINDOWS[window]);
  await p.emulateMedia({ colorScheme: theme });
  await go(p, at.to);
  await p.waitForTimeout(150);
  if (cold) await cdp.send('Network.clearBrowserCache');
  await p.addInitScript(record, { readable: at.readable, light: !!light });
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: SLOWER });
  await p.reload();
  await ready(p);
  if (light) await p.waitForFunction(() => window.readableAt(), null, { timeout: 5000 }).catch(() => {});
  else await p.waitForFunction(() => performance.now() > 2000);
  const seen = await p.evaluate((l) => (l ? window.readableAt() : window.seenSoFar()), !!light);
  await p.close();
  return seen;
}

/// What the rules say about one load, as a list of what broke them.
function faults(at, s) {
  const bad = [];
  if (!at.stranger && s.signedOut) bad.push(`${s.signedOut} frames show the signed-out state`);
  if (!at.private && s.private) bad.push(`${s.private} frames show the "private" page`);
  // The shape of an own pin's page gives way to that page, once.
  const flips = s.flips.filter((f) => !(at.private && /^(\S*#view|#view |#share-link|button#share-link|button#details-toggle|#details|aside#details|nav\.mnav|\S*\.owned)/.test(f)));
  if (flips.length) bad.push(`shown and taken away: ${flips.slice(0, 6).join('; ')}`);
  if (s.churn.length) bad.push(`put in and taken out: ${s.churn.slice(0, 6).join('; ')}`);
  const twice = Object.entries(s.lists).filter(([, n]) => n > 1);
  if (twice.length) bad.push(`built more than once: ${twice.map(([l, n]) => `${l} ${n} times`).join('; ')}`);
  if (s.shift > 0 || s.moved.length) bad.push(`layout shift ${s.shift.toFixed(4)}: ${[...new Set(s.shifts.flatMap((x) => x.of))].join(', ')} ${s.moved.slice(0, 4).join('; ')}`);
  for (const a of s.animations) {
    if (a.props.some((p) => !['opacity', 'transform'].includes(p))) bad.push(`${a.of} animates ${a.props}`);
    if (a.ms !== 'endless' && a.ms > LONGEST) bad.push(`${a.of} lasts ${a.ms} ms`);
  }
  if (s.readable === null) bad.push('the content was never there to be read');
  return bad;
}

run('s17-smooth', async (browser, ok) => {
  const me = await person(browser, { signedIn: true, bodies: false });
  // As somebody has it who looks at details: on a wide window the rail is open.
  await me.page.evaluate(() => localStorage.setItem('kunai-rail', 'open'));
  const pages = await fixtures(me);
  const stranger = await person(browser, { bodies: false });
  if (process.argv[3] === 'worker') {
    // One JSON line in, one out: a load, and when it could be read.
    console.log(JSON.stringify({ pages: Object.keys(pages) }));
    for await (const line of require('node:readline').createInterface({ input: process.stdin })) {
      const o = JSON.parse(line);
      console.log(JSON.stringify(await load(pages[o.page].stranger ? stranger : me, pages[o.page], { ...o, light: true })));
    }
    me.clean();
    stranger.clean();
    return;
  }
  if (process.argv[3] === 'screens') {
    const dir = process.argv[4];
    fs.mkdirSync(dir, { recursive: true });
    for (const [window, viewport] of Object.entries(WINDOWS)) for (const theme of ['dark', 'light']) {
      for (const [name, at] of Object.entries(pages)) {
        const p = await (at.stranger ? stranger : me).ctx.newPage();
        const cdp = await p.context().newCDPSession(p);
        await p.emulateMedia({ colorScheme: theme });
        await cdp.send('Emulation.setDeviceMetricsOverride', { ...viewport, deviceScaleFactor: 2, mobile: false });
        const file = path.join(dir, `${name.replace(/[^a-z]+/g, '-')}-${window}${theme === 'light' ? '-light' : ''}`);
        const shot = async (to) => fs.writeFileSync(to, Buffer.from((await cdp.send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
        if (theme === 'dark' && !at.stranger && name !== 'home' && name !== 'link, with a key') {
          await p.route('**/kunai_wasm_bg.wasm', async (r) => { await new Promise((k) => setTimeout(k, 1500)); await r.continue(); });
          await p.goto(`${base}${at.to}`, { waitUntil: 'commit' });
          await p.waitForTimeout(900);
          await shot(`${file}-outline.png`);
          await p.unrouteAll({ behavior: 'ignoreErrors' });
        }
        await go(p, at.to);
        await p.waitForTimeout(700);
        await shot(`${file}.png`);
        await p.close();
      }
    }
    return;
  }
  const rows = [];
  const broken = [];
  for (const [name, at] of Object.entries(pages)) {
    // The four looks of a page at once, each in a tab of its own; the cache is one for all.
    for (const cold of [false, true]) await Promise.all(Object.keys(WINDOWS).flatMap((window) => ['dark', 'light'].map(async (theme) => {
      const what = `${name} | ${window} | ${theme} | ${cold ? 'cold' : 'warm'}`;
      if (!ONLY.test(what)) return;
      const all = [];
      for (let i = 0; i < RUNS; i++) all.push(await load(at.stranger ? stranger : me, at, { window, theme, cold }));
      const worst = all.reduce((a, b) => (faults(at, b).length > faults(at, a).length || b.changes > a.changes ? b : a));
      const row = { page: name, window, theme, cache: cold ? 'cold' : 'warm', looks: worst.looks, changes: worst.changes,
        shift: Number(Math.max(...all.map((s) => s.shift)).toFixed(4)), signedOut: worst.signedOut, private: worst.private, flips: worst.flips, churn: worst.churn, lists: worst.lists, came: worst.came, went: worst.went, shifts: worst.shifts, moved: worst.moved, animations: worst.animations };
      rows.push(row);
      const bad = [...new Set(all.flatMap((s) => faults(at, s)))];
      console.log(`${what}: ${row.looks} looks, ${row.changes} changes, shift ${row.shift}${bad.length ? `\n     ${bad.join('\n     ')}` : ''}`);
      for (const b of bad) broken.push(`${what}: ${b}`);
    })));
    if (!MEASURE && rows.some((r) => r.page === name) && !broken.some((b) => b.startsWith(`${name} |`))) ok(`${name}: nothing flickers, moves or is built twice`);
  }
  if (process.env.KUNAI_SMOOTH_OUT) fs.writeFileSync(process.env.KUNAI_SMOOTH_OUT, `${JSON.stringify(rows)}\n`);
  if (MEASURE) return;
  me.clean();
  stranger.clean();
  assert.deepStrictEqual(broken, [], 'what a person sees while a page loads');
});
