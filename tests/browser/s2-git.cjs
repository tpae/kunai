// Session 2, in a real browser and real git: a pin made in the browser is
// cloned, pushed to with the browser's key, and pulled from.
// Usage: node s2-git.cjs <base-url>   (GIT_REMOTE_KUNAI_DIR holds git-remote-kunai)
const { base, person, go, pin: publish, newVersion, verdict, kunai, run, assert, fs, os, path, execFileSync } = require('./lib.cjs');

run('s2-git', async (browser, ok) => {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'kunai-s2-'));
  // No upkeep in the background: it would still write while `work` is deleted.
  const git = (cwd, args, extra = {}) => execFileSync('git', ['-c', 'maintenance.auto=false', '-c', 'gc.auto=0', ...args], { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env: {
    PATH: `${process.env.GIT_REMOTE_KUNAI_DIR}:${process.env.PATH}`, HOME: work, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null', KUNAI_CONFIG_DIR: path.join(work, 'kunai'),
    GIT_AUTHOR_NAME: 'A U Thor', GIT_AUTHOR_EMAIL: 'author@example.test', GIT_COMMITTER_NAME: 'C O Mitter', GIT_COMMITTER_EMAIL: 'committer@example.test', ...extra } }).trim();
  const { page, clean } = await person(browser);
  const { pin, link } = await publish(page, 'note.md', '# From the browser\n\nfirst\n');
  const seed = await (await kunai(page)).evaluate((k) => k.exportSeed());
  const url = link.replace(/^http/, 'kunai::http');
  const mine = `kunai://${base.replace(/^http:\/\//, '')}/${pin}`;

  git(work, ['clone', '-q', url, 'r']);
  const r = path.join(work, 'r');
  const [file, ...rest] = fs.readdirSync(r).filter((n) => n !== '.git');
  assert.deepStrictEqual(rest, []);
  assert.strictEqual(file, 'pin.md');
  assert.strictEqual(fs.readFileSync(path.join(r, file), 'utf8'), '# From the browser\n\nfirst\n');
  git(r, ['fsck', '--full', '--strict']);
  ok(`a pin published in the browser clones with git: one file, ${file}`);

  fs.writeFileSync(path.join(r, file), '# From the browser\n\npushed with git\n');
  git(r, ['commit', '-q', '-am', 'Edit with git\n\nA body line.']);
  const pushed = git(r, ['rev-parse', 'HEAD']);
  assert.throws(() => git(r, ['push', '-q', 'origin', 'main']), 'a push without the key is refused');
  assert.throws(() => git(r, ['push', '-q', 'origin', 'main'], { KUNAI_SEED: seed }), 'a share link is read-only, for the owner too');
  git(r, ['push', '-q', mine, 'main'], { KUNAI_SEED: seed });
  ok("the browser key, exported as text, pushes a commit to the pin's own address; nothing pushes to a share link");
  await go(page, `/p/${pin}`);
  assert.strictEqual((await verdict(page)).state, 'verified');
  assert.match(await page.textContent('#rendered'), /pushed with git/);
  ok('the browser shows the pushed version, verified');
  git(work, ['clone', '-q', url, 'r2']);
  assert.strictEqual(git(path.join(work, 'r2'), ['rev-parse', 'HEAD']), pushed);
  ok('a fresh clone has the pushed commit ID');

  await newVersion(page, pin, '# From the browser\n\nthird, from the browser\n');
  git(r, ['pull', '-q', '--ff-only']);
  assert.strictEqual(fs.readFileSync(path.join(r, file), 'utf8'), '# From the browser\n\nthird, from the browser\n');
  assert.strictEqual(git(r, ['rev-parse', 'HEAD~1']), pushed);
  ok('a version published in the browser arrives with git pull, on top of the pushed commit');
  // git's own maintenance may still write there after its command has ended.
  for (let i = 0; ; i++) {
    try { fs.rmSync(work, { recursive: true, force: true }); break; } catch (e) { if (i === 100) throw e; }
    await new Promise((r) => setTimeout(r, 100));
  }
  await clean();
});
