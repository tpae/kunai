// Folder pins in a real browser: the file list one directory at a time,
// code, pictures and files with no preview, the check of the path from the
// signed root, a server that lies about a listing, and an own folder opened
// only in the browser. Usage: node m7-repo.cjs <base-url>
const { base, person, go, ready, verdict, publish, landed, folder, run, clipboard, assert, fs, path } = require('./lib.cjs');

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
  const { link, pin } = publish(dir, undefined, '--title', 'Demo repo');
  const u = await person(browser);
  const { page } = u;
  const names = () => page.$$eval('#listing > li', (ls) => ls.map((l) => l.dataset.name));
  const NAMES = ['data', 'docs', 'src', 'README.md', 'link']; // folders first, then files
  await go(page, '/');
  await page.setInputFiles('#dir', dir);
  await page.waitForSelector('#folder .picks');
  await page.click('#publish');
  const mine = await landed(page, false, 60000);

  await go(page, link);
  let v = await verdict(page);
  assert.equal(v.state, 'verified', v.problem);
  assert.match(await page.textContent('#verified-path-step'), /Path \/: 1 directory checked/);
  assert.deepEqual(await names(), NAMES);
  assert.match(await page.textContent('#verified-steps'), /gives the signed commit/);
  assert.match(await page.textContent('#readme'), /Hello from a repository/);
  ok('a folder at a share link: the server lists it, the browser checks the list against the signed root and commit');
  assert(!(await page.isVisible('#clone')), 'the clone line is not in the way');
  await page.click('#clone-toggle');
  await page.click('#copy-clone');
  const line = await clipboard(page);
  assert.strictEqual(line, `git clone ${link.replace(/^http/, 'kunai')}`);
  await page.click('#clone-toggle');
  assert(!(await page.isVisible('#clone')));
  ok('"Clone" opens the git clone line, which is copied whole, and closes it again');

  await page.click('#listing a >> text=src');
  await page.waitForURL(`${link}/files/src`);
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

  await go(page, `${link}/files/docs/a%20b.md`);
  assert.match(await page.textContent('#rendered'), /Spaced name/);
  await go(page, `${link}/files/data/big.bin`);
  await page.waitForSelector('#binary');
  assert.equal((await verdict(page)).state, 'verified');
  const resp = await page.request.get(`${link}/raw/data/big.bin`);
  assert.equal(resp.headers()['content-type'], 'application/octet-stream');
  assert.match(resp.headers()['content-disposition'], /^attachment/);
  assert.equal((await resp.body()).length, big.length);
  await go(page, `${link}/files/link`);
  assert.match(await page.textContent('#symlink'), /README\.md/);
  ok('escaped names, a file with no preview as an attachment, symlinks');

  // --- Pictures: only from bytes the browser checked, never run, never by URL.
  for (const at of [(p) => `${link}/files/${p}`, (p) => `${mine.own}#/${p}`]) {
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
      const r = await fetch(`${link}/raw/${t}`);
      assert.match(r.headers.get('content-type'), /^text\/plain/);
      assert.strictEqual(r.headers.get('x-content-type-options'), 'nosniff');
    }
  }
  ok('an SVG is a picture whose script never runs, HTML is its source, a false PNG is no picture; raw is text/plain with nosniff');

  await page.route(`${link}/files/src`, async (route) => {
    const r = await route.fetch();
    const was = await r.text();
    const body = was.replace(/<li [^>]*data-name="main\.rs".*?<\/li>/s, '');
    assert.notStrictEqual(body, was);
    await route.fulfill({ response: r, body });
  });
  await go(page, `${link}/files/src`);
  v = await verdict(page);
  assert.equal(v.state, 'failed');
  assert.match(v.problem, /different entries/);
  await page.unroute(`${link}/files/src`);
  ok('a listing that leaves out a file fails the check');

  // --- The owner's page: everything opened here, nothing named in a request
  const from = u.requests.length;
  await go(page, mine.own);
  assert.equal((await verdict(page)).state, 'verified');
  await page.waitForSelector('#listing[data-source="browser"]');
  assert.deepEqual(await names(), NAMES.filter((n) => n !== 'link'));
  assert.strictEqual(await page.textContent('#pin-title'), 'demo');
  assert.match(await page.textContent('#readme'), /Hello from a repository/);
  await page.click('#listing a >> text=src');
  await page.waitForFunction(() => location.hash === '#/src' && document.querySelector('#listing [data-name="main.rs"]'));
  await page.click('#listing a >> text=main.rs');
  await page.waitForSelector('#rendered[data-source="browser"]');
  assert.match(await page.textContent('#rendered'), /println!\("hi"\)/);
  assert.equal((await verdict(page)).state, 'verified');
  await go(page, `${mine.own}#/data/big.bin`);
  const [dl] = await Promise.all([page.waitForEvent('download'), page.click('#download-big')]);
  assert.equal(dl.suggestedFilename(), 'big.bin');
  assert.ok(Buffer.compare(fs.readFileSync(await dl.path()), big) === 0, 'downloaded bytes match');
  await go(page, mine.own);
  await verdict(page);
  assert.strictEqual(await page.textContent('#clone-url'), `kunai://${base.replace('http://', '')}/${mine.pin}`);
  assert(u.requests.length - from > 20);
  for (const w of ['main.rs', 'README', 'big.bin', 'demo']) assert(!u.requests.slice(from).some((r) => r.includes(w)), `${w} is in a request`);
  ok("the owner's folder: names, text and download only in the browser; no request holds a name");

  const other = await person(browser);
  await go(other.page, `${mine.own}#/src`);
  assert(await other.page.isVisible('#private-pin'));
  assert.equal((await fetch(`${base}${mine.own}/raw/src/main.rs`)).status, 403);
  ok('without a link a folder is private to anybody else');
  u.clean();
  other.clean();
});
