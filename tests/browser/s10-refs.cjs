// Branches and tags in a real browser: the app offers no way to them, and an
// address that names one still opens, on the owner's devices only; links that
// follow a branch or a tag, made by the CLI, open for a stranger; and no name
// of any of them is in a request.
// Usage: node s10-refs.cjs <base-url>
const { base, sealed, person, go, pin: pinText, ready, verdict, newLink, learn, cliFor, text, folder, run, assert, path, execFileSync } = require('./lib.cjs');

const DEV = 'zebra/dev-line';
const ODD = 'tags/okapi';
const TAG = 'vole-1.0';
const PLAIN = 'numbat';

run('s10-refs', async (browser, ok) => {
  sealed(DEV, 'zebra', TAG, PLAIN, 'okapi');
  const u = await person(browser);
  const { page } = u;
  // The first pin makes the key.
  await pinText(page, 'a.md', 'first', { share: false });
  const k = await cliFor(page);
  const dir = folder('repo', { 'README.md': '# Zoo\n\nAnimals.\n', 'src/main.rs': 'fn main() {\n    old();\n}\n', 'logo.bin': Buffer.from([0, 1, 2]) });
  const env = { ...k.env, PATH: `${process.env.GIT_REMOTE_KUNAI_DIR}:${process.env.PATH}`, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' };
  let at = 1.7e9;
  const git = (...a) => { at += 60; return execFileSync('git', ['-c', 'user.name=Ann', '-c', 'user.email=ann@example.org', ...a], { cwd: dir, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env: { ...env, GIT_AUTHOR_DATE: `${at} +0000`, GIT_COMMITTER_DATE: `${at} +0000` } }); };
  const fs = require('fs');
  const write = (p, d) => fs.writeFileSync(path.join(dir, p), d);
  const commit = (m) => { git('add', '-A'); git('commit', '-qm', m); };
  git('init', '-q', '-b', 'main');
  commit('Begin the zoo');
  git('tag', PLAIN);
  git('checkout', '-qb', 'side');
  write('side.txt', 'from the side\n');
  commit('Work at the side');
  git('checkout', '-q', 'main');
  write('README.md', '# Zoo\n\nMany animals.\n');
  commit('More animals');
  git('merge', '-q', '--no-ff', '-m', 'Bring the side in', 'side');
  git('branch', '-D', 'side');
  git('tag', '-a', '-m', 'The first', TAG);
  git('branch', ODD);
  git('checkout', '-qb', DEV);
  write('src/main.rs', 'fn main() {\n    new();\n}\n');
  write('src/extra file.txt', 'only on the branch\n');
  fs.unlinkSync(path.join(dir, 'side.txt'));
  commit('Rework main');
  const url = k('new').trim().split(/\s+/).find((w) => w.startsWith('kunai'));
  git('remote', 'add', 'origin', url);
  git('push', '-q', '--all', 'origin');
  git('push', '-q', '--tags', 'origin');
  const pin = url.match(/k51[a-z0-9]+/)[0];
  const listed = () => page.$$eval('#listing > li', (ls) => ls.map((l) => l.dataset.name));
  await go(page, `/p/${pin}`);
  let v = await verdict(page);
  assert.equal(v.state, 'verified', v.problem);
  assert.deepEqual(await listed(), ['src', 'README.md', 'logo.bin', 'side.txt'].sort((a, b) => (a === 'src' ? -1 : b === 'src' ? 1 : 0)));
  assert.equal(await page.locator('#ref-button, #clone-toggle, #compare-link').count(), 0);
  ok('a repository opens on its default branch, as files');

  await go(page, `/p/${pin}#@zebra%2Fdev-line/`);
  assert.equal((await verdict(page)).state, 'verified');
  assert.equal((await listed()).includes('side.txt'), false);
  await page.click('#listing a >> text=src');
  await page.waitForSelector('#listing [data-name="extra file.txt"]');
  await page.click('#listing a >> text=extra file.txt');
  await page.waitForFunction(() => /only on the branch/.test(document.querySelector('#at-path').textContent));
  assert.ok(page.url().endsWith('#@zebra%2Fdev-line/src/extra%20file.txt'));
  const there = page.url();
  ok('the address of a branch opens, and stays on it from folder to file');

  // Another device with the same key; and one with no key.
  const two = await person(browser);
  await go(two.page, '/');
  await two.page.evaluate(async (s) => { const m = await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js')); await m.ready; await m.importSeed(s); }, fs.readFileSync(path.join(k.env.KUNAI_CONFIG_DIR, 'seed'), 'utf8').trim());
  await go(two.page, there);
  assert.match(await two.page.textContent('#at-path'), /only on the branch/);
  const stranger = await person(browser);
  await go(stranger.page, there);
  assert.match(await stranger.page.textContent('#private-pin h1'), /private/i);
  await two.clean();
  ok("that address opens on the owner's other device, and says nothing to anyone else");

  await go(page, `/p/${pin}#@heads%2Ftags%2Fokapi/`);
  assert.equal((await verdict(page)).state, 'verified');
  await go(page, `/p/${pin}#@tags%2Fvole-1.0/README.md`);
  assert.equal((await verdict(page)).state, 'verified');
  assert.match(await page.textContent('#at-path'), /Many animals/);
  await go(page, `/p/${pin}#@gone-name/`);
  assert.match(await page.textContent('#no-name h1'), /No such branch or tag/);
  ok('a tag, a branch that is named like one, and a name that is not there');

  // An older version, from the history of the branch in view.
  await go(page, `/p/${pin}#@zebra%2Fdev-line/README.md`);
  await page.click('#versions summary');
  await page.click('#history li[data-n="1"] a');
  await page.waitForURL(/\/v\/\d+#@zebra/);
  await ready(page);
  assert.equal((await verdict(page)).state, 'verified');
  assert.match(await page.textContent('#at-path'), /Zoo\s+Animals/);
  ok('an older version of the branch, at the same file');

  // An address of the comparison there once was shows the pin.
  await go(page, `/p/${pin}#compare/@main/@zebra%2Fdev-line`);
  assert.equal((await verdict(page)).state, 'verified');
  assert.ok((await listed()).includes('README.md'));
  ok('an old address of a comparison shows the pin');

  // Links: the CLI's follow a branch or a tag, the app's what the pin shows.
  const byCli = (...a) => { const l = k('share', pin, ...a).match(/http\S+\/s\/[\w-]{43}/)[0]; learn(l); return l; };
  const onBranch = byCli('--branch', DEV);
  const onFolder = byCli('src', '--branch', DEV);
  const onTag = byCli('--tag', PLAIN);
  await go(page, `/p/${pin}#@zebra%2Fdev-line/`);
  await verdict(page);
  const exact = await newLink(page);
  assert.match(await page.textContent('#links li:first-child'), /v\d/, 'a link made on a branch shows that version alone, and says so');
  await go(page, `/p/${pin}`);
  await verdict(page);
  const onMain = await newLink(page);
  assert.match(await text(`${onBranch}/raw/src/main.rs`), /new\(\)/);
  assert.match(await text(`${onFolder}/raw/main.rs`), /new\(\)/);
  assert.match(await text(`${onTag}/raw/README.md`), /\nAnimals/);
  assert.match(await text(`${onMain}/raw/src/main.rs`), /old\(\)/);
  write('src/main.rs', 'fn main() {\n    newer();\n}\n');
  commit('Again');
  git('push', '-q', 'origin', DEV);
  assert.match(await text(`${onBranch}/raw/src/main.rs`), /newer\(\)/);
  assert.match(await text(`${onFolder}/raw/main.rs`), /newer\(\)/);
  assert.match(await text(`${exact}/raw/src/main.rs`), /new\(\)/);
  assert.match(await text(`${onMain}/raw/src/main.rs`), /old\(\)/);
  for (const l of [onBranch, onFolder, onTag, exact, onMain]) {
    await go(stranger.page, l);
    v = await verdict(stranger.page);
    assert.equal(v.state, 'verified', v.problem);
  }
  ok('links that follow the branch, a tag, the default branch or nothing, read by curl and by a stranger');

  const last = byCli('--branch', ODD);
  assert.match(await text(`${last}/raw/src/main.rs`), /old\(\)/);
  git('push', '-q', 'origin', '--delete', ODD);
  assert.equal((await fetch(last)).status, 404);
  await go(stranger.page, last);
  assert.match(await stranger.page.textContent('main'), /link|Link/);
  ok('a link to a branch that was deleted has ended');

  await u.clean();
  await stranger.clean();
  ok('no console errors, no other hosts, and no token, key, branch or tag name in any request');
});
