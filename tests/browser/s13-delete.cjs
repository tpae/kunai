// One file of a folder pin deleted, in a real browser and real git: one
// question, one commit on the branch that is shown, which git pulls; where
// Delete is dimmed; a branch that moved; and the last file of a folder.
// Usage: node s13-delete.cjs <base-url>   (GIT_REMOTE_KUNAI_DIR holds git-remote-kunai)
const { sealed, person, go, pin: pinText, verdict, landed, cliFor, folder, accessible, run, assert, fs, path, execFileSync } = require('./lib.cjs');

run('s13-delete', async (browser, ok) => {
  sealed('walrus');
  const u = await person(browser);
  const { page } = u;
  await pinText(page, 'a.md', 'first', { share: false });
  const k = await cliFor(page);
  const dir = folder('sea', { 'README.md': '# Sea\n', 'src/cow.rs': 'walrus\n', 'src/eel.rs': 'eel\n', 'deep/er/only.bin': Buffer.from([0, 1, 255]), 'big.txt': 'x'.repeat(1024 * 1024 + 1) });
  fs.symlinkSync('README.md', path.join(dir, 'link'));
  const env = { ...k.env, PATH: `${process.env.GIT_REMOTE_KUNAI_DIR}:${process.env.PATH}`, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' };
  const git = (...a) => execFileSync('git', ['-c', 'user.name=Ann', '-c', 'user.email=ann@example.org', '-c', 'maintenance.auto=false', '-c', 'gc.auto=0', ...a], { cwd: dir, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env }).trim();
  git('init', '-q', '-b', 'main'); git('add', '-A'); git('commit', '-qm', 'Begin');
  git('tag', 'v0.1'); git('branch', 'other');
  const url = k('new').trim().split(/\s+/).find((w) => w.startsWith('kunai'));
  git('remote', 'add', 'origin', url);
  git('push', '-q', '--all', 'origin'); git('push', '-q', '--tags', 'origin');
  git('branch', '-q', '--set-upstream-to=origin/main', 'main');
  const pin = url.match(/k51[a-z0-9]+/)[0];
  const checked = async () => { const v = await verdict(page); assert.equal(v.state, 'verified', v.problem); };
  const at = async (hash) => { await go(page, `/p/${pin}${hash}`); await checked(); };
  const listing = () => page.$$eval('#listing > li', (l) => l.map((x) => x.dataset.name));
  const chip = async () => Number((await page.textContent('#version-chip')).slice(1));
  const said = async (words) => { await page.waitForFunction((t) => document.querySelector('#file-pinned')?.textContent.trim() === t, words, { timeout: 30000 }); await checked(); };

  await at('#/src/cow.rs');
  const n = await chip();
  const before = git('ls-remote', 'origin');
  await page.click('#delete-file');
  await page.waitForSelector('#file-delete');
  assert.equal(await page.innerText('#delete-words'), `Delete cow.rs? This pins v${n + 1} without it. It stays in v${n}.`);
  assert.equal(await page.textContent('#file-delete .onbranch'), 'main');
  assert.equal(await page.textContent('#really-delete'), `Delete and pin v${n + 1}`);
  assert.equal(await page.evaluate(() => document.activeElement.id), 'keep-file-here');
  await accessible(page, 'the question');
  await page.keyboard.press('Escape');
  assert.equal(await page.locator('#file-delete').count(), 0);
  assert.equal(await page.evaluate(() => document.activeElement.id), 'delete-file');
  await page.click('#delete-file');
  await page.click('#keep-file-here');
  assert.equal(await page.locator('#file-delete').count(), 0);
  await page.click('#delete-file');
  await page.waitForSelector('#file-delete');
  await page.click('#edit-file');
  await page.waitForSelector('#file-text');
  assert.equal(await page.locator('#file-delete').count(), 0);
  assert.equal(await page.isVisible('#delete-file'), false);
  await page.click('#file-cancel');
  assert.equal(await page.isVisible('#delete-file'), true);
  assert.equal(git('ls-remote', 'origin'), before);
  ok('Delete asks once and says what happens; Escape, Cancel and Edit leave everything as it was');

  await page.click('#delete-file');
  await page.click('#really-delete');
  await said(`v${n + 1} is pinned on main, without cow.rs. It is still in v${n}.`);
  assert.match(page.url(), /#\/src$/);
  assert.deepEqual(await listing(), ['eel.rs']);
  assert.equal((await page.innerText('#crumbs')).replace(/\s+/g, ' ').trim(), 'Begin src');
  assert.equal(await page.isVisible('#clone-toggle'), true);
  assert.equal(await page.locator('#mine-list a[aria-current]').count(), 1);
  assert.equal(await chip(), n + 1);
  await accessible(page, 'the folder without the file');
  await page.click('#file-pinned button');
  assert.equal(await page.locator('#file-pinned').count(), 0);
  const head = git('rev-parse', 'HEAD');
  git('pull', '-q', '--ff-only');
  assert.equal(git('rev-parse', 'HEAD~1'), head);
  assert.equal(git('log', '-1', '--format=%s'), 'Delete src/cow.rs');
  assert.equal(git('diff', '--name-status', 'HEAD~1'), 'D\tsrc/cow.rs');
  git('fsck', '--full', '--strict');
  assert.equal(git('ls-remote', 'origin', 'refs/heads/other').split(/\s/)[0], head);
  await go(page, `/p/${pin}/v/${n}#/src/cow.rs`);
  await checked();
  assert.match(await page.textContent('#rendered'), /walrus/);
  ok('the folder opens without it; git pull receives one commit that deletes one file, and the version before has it still');

  // A folder that is left empty goes, as in git; so does any kind of file.
  let v = n + 1;
  for (const [file, up, left] of [['deep/er/only.bin', '', ['src', 'big.txt', 'link', 'README.md']], ['big.txt', '', ['src', 'link', 'README.md']], ['link', '', ['src', 'README.md']]]) {
    await at(`#/${file}`);
    await page.click('#delete-file');
    await page.click('#really-delete');
    await said(`v${v + 1} is pinned on main, without ${file.split('/').pop()}. It is still in v${v}.`);
    assert.equal(page.url().split('#/')[1] || '', up);
    assert.deepEqual((await listing()).sort(), left.sort());
    v++;
  }
  git('pull', '-q', '--ff-only');
  assert.equal(git('ls-files'), 'README.md\nsrc/eel.rs');
  ok('a binary, a large file and a symlink go the same way, and an emptied folder with its file');

  // Where nothing can be deleted.
  const why = () => page.$eval('#delete-file', (b) => [b.getAttribute('aria-disabled'), b.title]);
  await at('#/README.md');
  await page.click('#ref-button');
  await page.click('#ref-menu li[data-name="v0.1"] a');
  await page.waitForFunction(() => /tag/.test(document.querySelector('#delete-file')?.title || ''));
  assert.deepEqual(await why(), ['true', 'A tag stays as it is. Switch to a branch to delete.']);
  await page.click('#delete-file', { force: true });
  assert.equal(await page.locator('#file-delete').count(), 0);
  await go(page, `/p/${pin}/v/${n}#/src/cow.rs`);
  await checked();
  assert.deepEqual(await why(), ['true', 'Open the latest version to delete.']);
  ok('on a tag and an older version Delete is dimmed and says why');

  // The branch moves while the question is open; then only another one does.
  await at('#/README.md');
  await page.click('#delete-file');
  await page.waitForSelector('#file-delete');
  fs.writeFileSync(path.join(dir, 'README.md'), '# Pushed meanwhile\n');
  git('commit', '-qam', 'Meanwhile'); git('push', '-q', 'origin', 'main');
  const now = git('ls-remote', 'origin');
  await page.click('#really-delete');
  await page.waitForSelector('#delete-note:not([hidden])', { timeout: 30000 });
  assert.match(await page.textContent('#delete-note'), /There is a newer version.*The branch main is at v\d+ now\. Nothing was deleted\./);
  assert.equal(await page.isDisabled('#really-delete'), true);
  assert.equal(git('ls-remote', 'origin'), now);
  await at('#/README.md');
  await page.click('#delete-file');
  await page.waitForSelector('#file-delete');
  git('checkout', '-q', 'other'); git('commit', '-q', '--allow-empty', '-m', 'Elsewhere'); git('push', '-q', 'origin', 'other');
  await page.click('#really-delete');
  await page.waitForSelector('#file-pinned b', { timeout: 30000 });
  await checked();
  git('checkout', '-q', 'main'); git('pull', '-q', '--ff-only', 'origin', 'main');
  assert.equal(git('ls-files'), 'src/eel.rs');
  ok('a branch that moved refuses and nothing is deleted; a push to another branch is not in the way');

  await at('#/src/eel.rs');
  await page.click('#delete-file');
  await page.click('#really-delete');
  await page.waitForSelector('#file-pinned b', { timeout: 30000 });
  await checked();
  assert.match(await page.textContent('#files'), /This folder is empty/);
  git('pull', '-q', '--ff-only', 'origin', 'main');
  assert.equal(git('ls-files'), '');
  git('fsck', '--full', '--strict');
  ok('the last file goes too, and git has an empty tree');

  // A folder that no git history made: no branch is named.
  await go(page, '/');
  await page.setInputFiles('#dir', folder('plain', { 'notes/a.txt': 'one\n', 'b.txt': 'b\n' }));
  await page.waitForSelector('#folder .picks');
  await page.click('#publish');
  const { own } = await landed(page, false, 60000);
  await go(page, `${own}#/notes/a.txt`); await checked();
  await page.click('#delete-file');
  await page.waitForSelector('#file-delete');
  assert.equal(await page.locator('#file-delete .onbranch').count(), 0);
  await page.click('#really-delete');
  await said('v2 is pinned, without a.txt. It is still in v1.');
  assert.deepEqual(await listing(), ['b.txt']);
  ok('a folder without git history gets an ordinary new version');
  u.clean();

  const link = k('share', pin, '--version', String(n)).match(/https?:\S+/)?.[0];
  const r = await person(browser);
  await go(r.page, `${link}/files/src/cow.rs`);
  await verdict(r.page);
  assert.equal(await r.page.locator('#delete-file').count(), 0);
  ok('a reader has no Delete');
  r.clean();
});
