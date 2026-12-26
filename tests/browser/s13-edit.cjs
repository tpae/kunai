// Editing a file of a repository in the browser: one save is one commit on
// the branch in view, which git pulls; what is refused; and what is asked.
// Usage: node s13-edit.cjs <base-url>
const { base, sealed, person, go, ready, pin: pinText, landed, verdict, verb, cliFor, folder, text, newLink, accessible, run, assert, fs, path, execFileSync } = require('./lib.cjs');

run('s13-edit', async (browser, ok) => {
  sealed('zebra-line');
  const u = await person(browser);
  const { page } = u;
  await pinText(page, 'a.md', 'first', { share: false });
  const k = await cliFor(page);
  const dir = folder('repo', { 'README.md': '# Zoo\n\nAnimals.\n', 'src/main.rs': 'fn main() {\n    old();\n}\n', 'run.sh': '#!/bin/sh\necho hi\n', 'crlf.txt': 'one\r\ntwo\r\n', 'mixed.txt': 'one\r\ntwo\n', 'latin.txt': Buffer.from([0x63, 0xe9, 0x0a]), 'logo.bin': Buffer.from([0, 1, 2]), 'big.txt': 'a line\n'.repeat(160000) });
  fs.chmodSync(path.join(dir, 'run.sh'), 0o755);
  fs.symlinkSync('README.md', path.join(dir, 'link'));
  const env = { ...k.env, PATH: `${process.env.GIT_REMOTE_KUNAI_DIR}:${process.env.PATH}`, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' };
  const git = (...a) => execFileSync('git', ['-c', 'user.name=Ann', '-c', 'user.email=ann@example.org', ...a], { cwd: dir, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env }).trimEnd();
  git('init', '-q', '-b', 'main');
  git('add', '-A');
  git('commit', '-qm', 'Begin');
  git('tag', 'v0');
  git('checkout', '-qb', 'zebra-line');
  fs.writeFileSync(path.join(dir, 'side.txt'), 'side\n');
  git('add', '-A');
  git('commit', '-qm', 'Side');
  git('checkout', '-q', 'main');
  const url = k('new').trim().split(/\s+/).find((w) => w.startsWith('kunai'));
  git('remote', 'add', 'origin', url);
  git('push', '-q', '--all', 'origin');
  git('push', '-q', '--tags', 'origin');
  git('branch', '-q', '--set-upstream-to=origin/main', 'main');
  const pin = url.match(/k51[a-z0-9]+/)[0];
  const open = async (at) => { await go(page, `/p/${pin}${at}`); assert.strictEqual((await verdict(page)).state, 'verified'); };
  const edit = async (at) => { await open(at); await page.click('#edit-file'); await page.waitForSelector('#edit-text'); };
  const line = () => page.innerText('#line');
  const versions = async () => (await (await fetch(`${base}/api/v1/pins/${pin}`)).json()).versions.length;
  const was = await versions();

  // --- Where Edit is offered
  await open('#/README.md');
  assert.match(await line(), /README\.md\s+3 lines · 16 B/);
  for (const f of ['run.sh', 'crlf.txt', 'src/main.rs']) { await open(`#/${f}`); assert(await page.isVisible('#edit-file'), f); }
  for (const f of ['mixed.txt', 'latin.txt', 'logo.bin', 'big.txt', 'link']) { await open(`#/${f}`); assert.strictEqual(await page.locator('#edit-file').count(), 0, f); }
  await open('#@tags%2Fv0/README.md');
  assert.strictEqual(await page.locator('#edit-file').count(), 0, 'a tag does not move');
  ok('Edit is offered on text files of a branch; not on a picture, other encodings, mixed line ends, a large file, a link or a tag');

  // --- One save, one commit
  await edit('#/README.md');
  assert.strictEqual(await page.inputValue('#edit-text'), '# Zoo\n\nAnimals.\n');
  assert(await page.isDisabled('#edit-pin'), 'nothing has changed yet');
  assert(await page.isHidden('#ticks'));
  await page.fill('#edit-text', '# Zoo\n\nMany animals.\nAnd birds.\n');
  await page.waitForFunction(() => /\+2 −1/.test(document.querySelector('#line').textContent));
  await accessible(page, 'Editing a file');
  await page.click('#edit-view');
  assert.match(await page.textContent('#edit-changes'), /Animals\.[\s\S]*Many animals\.[\s\S]*And birds\./);
  await accessible(page, 'The changes');
  await page.click('#edit-view');
  assert.strictEqual(await page.inputValue('#edit-text'), '# Zoo\n\nMany animals.\nAnd birds.\n');
  await page.fill('#edit-message', 'Count them');
  const from = u.requests.length;
  await page.click('#edit-pin');
  await page.waitForSelector('#line[data-state="pinned"]');
  assert.match(await line(), /is pinned on main[\s\S]*is kept[\s\S]*Edit[\s\S]*Download/);
  assert.match(await page.textContent('#rendered'), /And birds/);
  assert.strictEqual((await verdict(page)).state, 'verified');
  assert.strictEqual(await versions(), was + 1);
  const old = git('rev-parse', 'HEAD');
  git('pull', '-q', '--ff-only');
  assert.strictEqual(git('log', '-1', '--format=%s|%P'), `Count them|${old}`);
  assert.strictEqual(git('show', '--stat', '--format=', 'HEAD').split('\n').length, 2, 'one file changed');
  assert.strictEqual(git('show', 'HEAD:README.md'), '# Zoo\n\nMany animals.\nAnd birds.');
  assert.match(git('log', '-1', '--format=%an|%ae'), /^k51q….{4}\|k51[a-z0-9]+@kunai$/);
  git('fsck', '--full', '--strict');
  ok('one save is one version and one commit on main, whose parent was its tip and which changes one file; git pull has it and fsck finds nothing');
  assert(!u.requests.slice(from).some((r) => /README|Count them|birds|zebra/.test(r.toString('latin1'))));
  ok('no request holds a name, a word or the message');

  // --- A branch, the bits of a file, the message that is not there
  await edit('#@zebra-line/run.sh');
  await page.fill('#edit-text', '#!/bin/sh\necho ho\n');
  await page.click('#edit-pin');
  await page.waitForSelector('#line[data-state="pinned"]');
  assert.match(await line(), /is pinned on zebra-line/);
  await edit('#/crlf.txt');
  await page.fill('#edit-text', 'one\nthree\n');
  await page.click('#edit-pin');
  await page.waitForSelector('#line[data-state="pinned"]');
  git('fetch', '-q');
  assert.strictEqual(git('log', '-1', '--format=%s', 'origin/zebra-line'), 'Update run.sh');
  assert.strictEqual(git('rev-parse', 'origin/zebra-line^'), git('rev-parse', 'zebra-line'));
  assert.match(git('ls-tree', 'origin/zebra-line', 'run.sh'), /^100755/);
  assert.strictEqual(execFileSync('git', ['show', 'origin/main:crlf.txt'], { cwd: dir, env }).toString(), 'one\r\nthree\r\n');
  assert.strictEqual(git('diff', '--name-only', 'origin/main^', 'origin/main'), 'crlf.txt');
  ok('it goes to the branch in view; without a message it is "Update <path>"; the mode and the line ends of a file stay');

  // --- The branch moved meanwhile
  git('pull', '-q', '--ff-only');
  await edit('#/src/main.rs');
  await page.fill('#edit-text', 'fn main() {\n    draft();\n}\n');
  fs.writeFileSync(path.join(dir, 'README.md'), '# Moved\n');
  git('commit', '-qam', 'Move on');
  git('push', '-q', 'origin', 'main');
  const n = await versions();
  await page.click('#edit-pin');
  await page.waitForSelector('#panel[data-panel="edit-moved"]');
  await accessible(page, 'The branch moved');
  assert.strictEqual(await versions(), n);
  await page.keyboard.press('Escape');
  assert.strictEqual(await page.inputValue('#edit-text'), 'fn main() {\n    draft();\n}\n');
  ok('when the branch moved nothing is pinned, the page says so and the draft stays');

  // --- Leaving
  await page.keyboard.press('Escape');
  await page.waitForSelector('#leave-it');
  await page.click('#edit-back');
  assert.strictEqual(await page.inputValue('#edit-text'), 'fn main() {\n    draft();\n}\n');
  await page.keyboard.press('Escape');
  await page.click('#leave-it');
  await page.waitForSelector('#edit-text', { state: 'detached' });
  await edit('#/src/main.rs');
  await page.keyboard.press('Escape');
  await page.waitForSelector('#edit-text', { state: 'detached' });
  assert(await page.isHidden('#panel'), 'it asks although nothing changed');
  ok('leaving asks once when there is something to lose, and not otherwise');

  // --- A secret, and a server that is not there
  await edit('#/src/main.rs');
  await page.fill('#edit-text', `const K: &str = "AKIA${'Q'.repeat(16)}";\n`);
  await page.click('#edit-pin');
  await page.waitForSelector('#panel[data-panel="edit-secret"]');
  assert(!(await page.textContent('#panel')).includes('AKIAQ'));
  assert.strictEqual(await versions(), n);
  await page.click('#edit-back');
  await page.fill('#edit-text', 'fn main() {}\n');
  await page.route('**/api/v1/stage/**', (r) => r.fulfill({ status: 422, contentType: 'application/json', body: '{"error":"no","message":"not now"}' }));
  await page.click('#edit-pin');
  await page.waitForSelector('#panel[data-panel="edit-failed"]');
  await page.unroute('**/api/v1/stage/**');
  u.bad.splice(0, u.bad.length, ...u.bad.filter((b) => !/status of 422/.test(JSON.stringify(b))));
  await page.click('#edit-again');
  await page.waitForSelector('#line[data-state="pinned"]');
  assert.strictEqual(await versions(), n + 1);
  ok('a secret is asked about before anything is sent; a save that failed is tried again and makes one version');

  // --- A name in the profile is the author; a folder made in the browser
  await go(page, '/me');
  await page.click('#edit-profile');
  await page.fill('#profile-name', 'Zanzibar <Quill>');
  await page.click('#save-profile');
  await page.waitForSelector('#profile-form', { state: 'hidden' });
  await go(page, '/');
  await page.setInputFiles('#dir', folder('plain', { 'x.txt': 'x\n', 'd/y.txt': 'y\n' }));
  await page.waitForSelector('#folder .picks');
  await page.click('#publish');
  const f = await landed(page, false);
  await go(page, `${f.own}#/d/y.txt`); await verdict(page);
  await page.click('#edit-file');
  await page.fill('#edit-text', 'y, and more\n');
  await page.click('#edit-pin');
  await page.waitForSelector('#line[data-state="pinned"]');
  assert.match(await page.textContent('#line-text'), /^v2 is pinned(?! on)/);
  const clone = path.join(dir, '../plain-clone');
  execFileSync('git', ['clone', '-q', `kunai::${base}/${f.pin}`, clone], { env, stdio: 'pipe' });
  assert.strictEqual(execFileSync('git', ['log', '--format=%an|%s'], { cwd: clone, env, encoding: 'utf8' }).split('\n')[0], 'Zanzibar Quill|Update d/y.txt');
  assert.strictEqual(fs.readFileSync(path.join(clone, 'd/y.txt'), 'utf8'), 'y, and more\n');
  ok('a folder from the browser is edited the same way, by the name in the profile');

  // --- A reader has no Edit
  await go(page, `/p/${pin}`); await verdict(page);
  const link = await newLink(page);
  const r = await person(browser);
  await go(r.page, `${link}/files/src/main.rs`); await verdict(r.page);
  assert.strictEqual(await r.page.locator('#edit-file').count(), 0);
  assert.strictEqual(await text(`${link}/raw/src/main.rs`), 'fn main() {}\n');
  r.clean();

  // --- On a phone
  await page.setViewportSize({ width: 390, height: 844 });
  await edit('#/src/main.rs');
  await page.fill('#edit-text', 'fn main() { on_a_phone(); }\n');
  await accessible(page, 'Editing on a phone');
  const out = await page.$$eval('#line button:not([hidden]), #line input', (l) => l.filter((e) => e.checkVisibility()).map((e) => [e.id, e.getBoundingClientRect()]).filter(([, b]) => b.left < 12 || b.right > 378 || b.width < 44 || b.height < 40).map(([id, b]) => `${id} ${b.left} ${b.right} ${b.height}`));
  assert.deepStrictEqual(out, [], 'the line does not fit');
  await page.click('#edit-pin');
  await page.waitForSelector('#line[data-state="pinned"]');
  ok('on a phone every button of the save bar is there');
  u.clean();
});
