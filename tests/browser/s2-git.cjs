// Iteration 2, session 2, in a real browser (headless Chromium) and real git:
//  1. a pin published in the browser can be cloned with git and pushed to
//     with the browser's own key (exported as text);
//  2. the browser shows the pushed version, verified;
//  3. a version published in the browser afterwards arrives with git pull.
// Usage: node s2-git.cjs <base-url>   (base must use "localhost";
//        GIT_REMOTE_KUNAI_DIR holds the git-remote-kunai binary)
const { chromium } = require('playwright');
const assert = require('assert');
const { execFileSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const base = process.argv[2];
let checks = 0;
const ok = (msg) => { checks++; console.log('ok  ', msg); };

async function typeInto(page, text) {
  await page.evaluate(() => document.querySelector('#editor-mount').shadowRoot.querySelector('.cm-content').focus());
  await page.keyboard.press('Control+A');
  await page.keyboard.press('Delete');
  await page.keyboard.insertText(text);
}

const mod = (page) => page.evaluateHandle(() => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js')));

(async () => {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'kunai-s2-'));
  const env = (extra) => ({
    PATH: `${process.env.GIT_REMOTE_KUNAI_DIR}:${process.env.PATH}`,
    HOME: work,
    GIT_CONFIG_NOSYSTEM: '1',
    GIT_CONFIG_GLOBAL: '/dev/null',
    KUNAI_CONFIG_DIR: path.join(work, 'kunai'),
    GIT_AUTHOR_NAME: 'A U Thor', GIT_AUTHOR_EMAIL: 'author@example.test',
    GIT_COMMITTER_NAME: 'C O Mitter', GIT_COMMITTER_EMAIL: 'committer@example.test',
    ...extra,
  });
  const git = (cwd, args, extra = {}) => execFileSync('git', args, { cwd, env: env(extra), encoding: 'utf8' }).trim();

  const browser = await chromium.launch();
  const page = await (await browser.newContext()).newPage();
  page.on('pageerror', (e) => { throw e; });

  // --- A pin made in the browser ------------------------------------------------------------
  await page.goto(base + '/');
  await page.waitForSelector('.cm-content');
  await typeInto(page, '# From the browser\n\nfirst\n');
  await page.check('#public');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 30000 });
  const pin = (await page.textContent('#share-link')).split('/p/')[1];
  const seed = await (await mod(page)).evaluate((m) => m.exportSeed());
  const url = `kunai://${base.replace(/^http:\/\//, '')}/${pin}`;

  git(work, ['clone', '-q', url, 'r']);
  const r = path.join(work, 'r');
  const files = fs.readdirSync(r).filter((n) => n !== '.git');
  assert.deepStrictEqual(files, ['pin.md']);
  assert.strictEqual(fs.readFileSync(path.join(r, 'pin.md'), 'utf8'), '# From the browser\n\nfirst\n');
  git(r, ['fsck', '--full', '--strict']);
  ok('a pin published in the browser clones with git: one file, pin.md');

  // --- Push with the browser's key --------------------------------------------------------
  fs.writeFileSync(path.join(r, 'pin.md'), '# From the browser\n\npushed with git\n');
  git(r, ['commit', '-q', '-am', 'Edit with git\n\nA body line.']);
  const pushed = git(r, ['rev-parse', 'HEAD']);
  let refused = false;
  try { git(r, ['push', '-q', 'origin', 'main']); } catch { refused = true; }
  assert(refused, 'a push without the key is refused');
  git(r, ['push', '-q', 'origin', 'main'], { KUNAI_SEED: seed });
  ok('the browser key, exported as text, pushes a commit to the pin');

  await page.goto(`${base}/p/${pin}`);
  await page.waitForFunction(() => ['verified', 'failed'].includes(document.querySelector('#verified')?.dataset.state), null, { timeout: 30000 });
  assert.strictEqual(await page.$eval('#verified', (d) => d.dataset.state), 'verified');
  assert(/pushed with git/.test(await page.textContent('main')), 'the page shows the pushed text');
  ok('the browser shows the pushed version, verified');

  // A second clone has the pushed commit's exact ID.
  git(work, ['clone', '-q', url, 'r2']);
  assert.strictEqual(git(path.join(work, 'r2'), ['rev-parse', 'HEAD']), pushed);
  ok('a fresh clone has the pushed commit ID');

  // --- A browser version arrives with git pull ---------------------------------------------
  const v = await (await mod(page)).evaluate((m, p) => m.publishVersion(p, '# From the browser\n\nthird, from the browser\n', 'markdown', 'Browser pin'), pin);
  assert(v);
  git(r, ['pull', '-q', '--ff-only']);
  assert.strictEqual(fs.readFileSync(path.join(r, 'pin.md'), 'utf8'), '# From the browser\n\nthird, from the browser\n');
  assert.strictEqual(git(r, ['rev-parse', 'HEAD~1']), pushed);
  ok('a version published in the browser arrives with git pull, on top of the pushed commit');

  await browser.close();
  fs.rmSync(work, { recursive: true, force: true });
  console.log(`s2-git: ${checks} checks passed`);
})().catch((e) => { console.error(e); process.exit(1); });
