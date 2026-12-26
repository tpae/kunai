// Branches, tags and history in a real browser: the switcher, a file on a
// branch at an address of its own, the history with its merges, comparing,
// links that follow a branch, a tag or one version, and that no name of any
// of them is in a request. With KUNAI_SCREENS=<dir> it saves its screens.
// Usage: node s10-refs.cjs <base-url>
const { base, sealed, person, go, pin: pinText, ready, verdict, verb, shares, learn, cliFor, text, folder, accessible, run, assert, path, execFileSync } = require('./lib.cjs');

const OUT = process.env.KUNAI_SCREENS;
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
  const history = () => page.$$eval('#history li', (ls) => ls.map((l) => [Number(l.dataset.parents), l.querySelector('.subject').textContent]));
  // The history of the branch in view is read in the browser, after the page.
  const older = () => page.waitForSelector('#history li .subject', { state: 'attached' });
  // What `act` does leads to `to`, which is opened in place.
  const reach = async (to, act) => {
    await page.evaluate(() => { window.before = true; const h = document.documentElement; new MutationObserver(() => { if (!h.dataset.ready) window.before = false; }).observe(h, { attributes: true, attributeFilter: ['data-ready'] }); });
    await act();
    await page.waitForURL(to);
    await page.waitForFunction(() => !window.before); 
    await ready(page);
    const v = await verdict(page);
    assert.equal(v.state, 'verified', v.problem);
  };

  await go(page, `/p/${pin}`);
  let v = await verdict(page);
  assert.equal(v.state, 'verified', v.problem);
  assert.match(await page.textContent('#ref-button'), /main/);
  assert.deepEqual(await listed(), ['src', 'README.md', 'logo.bin', 'side.txt'].sort((a, b) => (a === 'src' ? -1 : b === 'src' ? 1 : 0)));
  await older();
  assert.deepEqual(await history(), [[2, 'Bring the side in'], [1, 'Work at the side'], [1, 'More animals'], [0, 'Begin the zoo']]);
  await verb(page, 'v');
  assert.equal(await page.locator('#history .chip.merge:visible').count(), 1);
  assert.match(await page.textContent('#verified-steps'), /with the versions before it as its parents/);
  ok('a repository opens on its default branch, with its history over every parent and the merge marked');

  await page.keyboard.press('Escape');
  await page.click('#ref-button');
  assert.deepEqual(await page.$$eval('.reflists li', (ls) => ls.map((l) => l.dataset.name).sort()), [DEV, ODD, 'main', TAG, PLAIN].sort());
  await page.fill('#ref-find', 'ZEB');
  assert.equal(await page.locator('.reflists li').count(), 1);
  await page.keyboard.press('Escape');
  assert.equal(await page.locator('.reflists:visible').count(), 0);
  assert.ok(await page.evaluate(() => document.activeElement.id === 'ref-button'), 'the button has the focus again');
  await page.click('#ref-button');
  await page.fill('#ref-find', 'zebra');
  await reach(`${base}/p/${pin}#@zebra%2Fdev-line/`, () => page.keyboard.press('Enter'));
  assert.deepEqual((await listed()).includes('side.txt'), false);
  await older();
  assert.deepEqual((await history())[0], [1, 'Rework main']);
  await page.click('#listing a >> text=src');
  await page.waitForSelector('#listing [data-name="extra file.txt"]');
  await page.click('#listing a >> text=extra file.txt');
  await page.waitForFunction(() => /only on the branch/.test(document.querySelector('#rendered')?.textContent));
  assert.ok(page.url().endsWith('#@zebra%2Fdev-line/src/extra%20file.txt'));
  const there = page.url();
  ok('the switcher finds a branch, and a file on it has an address of its own, behind the #');

  // Another device with the same key; and one with no key.
  const two = await person(browser);
  await go(two.page, '/');
  await two.page.evaluate(async (s) => { const m = await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js')); await m.ready; await m.importSeed(s); }, fs.readFileSync(path.join(k.env.KUNAI_CONFIG_DIR, 'seed'), 'utf8').trim());
  await go(two.page, there);
  assert.match(await two.page.textContent('#rendered'), /only on the branch/);
  const stranger = await person(browser);
  await go(stranger.page, there);
  assert.match(await stranger.page.textContent('#private-pin h1'), /private/i);
  await two.clean();
  ok("that address opens on the owner's other device, and says nothing to anyone else");

  await go(page, `/p/${pin}#@heads%2Ftags%2Fokapi/`);
  assert.match(await page.textContent('#ref-button'), /tags\/okapi/);
  await go(page, `/p/${pin}#@tags%2Fvole-1.0/README.md`);
  assert.equal((await verdict(page)).state, 'verified');
  assert.match(await page.textContent('#ref-button'), /vole-1\.0 \(tag\)/);
  assert.match(await page.textContent('#rendered'), /Many animals/);
  await go(page, `/p/${pin}#@gone-name/`);
  assert.match(await page.textContent('#no-name h1'), /No such branch or tag/);
  ok('a tag, a branch that is named like one, and a name that is not there');

  // The history stays while one goes about in a branch; its rows go along.
  await go(page, `/p/${pin}#@zebra%2Fdev-line/`);
  await page.click('#content a:has-text("README.md")');
  await page.waitForURL(/README\.md$/);
  await ready(page);
  const rows = await page.$$eval('#history a.ver', (l) => l.map((a) => a.getAttribute('href')));
  assert(rows.length > 1 && rows.every((h) => h.endsWith('/README.md')), `rows of the history: ${rows}`);

  // An older version, from the history of the branch in view.
  await go(page, `/p/${pin}#@zebra%2Fdev-line/README.md`);
  await older();
  await verb(page, 'v');
  await page.click('#history li:last-child a');
  await page.waitForURL(/\/v\/\d+#@zebra/);
  await ready(page);
  assert.equal((await verdict(page)).state, 'verified');
  assert.match(await page.textContent('#rendered'), /Zoo\s+Animals/);
  ok('an older version of the branch, at the same file');

  // Comparing.
  await go(page, `/p/${pin}#@zebra%2Fdev-line/`);
  await verdict(page);
  await verb(page, 'b');
  await page.waitForURL(/#compare\/@main\/@zebra%2Fdev-line$/);
  await ready(page);
  // Moving behind the # loads the page anew.
  const compared = (a, b) => page.waitForFunction(([x, y]) => document.querySelector('#compare-old')?.value === x && document.querySelector('#compare-new').value === y && document.querySelector('#changes > li'), [a, b]);
  await compared('@main', '@zebra%2Fdev-line');
  const changes = () => page.$$eval('#changes > li', (ls) => ls.map((l) => [l.dataset.change, l.dataset.path]).sort());
  assert.deepEqual(await changes(), [['added', 'src/extra file.txt'], ['deleted', 'side.txt'], ['modified', 'src/main.rs']]);
  assert.match(await page.textContent('#compare-total'), /3 files: 1 added, 1 changed, 1 deleted/);
  assert.equal(await page.getAttribute('#content', 'data-kind'), 'folder');
  const diff = page.locator('#changes [data-path="src/main.rs"]');
  await diff.locator('.add').waitFor();
  assert.deepEqual([await diff.locator('.del').allTextContents(), await diff.locator('.add').allTextContents()], [['−    old();'], ['+    new();']]);
  await page.click('#compare-swap');
  await compared('@zebra%2Fdev-line', '@main');
  assert.deepEqual((await changes()).map((c) => c[0]), ['added', 'deleted', 'modified']);
  await page.selectOption('#compare-old', 'v1');
  await page.waitForURL(/#compare\/v1\/@main$/);
  await compared('v1', '@main');
  await page.waitForSelector('#changes [data-path="README.md"]');
  assert.deepEqual(await changes(), [['added', 'side.txt'], ['modified', 'README.md']]);
  ok('two branches, and a version and a branch, compared in the browser');

  // Links.
  const make = async (value, whole = true) => {
    await shares(page);
    if (value !== undefined) await page.selectOption('#link-follows', value);
    if (whole && await page.textContent('#link-what') !== 'the whole pin') await page.click('#link-what');
    await page.click('#make-link');
    await page.waitForSelector('#made-text');
    const link = await page.textContent('#made-text');
    learn(link);
    return link;
  };
  await go(page, `/p/${pin}#@zebra%2Fdev-line/`);
  await verdict(page);
  await shares(page);
  assert.deepEqual(await page.$$eval('#link-follows optgroup', (gs) => gs.map((g) => g.label)), ['The branch in view', 'One version', 'Tags']);
  await page.keyboard.press('Escape');
  const onBranch = await make();
  await page.waitForFunction(() => /branch zebra\/dev-line/.test(document.querySelector('#links').textContent));
  await go(page, `/p/${pin}#@zebra%2Fdev-line/src`);
  await verdict(page);
  const onFolder = await make(undefined, false);
  const onTag = await make(`refs/tags/${PLAIN}`);
  const exact = await make('only');
  await go(page, `/p/${pin}`);
  await verdict(page);
  const onMain = await make();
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
    assert.equal(await stranger.page.locator('#ref-button').count(), 0);
  }
  ok('links that follow the branch, a tag, the default branch or nothing, read by curl and by a stranger');

  // After locking past readers out, a branch that has not moved is caught up.
  k('rekey', pin);
  await go(page, `/p/${pin}#@heads%2Ftags%2Fokapi/`);
  assert.equal((await verdict(page)).state, 'verified');
  const caught = await make();
  await page.waitForFunction(() => /kunai added a commit of its own to .*: v\d+/.test(document.querySelector('#links-note').textContent));
  assert.match(await text(`${caught}/raw/src/main.rs`), /old\(\)/);
  await go(stranger.page, caught);
  assert.equal((await verdict(stranger.page)).state, 'verified');
  ok('a link to a branch from before a re-key');

  const last = await make();
  git('push', '-q', 'origin', '--delete', ODD);
  assert.equal((await fetch(last)).status, 404);
  await go(stranger.page, last);
  assert.match(await stranger.page.textContent('main'), /link|Link/);
  ok('a link to a branch that was deleted has ended');

  await go(page, '/pins');
  await page.waitForFunction(() => /2 branches, 2 tags/.test(document.body.innerText));
  ok('the list of pins shows how many branches and tags there are');

  // Every new screen, in both themes, wide and on a phone.
  const seed = fs.readFileSync(path.join(k.env.KUNAI_CONFIG_DIR, 'seed'), 'utf8').trim();
  for (const theme of ['dark', 'light']) {
    for (const phone of [false, true]) {
      const p = await person(browser, { theme, phone, scale: OUT ? 2 : 1, viewport: phone ? { width: 390, height: 844 } : { width: 1440, height: 900 } });
      await go(p.page, '/');
      await p.page.evaluate(async (s) => { const m = await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js')); await m.ready; await m.importSeed(s); }, seed);
      const shot = async (name) => {
        const full = `${phone ? 'M' : 'App'}${name}-${theme}`;
        await accessible(p.page, full);
        if (OUT) await p.page.screenshot({ path: path.join(OUT, `${full}.png`) });
      };
      await go(p.page, `/p/${pin}#@zebra%2Fdev-line/`);
      assert.equal((await verdict(p.page)).state, 'verified');
      await shot('Branch');
      await p.page.click('#ref-button');
      await shot('BranchSwitch');
      await p.page.keyboard.press('Escape');
      await p.page.waitForFunction(() => document.querySelector('#history li'));
      await verb(p.page, 'v');
      await p.page.waitForTimeout(300);
      await shot('BranchHistory');
      await p.page.keyboard.press('Escape');
      await shares(p.page);
      await p.page.locator('#link-follows').scrollIntoViewIfNeeded();
      await shot('LinkFollows');
      await go(p.page, `/p/${pin}#compare/@main/@zebra%2Fdev-line`);
      await p.page.waitForSelector('#changes .add');
      await shot('Compare');
      await go(p.page, `/p/${pin}#@nothing/`);
      await shot('NoSuchBranch');
      await go(p.page, '/pins');
      await p.page.waitForFunction(() => /2 branches, 2 tags/.test(document.body.innerText));
      await shot('PinsCounts');
      await p.clean(`${theme}, ${phone ? 'phone' : 'wide'}`);
      await p.ctx.close();
    }
  }
  ok('every new screen in both themes, wide and on a phone: names, contrast, width');
  await u.clean();
  await stranger.clean();
  ok('no console errors, no other hosts, and no token, key, branch or tag name in any request');
});
