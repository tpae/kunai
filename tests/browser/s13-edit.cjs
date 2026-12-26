// One text file of a folder pin edited in place, in a real browser and real
// git: one commit on the branch that is shown, which git pulls; where Edit is
// dimmed or absent; a branch that moved; leaving; secrets and size; and that
// neither the text nor the message is in a request.
// Usage: node s13-edit.cjs <base-url>   (GIT_REMOTE_KUNAI_DIR holds git-remote-kunai)
const { sealed, person, go, pin: pinText, ready, verdict, landed, cliFor, folder, text, accessible, run, assert, fs, path, execFileSync } = require('./lib.cjs');

const SECRET = `ghp_${'a1B2'.repeat(9)}`;

run('s13-edit', async (browser, ok) => {
  sealed('walrus', 'dugong', 'manatee', 'Name the sea cow');
  const u = await person(browser);
  const { page } = u;
  await pinText(page, 'a.md', 'first', { share: false });
  const k = await cliFor(page);
  const dir = folder('sea', { 'README.md': '# Sea\n', 'src/cow.rs': 'fn main() {\n    walrus();\n}\n', 'win.txt': 'one\r\ntwo\r\n', 'mixed.txt': 'one\r\ntwo\n', 'latin.txt': Buffer.from([0x63, 0x61, 0x66, 0xe9, 0x0a]), 'art.svg': '<svg xmlns="http://www.w3.org/2000/svg"/>\n', 'big.txt': 'x'.repeat(1024 * 1024) });
  fs.chmodSync(path.join(dir, 'src/cow.rs'), 0o755);
  const env = { ...k.env, PATH: `${process.env.GIT_REMOTE_KUNAI_DIR}:${process.env.PATH}`, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null' };
  const git = (...a) => execFileSync('git', ['-c', 'user.name=Ann', '-c', 'user.email=ann@example.org', '-c', 'maintenance.auto=false', '-c', 'gc.auto=0', ...a], { cwd: dir, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env }).trim();
  git('init', '-q', '-b', 'main'); git('add', '-A'); git('commit', '-qm', 'Begin');
  git('tag', 'v0.1'); git('branch', 'other');
  const url = k('new').trim().split(/\s+/).find((w) => w.startsWith('kunai'));
  git('remote', 'add', 'origin', url);
  git('push', '-q', '--all', 'origin'); git('push', '-q', '--tags', 'origin');
  git('branch', '-q', '--set-upstream-to=origin/main', 'main');
  const pin = url.match(/k51[a-z0-9]+/)[0];
  const versions = () => git('ls-remote', 'origin');
  const at = async (hash) => { await go(page, `/p/${pin}${hash}`); const v = await verdict(page); assert.equal(v.state, 'verified', v.problem); };
  const edit = async (from, to) => {
    await page.click('#edit-file');
    await page.waitForSelector('#file-text');
    await page.fill('#file-text', (await page.inputValue('#file-text')).replace(from, to));
    await page.waitForFunction(() => document.querySelector('#file-tally').textContent);
  };
  const pinned = async () => { await page.waitForSelector('#file-pinned b'); const v = await verdict(page); assert.equal(v.state, 'verified', v.problem); };

  await at('#/src/cow.rs');
  const chip = Number((await page.textContent('#version-chip')).slice(1));
  await page.click('#edit-file');
  await page.waitForSelector('#file-text');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'file-text');
  assert.equal(await page.isDisabled('#file-pin'), true);
  await page.click('#show-changes');
  assert.equal(await page.textContent('#file-diff'), 'No changes yet.');
  await page.click('#file-cancel');
  assert.equal(await page.locator('#editor').count(), 0);
  assert.equal(await page.isVisible('#rendered'), true);
  assert.equal(await page.evaluate(() => document.activeElement.id), 'edit-file');
  ok('Edit opens the file in place; with nothing changed there is nothing to pin, and Cancel puts it back');

  await edit('walrus();', 'dugong();\n    manatee();');
  assert.equal(await page.textContent('#file-tally'), '+2 −1');
  assert.equal(await page.textContent('.onbranch'), 'main');
  assert.equal(await page.textContent('#file-pin'), `Pin v${chip + 1}`);
  assert.deepEqual(await page.$$eval('.fromto .chip', (cs) => cs.map((c) => c.textContent)), [`v${chip}`, `v${chip + 1}`]);
  assert.equal(await page.textContent('.nos'), '1\n2\n3\n4\n5');
  await accessible(page, 'the editor');
  await page.click('#show-changes');
  assert.deepEqual(await page.$$eval('#file-diff .add code', (cs) => cs.map((c) => c.textContent)), ['    dugong();', '    manatee();']);
  await accessible(page, 'the changes');
  await page.fill('#file-message', 'Name the sea cow');
  await page.click('#file-pin');
  await pinned();
  assert.equal((await page.textContent('#file-pinned')).trim(), `v${chip + 1} is pinned on main. v${chip} is kept in Details.`);
  assert.match(await page.textContent('#rendered'), /manatee/);
  assert.equal(await page.textContent('#version-chip'), `v${chip + 1}`);
  await page.click('#file-pinned button');
  assert.equal(await page.locator('#file-pinned').count(), 0);
  ok('the changes are shown and pinned as one version, with one line that says so');

  const before = git('rev-parse', 'HEAD');
  git('pull', '-q', '--ff-only');
  assert.equal(git('rev-parse', 'HEAD~1'), before);
  assert.equal(git('log', '-1', '--format=%s'), 'Name the sea cow');
  assert.equal(git('diff', '--name-status', 'HEAD~1'), 'M\tsrc/cow.rs');
  assert.match(git('ls-files', '-s', 'src/cow.rs'), /^100755 /);
  assert.equal(git('show', 'HEAD:src/cow.rs'), 'fn main() {\n    dugong();\n    manatee();\n}');
  assert.match(git('log', '-1', '--format=%an <%ae>'), new RegExp(`^k51q….{4} <${pin}@kunai>$`));
  git('fsck', '--full', '--strict');
  assert.equal(git('ls-remote', 'origin', 'refs/heads/other').split(/\s/)[0], before);
  ok('git pull receives one real commit on top of the branch, one file changed, its mode kept; the other branch stays');

  await at('#/win.txt');
  await edit('two', 'three');
  await page.keyboard.press('Control+Enter');
  await pinned();
  git('pull', '-q', '--ff-only');
  assert.equal(execFileSync('git', ['show', 'HEAD:win.txt'], { cwd: dir, encoding: 'utf8' }), 'one\r\nthree\r\n');
  assert.equal(git('log', '-1', '--format=%s'), 'Update win.txt');
  ok('Ctrl+Enter pins; the file keeps its line ends, and an empty message is "Update <path>"');

  // Where it cannot be edited.
  const why = () => page.getAttribute('#edit-file', 'title');
  await at('#/src/cow.rs');
  await page.click('#ref-button');
  await page.click('#ref-menu li[data-name="v0.1"] a');
  await page.waitForFunction(() => /tag/.test(document.querySelector('#edit-file')?.title || ''));
  assert.equal(await why(), 'A tag stays as it is. Switch to a branch to edit.');
  await page.click('#edit-file', { force: true });
  assert.equal(await page.locator('#editor').count(), 0);
  await at('#/mixed.txt');
  assert.match(await why(), /mixes different line ends/);
  for (const f of ['latin.txt', 'art.svg', 'big.txt']) { await at(`#/${f}`); assert.equal(await page.locator('#edit-file').count(), 0, f); }
  await at('#/src/cow.rs');
  const old = await page.evaluate(() => [...document.querySelectorAll('#history a.ver')].at(-1).getAttribute('href'));
  await go(page, old);
  await verdict(page);
  assert.equal(await why(), 'Open the latest version to edit.');
  ok('on a tag and an older version Edit is dimmed and says why; what is not text a browser keeps whole has none');

  // Leaving.
  await at('#/README.md');
  await edit('Sea', 'Deep sea');
  await page.click('#file-cancel');
  assert.match(await page.textContent('#file-note'), /Leave without pinning/);
  await page.click('#keep-editing');
  assert.match(await page.inputValue('#file-text'), /Deep sea/);
  await page.click('#root-crumb');
  assert.match(await page.textContent('#file-note'), /Leave without pinning/);
  assert.match(page.url(), /README/);
  await page.click('#leave-edit');
  await page.waitForSelector('#listing');
  await at('#/README.md');
  assert.doesNotMatch(await page.textContent('#rendered'), /Deep/);
  ok('leaving with changes asks once, from Cancel and from the path');

  // Secrets and size, as for a text pin.
  await edit('# Sea', `# Sea\n${SECRET}`);
  await page.waitForSelector('#file-note .alert');
  assert.match(await page.textContent('#file-note'), /Line 2 looks like a secret key/);
  assert.equal(await page.textContent('#file-pin'), 'Pin anyway');
  await page.click('#dismiss');
  assert.match(await page.textContent('#file-pin'), /^Pin v/);
  await page.fill('#file-text', 'y'.repeat(1024 * 1024));
  await page.waitForFunction(() => document.querySelector('#file-note').dataset.note === 'limit');
  assert.equal(await page.isDisabled('#file-pin'), true);
  ok('a secret and a text that is too long say what they say for a text pin');

  // The branch moves while it is edited.
  await page.fill('#file-text', '# My draft\n');
  await page.waitForFunction(() => !document.querySelector('#file-pin').disabled);
  fs.writeFileSync(path.join(dir, 'README.md'), '# Pushed meanwhile\n');
  git('commit', '-qam', 'Meanwhile'); git('push', '-q', 'origin', 'main');
  const n = versions();
  await page.click('#file-pin');
  await page.waitForFunction(() => document.querySelector('#file-note').dataset.note === 'moved', null, { timeout: 30000 });
  assert.match(await page.textContent('#file-note'), /The branch main is at v\d+ now\. Nothing was pinned, and your draft is still here/);
  assert.equal(await page.inputValue('#file-text'), '# My draft\n');
  assert.equal(versions(), n);
  ok('a branch that moved refuses the edit, says so and keeps the draft');
  await page.click('#file-cancel'); await page.click('#leave-edit');
  // Another branch may move: the edit is made again on the new head.
  await at('#/README.md');
  await edit('Pushed meanwhile', 'Pushed and edited');
  git('checkout', '-q', 'other'); git('commit', '-q', '--allow-empty', '-m', 'Elsewhere'); git('push', '-q', 'origin', 'other');
  await page.click('#file-pin');
  await pinned();
  git('checkout', '-q', 'main'); git('pull', '-q', '--ff-only', 'origin', 'main');
  assert.equal(fs.readFileSync(path.join(dir, 'README.md'), 'utf8'), '# Pushed and edited\n');
  ok('a push to another branch is not in the way');

  // A folder that no git history made.
  await go(page, '/');
  await page.setInputFiles('#dir', folder('plain', { 'notes/a.txt': 'one\n', 'b.txt': 'b\n' }));
  await page.waitForSelector('#folder .picks');
  await page.click('#publish');
  const { own } = await landed(page, false, 60000);
  await go(page, `${own}#/notes/a.txt`); await verdict(page);
  for (const [a, b, v] of [['one', 'two', 2], ['two', 'three', 3]]) {
    await edit(a, b);
    assert.equal(await page.locator('.onbranch').count(), 0);
    await page.click('#file-pin');
    await page.waitForFunction((t) => document.querySelector('#file-pinned')?.textContent.trim() === t, `v${v} is pinned. v${v - 1} is kept in Details.`);
    await verdict(page);
  }
  ok('a folder without git history gets an ordinary new version, and no branch is named');
  u.clean();

  // A reader has no Edit.
  const link = k('share', pin).match(/https?:\S+/)[0];
  const r = await person(browser);
  await go(r.page, `${link}/files/src/cow.rs`);
  await verdict(r.page);
  assert.equal(await r.page.locator('#edit-file').count(), 0);
  ok('a reader has no Edit');
  r.clean();
});
