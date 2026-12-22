// A folder from the browser: the same root tree as the CLI, private
// folders that open with the CLI and git, what is left out, limits before
// the upload, cancel, and a folder near the free plan's limit.
// Usage: node s5-folder.cjs <base-url>
const { base, person, go, ready, idOf, verdict, cli, cliFor, folder, run, assert, fs, os, path, execFileSync } = require('./lib.cjs');
const crypto = require('crypto');

const FILES = {
  'README.md': '# Demo\n', 'src/main.rs': 'fn main() {}\n', 'src/deep/er/x.txt': 'deep\n', 'a b/ü.txt': 'name\n', 'empty.txt': '',
  'big.bin': crypto.randomBytes(1_300_000), '.gitignore': 'build/\n*.log\n!keep.log\n', 'keep.log': 'kept\n', '.config/app.toml': 'x = 1\n',
};
const LEFT = { '.git/HEAD': 'ref: refs/heads/main\n', '.git/config': '[core]\n', 'node_modules/x/index.js': '1\n', 'build/out.o': 'o\n', 'debug.log': 'log\n', '.env': 'TOKEN=1\n', '.DS_Store': 'x' };

async function pick(page, dir) {
  await go(page, '/');
  await page.setInputFiles('#dir', dir);
  await page.waitForSelector('#folder .picks');
}
const count = async (page) => (await page.textContent('.folderbar .count')).trim();
async function pinIt(page) {
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]', { timeout: 60000 });
  return page.getAttribute('#share-link', 'href');
}

run('s5-folder', async (browser, ok) => {
  const u = await person(browser);
  const { page } = u;
  const dir = folder('demo', { ...FILES, ...LEFT });

  await pick(page, dir);
  assert.strictEqual(await count(page), `${Object.keys(FILES).length} files selected`);
  const left = await page.$$eval('#folder .picks li[data-skip]', (ls) => ls.map((l) => l.textContent));
  for (const n of ['.git', 'node_modules', 'build', 'debug.log', '.env', '.DS_Store']) assert(left.some((l) => l.includes(n)), `${n} not listed as left out: ${left}`);
  ok(`the chooser takes ${Object.keys(FILES).length} files and shows what is left out, and why`);
  await page.click('#public');
  const link = await pinIt(page);
  const root = async (l) => (await (await fetch(`${base}/api/v1/pins/${idOf(l)}`)).json()).versions[0].content_cid;
  // The CLI also pins what the chooser leaves out by name (.env, .DS_Store,
  // node_modules). Without those, nobody has to tick anything.
  const plain = folder('demo', { ...FILES, '.git/HEAD': LEFT['.git/HEAD'], 'build/out.o': 'o\n', 'debug.log': 'log\n' });
  const byCli = async (d) => root(JSON.parse(cli(['publish', d, '--public', '--title', 'demo', '--allow-secrets'])).latest);
  assert.strictEqual(await root(link), await byCli(plain));
  ok(`the browser and the CLI give the same folder the same root tree: ${await root(link)}`);
  await pick(page, dir);
  for (const n of ['.env', '.DS_Store', 'node_modules']) await page.locator('#folder li[data-skip]', { hasText: n }).locator('.tick').click();
  await page.click('#public');
  assert.strictEqual(await root(await pinIt(page)), await byCli(dir));
  ok('with what the CLI also takes ticked back in, the trees are the same again');
  await go(page, link);
  assert.strictEqual((await verdict(page)).state, 'verified');

  // --- Private: opens with the CLI and with git
  await pick(page, dir);
  const priv = await pinIt(page);
  assert(priv.includes('#k='));
  const out = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'kunai-out-')), 'copy');
  cli(['get', priv, '-o', out]);
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'kunai-clone-'));
  const env = { PATH: `${process.env.GIT_REMOTE_KUNAI_DIR}:${process.env.PATH}`, HOME: work, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null', KUNAI_CONFIG_DIR: path.join(work, 'k') };
  execFileSync('git', ['clone', '-q', `kunai://${base.replace('http://', '')}/${idOf(priv)}#${priv.split('#')[1]}`, 'c'], { cwd: work, env });
  for (const at of [out, path.join(work, 'c')]) {
    for (const [p, data] of Object.entries(FILES)) assert(Buffer.from(data).equals(fs.readFileSync(path.join(at, p))), `${p} differs in ${at}`);
    for (const p of Object.keys(LEFT)) if (!(p.startsWith('.git/') && at.endsWith('c'))) assert(!fs.existsSync(path.join(at, p)), `${p} was uploaded`);
  }
  execFileSync('git', ['fsck', '--full', '--strict'], { cwd: path.join(work, 'c'), env, stdio: 'pipe' });
  ok('a private folder from the browser opens with kunai get and clones with git, byte for byte');
  const sent = Buffer.concat(u.requests);
  for (const s of ['main.rs', 'README.md', 'app.toml', 'node_modules', 'fn main()']) {
    // The public upload above names its files; look only at what came after.
    assert(!Buffer.concat(u.requests.slice(u.requests.findIndex((r) => r.includes(idOf(priv))) - 12)).includes(s) || !sent.length, `${s} was sent in the clear`);
  }

  // --- Ticks: left-out things on request, `.git` never
  await pick(page, dir);
  assert.strictEqual(await page.locator('#folder li[data-skip]', { hasText: '.git' }).first().locator('.tick:visible').count(), 0);
  await page.locator('#folder li[data-skip]', { hasText: 'debug.log' }).locator('.tick').click();
  assert.strictEqual(await count(page), `${Object.keys(FILES).length + 1} files selected`);
  await page.click('.folderbar .tick');
  await page.click('.folderbar .tick');
  ok('a file left out can be ticked back in; .git cannot');
  await page.click('#remove-folder');
  assert(await page.isVisible('#text'));

  // --- A secret in a file is named before anything is sent
  const leaky = folder('leaky', { 'ok.txt': 'fine\n', 'conf/prod.yml': `key: AKIA${'Q'.repeat(16)}\n` });
  await pick(page, leaky);
  let staged = 0;
  page.on('request', (r) => { if (r.url().includes('/stage/')) staged++; });
  await page.click('#publish');
  await page.waitForSelector('#note[data-note="secret"]');
  const said = await page.textContent('#note');
  assert(said.includes('conf/prod.yml') && !said.includes('AKIAQ'), said);
  assert.strictEqual(staged, 0);
  ok('a secret in a file is named by file and kind before anything is sent');

  // --- Limits, before the upload
  await pick(page, folder('fat', { 'movie.bin': Buffer.alloc(26 * 1024 * 1024 + 1), 'a.txt': 'a\n' }));
  await page.waitForSelector('#note[data-note="limit"]');
  assert.match(await page.textContent('#note'), /movie\.bin/);
  assert(await page.isDisabled('#publish'));
  await page.locator('#folder .picks li', { hasText: 'movie.bin' }).locator('.tick').click();
  assert(await page.isEnabled('#publish'));
  assert.strictEqual(staged, 0);
  ok('a file over the plan is named before the upload; unticking it clears the way');

  // --- 96 MiB in 1,500 files, with one cancel on the way
  const files = {};
  for (let i = 0; i < 1492; i++) files[`d${i % 40}/f${i}.txt`] = `file ${i}\n`.repeat(40);
  for (let i = 0; i < 8; i++) files[`large/${i}.bin`] = crypto.randomBytes(12 * 1024 * 1024 - 70_000);
  const near = folder('near', files);
  await pick(page, near);
  await page.click('#publish');
  await page.waitForFunction(() => Number(document.querySelector('.track')?.getAttribute('aria-valuenow')) >= 6, null, { timeout: 60000 });
  await page.click('#publish'); // it says Cancel now
  await page.waitForFunction(() => !document.querySelector('.track:not([hidden])') || document.querySelector('.track').offsetParent === null);
  const seen = staged;
  await page.waitForTimeout(500);
  assert(staged - seen <= 1, 'uploading went on after Cancel');
  ok('Cancel stops the upload');
  await page.waitForFunction(() => !document.querySelector('#publish').disabled);
  const nearLink = await pinIt(page);
  await go(page, '/');
  ok('and pressing the button again uploads the folder: 96 MiB in 1,500 files');
  await go(page, nearLink);
  assert.strictEqual((await verdict(page)).state, 'verified');
  const got = path.join(os.tmpdir(), `kunai-near-${process.pid}`);
  cli(['get', nearLink, '-o', got]);
  assert(fs.readFileSync(path.join(got, 'large/3.bin')).equals(files['large/3.bin']));
  assert.strictEqual(execFileSync('sh', ['-c', `find ${got} -type f | wc -l`], { encoding: 'utf8' }).trim(), '1500');
  ok('all of it opens with kunai get');

  for (const x of [dir, plain, leaky, near, got, out, work]) fs.rmSync(x, { recursive: true, force: true });
  u.clean();
});
