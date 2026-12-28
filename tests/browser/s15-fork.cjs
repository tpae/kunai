// Forks in the app: the switch in the Share panel, the Fork button of a link
// that allows it, for text and for a folder, the command where the app does not
// do it, "Forked from" and what can be checked of it, and that nothing sent
// says that the two pins belong together.
// Usage: node s15-fork.cjs <base-url>
const { execFileSync } = require('child_process');
const { base, person, go, pin, sharing, details, verdict, folder, publish, cli, cliFor, accessible, learn, run, assert } = require('./lib.cjs');

const VERSION = /^b[a-z2-7]{50,}$/;

/// What a person's browser sent since `from`, without the reads of the origin
/// that opening its link takes.
const sentSince = (x, from) => x.sent.slice(from).filter((s) => !/^(GET|HEAD) /.test(s.what));
/// Publish with the CLI, and a link that allows a fork.
const forkable = (what) => {
  const x = publish(what);
  return { ...x, link: JSON.parse(cli(['share', '--allow-fork', '--allow-secrets', x.pin])).link };
};
const fork = async (page) => {
  await page.waitForSelector('#fork:not([hidden])');
  await page.click('#fork');
  await page.waitForURL(/\/p\/[a-z0-9]+$/, { timeout: 30000 });
  await page.waitForSelector('html[data-ready]');
  return page.url().split('/p/')[1];
};

run('s15-fork', async (browser, ok) => {
  const a = await person(browser, { signedIn: true });
  const p = await pin(a.page, 'plan.md', '# the plan\n');
  await go(a.page, p.own);
  await sharing(a.page, true);
  assert.strictEqual(await a.page.isChecked('#link-fork'), false);
  assert.match(await a.page.textContent('#link-fork-says'), /permission, not a barrier: whoever can read can copy/);
  await accessible(a.page, 'the form for a new link');
  await a.page.check('#link-fork');
  await a.page.click('#make-link');
  await a.page.waitForSelector('#made-text');
  const link = await a.page.textContent('#made-text');
  learn(link);
  await a.page.waitForSelector('#links li:has-text("may be forked")');
  assert.strictEqual(await a.page.locator('#links li:has-text("may be forked")').count(), 1);
  ok('the switch is off, says what it is, and the list shows which link allows it');

  const b = await person(browser, { signedIn: true });
  await go(b.page, p.link);
  await verdict(b.page);
  assert.strictEqual(await b.page.isVisible('#fork'), false);
  const n = await person(browser);
  await go(n.page, link);
  await verdict(n.page);
  assert.strictEqual(await n.page.isVisible('#fork'), false);
  ok('no button at a link that does not allow it, and none without a key');

  await go(b.page, link);
  await verdict(b.page);
  if (!(await b.page.isVisible('#fork'))) await b.page.click('#details-toggle');
  await accessible(b.page, 'a link that may be forked');
  const from = b.sent.length;
  const mine = await fork(b.page);
  assert.notStrictEqual(mine, p.pin);
  assert.strictEqual((await verdict(b.page)).state, 'verified');
  assert.match(await b.page.textContent('#content'), /the plan/);
  await details(b.page);
  await b.page.waitForSelector('#forked:not([hidden])');
  assert.strictEqual(await b.page.textContent('#forked-pin'), p.pin);
  const version = await b.page.textContent('#forked-version');
  assert.match(version, VERSION);
  await accessible(b.page, 'a fork');
  for (const s of sentSince(b, from)) {
    for (const x of [p.pin, version, 'fork']) assert(!s.rest.includes(x), `${x} in ${s.what}`);
  }
  ok('a text is forked, its page says from what, and nothing sent for it names the origin');

  assert(!b.sent.slice(from).some((s) => s.what.includes(version) && s.what.includes(mine)));
  await b.page.click('#forked-check');
  await b.page.waitForFunction(() => /signed by that pin/.test(document.querySelector('#forked-told').textContent));
  assert.match(await b.page.textContent('#forked-told'), /cannot be checked without a link/);
  ok('what can be checked of the origin is, when it is asked for');

  const cb = await cliFor(b.page);
  const again = JSON.parse(cb('--json', 'share', mine));
  learn(again.link);
  await go(n.page, again.link);
  await verdict(n.page);
  assert.strictEqual(await n.page.textContent('#forked-pin'), p.pin);
  assert.deepStrictEqual(JSON.parse(cb('--json', 'verify', mine)).forked_from.pin, p.pin);
  ok('a reader of the fork sees it too, and so does the CLI');

  const dir = folder('site', { 'a.txt': 'one\n', 'docs/b.md': '# b\n', 'docs/deep/c.txt': 'c\n'.repeat(4000), 'big.bin': Buffer.alloc(2500000, 7) });
  const f = forkable(dir);
  await go(b.page, f.link);
  await verdict(b.page);
  if (!(await b.page.isVisible('#fork'))) await b.page.click('#details-toggle');
  const at = b.sent.length;
  const copy = await fork(b.page);
  assert.strictEqual((await verdict(b.page)).state, 'verified');
  for (const s of sentSince(b, at)) assert(!s.rest.includes(f.pin) && !s.rest.includes('docs'), s.what);
  const got = `${dir}-of-the-fork`;
  cb('get', copy, '-o', got);
  execFileSync('diff', ['-r', dir, got]);
  ok('a folder is forked whole, under keys of its own');

  const repo = folder('repo', { 'x.txt': 'x\n' });
  const env = { ...process.env, KUNAI_INSTANCE: base, PATH: `${process.env.GIT_REMOTE_KUNAI_DIR}:${process.env.PATH}` };
  const git = (...x) => execFileSync('git', ['-C', repo, '-c', 'user.name=T', '-c', 'user.email=t@example.com', ...x], { encoding: 'utf8', env, stdio: ['ignore', 'pipe', 'pipe'] });
  git('init', '-qb', 'main');
  git('add', '.');
  git('commit', '-qm', 'one');
  const url = cli(['new']).match(/kunai:[^\s"]+/)[0];
  git('push', '-q', url, 'main');
  const r = { link: JSON.parse(cli(['share', '--allow-fork', url.split('/').pop()])).link };
  await go(b.page, r.link);
  await verdict(b.page);
  if (!(await b.page.isVisible('#fork'))) await b.page.click('#details-toggle');
  const before = b.sent.length;
  await b.page.click('#fork');
  await b.page.waitForSelector('#fork-command');
  assert.strictEqual(await b.page.textContent('#fork-command'), 'kunai fork <this link>');
  assert.match(await b.page.textContent('#fork-says'), /its whole history/);
  assert.deepStrictEqual(sentSince(b, before), []);
  ok('a repository gets the command, and nothing is sent');

  for (const x of [a, b, n]) x.clean();
  ok('nothing leaked');
});
