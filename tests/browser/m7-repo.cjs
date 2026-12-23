// Folder pins in a real browser: the file list one directory at a time,
// code, pictures and files with no preview, the check of the path from the
// signed root, a server that lies about a listing, and a private folder
// opened only in the browser. Usage: node m7-repo.cjs <base-url>
const { base, person, go, ready, verdict, cli, folder, run, assert, fs, path } = require('./lib.cjs');

run('m7-repo', async (browser, ok) => {
  const big = Buffer.alloc(2 * 1024 * 1024 + 99);
  for (let i = 0; i < big.length; i++) big[i] = (i * 2654435761) >>> 24;
  const SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><script>top.ran = 1</script><rect width="40" height="40"/></svg>\n';
  const dir = folder('demo', {
    'README.md': '# Demo repo\n\nHello from a *repository*.\n', 'src/main.rs': 'fn main() {\n    println!("hi");\n}\n', 'src/deep/notes.txt': 'deep notes\n',
    'docs/a b.md': '# Spaced name\n', 'data/small.bin': Buffer.from([0, 1, 2, 3, 255]), 'data/big.bin': big, 'data/pic.svg': SVG,
    'data/fake.png': 'not a picture\n', 'data/page.html': '<h1 id="ran">x</h1><script>top.ran = 1</script>\n', 'data/rows.csv': 'a,b\n1,2\n',
  });
  fs.symlinkSync('README.md', path.join(dir, 'link'));
  const pub = JSON.parse(cli(['publish', dir, '--public', '--title', 'Demo repo']));
  const priv = JSON.parse(cli(['publish', dir, '--title', 'Demo repo']));
  const { pin } = pub;
  const u = await person(browser);
  const { page } = u;
  const names = () => page.$$eval('#listing > li', (ls) => ls.map((l) => l.dataset.name));
  const NAMES = ['data', 'docs', 'src', 'README.md', 'link']; // folders first, then files

  await go(page, `/p/${pin}`);
  let v = await verdict(page);
  assert.equal(v.state, 'verified', v.problem);
  assert.match(await page.textContent('#verified-path-step'), /Path \/: 1 directory checked/);
  assert.deepEqual(await names(), NAMES);
  assert.match(await page.textContent('#verified-steps'), /gives the signed commit/);
  assert.match(await page.textContent('#readme'), /Hello from a repository/);
  ok('a public folder: the server lists it, the browser checks the list against the signed root and commit');
  await page.click('.clone [data-do="copy-clone"], #copy-clone');
  const line = await page.evaluate(() => navigator.clipboard.readText());
  assert.strictEqual(line, `git clone kunai://${base.replace('http://', '')}/${pin}`);
  ok('the git clone line is copied whole');

  await page.click('#listing a >> text=src');
  await page.waitForURL(`${base}/p/${pin}/files/src`);
  await ready(page);
  await verdict(page);
  assert.match(await page.textContent('#verified-path-step'), /Path \/src: 2 directories checked/);
  await page.click('#listing a >> text=main.rs');
  await page.waitForURL(/main\.rs$/);
  await ready(page);
  assert.equal((await verdict(page)).state, 'verified');
  assert.match(await page.textContent('#rendered'), /println!\("hi"\)/);
  assert.match(await page.textContent('#verified-file-step'), /git blob ID checked/);
  ok('directory, then file: the path and the bytes are checked in the browser');

  await go(page, `/p/${pin}/files/docs/a%20b.md`);
  assert.match(await page.textContent('#rendered'), /Spaced name/);
  await go(page, `/p/${pin}/files/data/big.bin`);
  await page.waitForSelector('#binary');
  assert.equal((await verdict(page)).state, 'verified');
  const resp = await page.request.get(`${base}/p/${pin}/raw/data/big.bin`);
  assert.equal(resp.headers()['content-type'], 'application/octet-stream');
  assert.match(resp.headers()['content-disposition'], /^attachment/);
  assert.equal((await resp.body()).length, big.length);
  await go(page, `/p/${pin}/files/link`);
  assert.match(await page.textContent('#symlink'), /README\.md/);
  ok('escaped names, a file with no preview as an attachment, symlinks');

  // --- Pictures: only from bytes the browser checked, never run, never by URL.
  for (const [where, k] of [[pub, ''], [priv, `#k=${priv.browser_link.split('#k=')[1]}`]]) {
    const at = (p) => `/p/${where.pin}/files/${p}${k}`;
    await go(page, at('data/pic.svg'));
    await page.waitForSelector('#picture');
    assert.match(await page.getAttribute('#picture', 'src'), /^(blob|data):/);
    assert.strictEqual(await page.evaluate(() => window.ran), undefined);
    await page.click('[data-show="text"]');
    assert.match(await page.textContent('#rendered'), /top\.ran = 1/);
    await go(page, at('data/page.html'));
    assert.match(await page.textContent('#rendered'), /<h1 id="ran">/);
    assert.strictEqual(await page.evaluate(() => [window.ran, document.querySelectorAll('#ran, iframe').length].join()), ',0');
    await go(page, at('data/fake.png'));
    await verdict(page);
    assert.strictEqual(await page.locator('#picture').count(), 0);
    await go(page, at('data/rows.csv'));
    await page.waitForSelector('#rendered table.rows');
    for (const t of ['data/pic.svg', 'data/page.html']) {
      const r = await fetch(`${base}/p/${pin}/raw/${t}`);
      assert.match(r.headers.get('content-type'), /^text\/plain/);
      assert.strictEqual(r.headers.get('x-content-type-options'), 'nosniff');
    }
  }
  ok('an SVG is a picture whose script never runs, HTML is its source, a false PNG is no picture; raw is text/plain with nosniff');

  await page.route(`${base}/p/${pin}/files/src`, async (route) => {
    const r = await route.fetch();
    const was = await r.text();
    const body = was.replace(/<li [^>]*data-name="main\.rs".*?<\/li>/s, '');
    assert.notStrictEqual(body, was);
    await route.fulfill({ response: r, body });
  });
  await go(page, `/p/${pin}/files/src`);
  v = await verdict(page);
  assert.equal(v.state, 'failed');
  assert.match(v.problem, /different entries/);
  await page.unroute(`${base}/p/${pin}/files/src`);
  ok('a listing that leaves out a file fails the check');

  // --- A private folder
  const key = priv.browser_link.split('#k=')[1];
  await go(page, priv.browser_link);
  assert.equal((await verdict(page)).state, 'verified');
  await page.waitForSelector('#listing[data-source="browser"]');
  assert.deepEqual(await names(), NAMES);
  assert.strictEqual(await page.textContent('#pin-title'), 'Demo repo');
  const served = await (await fetch(`${base}/p/${priv.pin}`, { headers: { accept: 'text/html' } })).text();
  assert.ok(!/README|main\.rs|Demo repo/.test(served), 'the served page holds no names');
  await page.click('#listing a >> text=src');
  await page.waitForURL(new RegExp(`/p/${priv.pin}/files/src#k=`));
  await ready(page);
  await page.click('#listing a >> text=main.rs');
  await page.waitForURL(/main\.rs#k=/);
  await ready(page);
  assert.match(await page.textContent('#rendered[data-source="browser"]'), /println!\("hi"\)/);
  await go(page, `/p/${priv.pin}/files/data/big.bin#k=${key}`);
  const [dl] = await Promise.all([page.waitForEvent('download'), page.click('#download-big')]);
  assert.equal(dl.suggestedFilename(), 'big.bin');
  assert.ok(Buffer.compare(fs.readFileSync(await dl.path()), big) === 0, 'downloaded bytes match');
  assert.equal(await page.locator('a[href*="/raw"]:visible').count(), 0, 'no server raw link for a private folder');
  await go(page, `/p/${priv.pin}#k=${key}`);
  await verdict(page);
  assert.match(await page.textContent('#clone-url'), new RegExp(`${priv.pin}#k=${key}$`));
  ok('a private folder: names, text and download only in the browser; the clone line carries the key');

  const other = await person(browser);
  await go(other.page, `/p/${priv.pin}/files/src`);
  await other.page.waitForSelector('#locked[data-state="asked"]');
  const raw = await fetch(`${base}/p/${priv.pin}/raw/src/main.rs?k=${key}`);
  assert.equal(raw.status, 403);
  ok('without its key a private folder asks for it; the server refuses even with ?k=');
  u.clean();
  other.clean();
});
