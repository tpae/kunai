// Files and folders dropped on the page from outside the browser: real drag
// events, sent as the system sends them, not a file input filled in.
// Usage: node s5-drop.cjs <base-url>
const { base, person, go, cli, folder, accessible, run, assert, fs, path } = require('./lib.cjs');

run('s5-drop', async (browser, ok) => {
  const { page, ctx } = await person(browser);
  const cdp = await ctx.newCDPSession(page);
  const drag = async (type, files, [x, y]) => cdp.send('Input.dispatchDragEvent', { type, x, y, data: { items: [], files, dragOperationsMask: 1 } });
  /// Drag `files` over the middle of `where`, and let go unless told not to.
  const drop = async (files, where = '#text', letGo = true) => {
    const b = await page.locator(where).first().boundingBox();
    const at = [b.x + b.width / 2, b.y + b.height / 2];
    await drag('dragEnter', files, at);
    await drag('dragOver', files, at);
    if (letGo) await drag('drop', files, at);
  };
  const dir = folder('demo', { 'README.md': '# Demo\n', 'src/main.rs': 'fn main() {}\n', 'src/deep/x.txt': 'deep\n', 'node_modules/x/index.js': '1\n' });
  const loose = folder('loose', { 'notes.md': '# Dropped notes\n', 'data.bin': Buffer.from([0, 1, 2, 3]), 'b.txt': 'b\n' });
  const at = (n) => path.join(loose, n);
  const chosen = async () => (await page.textContent('.folderbar .count')).trim();

  // The first drop on a fresh page: nothing the drop needs is loaded yet.
  await go(page, '/');
  await drop([at('notes.md')], '#text', false);
  assert(await page.locator('#main.dropping').count(), 'the page does not show that it takes the file');
  await drop([at('notes.md')]);
  await page.waitForFunction(() => document.querySelector('#text').value === '# Dropped notes\n');
  assert.strictEqual(await page.inputValue('#fname'), 'notes.md');
  assert.strictEqual(await page.locator('#main.dropping').count(), 0);
  ok('a text file dropped on a fresh page is in the editor, under its name');

  await go(page, '/');
  await drop([dir]);
  await page.waitForSelector('#folder .picks');
  assert.strictEqual(await page.inputValue('#fname'), 'demo');
  assert.strictEqual(await chosen(), '3 files selected');
  await page.click('#publish');
  await page.waitForSelector('#share-link[data-status="live"]');
  const link = await page.getAttribute('#share-link', 'href');
  const out = path.join(fs.mkdtempSync(path.join(path.dirname(loose), 'out-')), 'copy');
  cli(['get', link, '-o', out]);
  assert.strictEqual(fs.readFileSync(path.join(out, 'src/deep/x.txt'), 'utf8'), 'deep\n');
  ok('a folder dropped on a fresh page opens in the chooser, and is pinned whole, folders inside it too');

  await go(page, '/');
  await drop([at('data.bin')]);
  await page.waitForSelector('#folder .picks');
  assert.strictEqual(await page.inputValue('#fname'), 'data.bin');
  await go(page, '/');
  await drop([at('notes.md'), at('b.txt'), dir]);
  await page.waitForSelector('#folder .picks');
  assert.strictEqual(await chosen(), '5 files selected');
  ok('so do a file that is not text, and several files with a folder');

  fs.mkdirSync(at('empty'));
  await go(page, '/');
  await drop([at('empty')]);
  await page.waitForSelector('#note[data-note="unread"]');
  ok('an empty folder says so instead of doing nothing');

  // A folder that takes a while says so at once, counts, and can be called off.
  const many = folder('many', Object.fromEntries([...Array(3000).keys()].map((i) => [`d${i % 30}/f${i}.txt`, `${i}\n`])));
  const slow = () => page.evaluate(() => { // a slow disk: every file takes 40 ms
    const f = DataTransferItem.prototype.webkitGetAsEntry;
    const late = (e) => ({
      name: e.name,
      isFile: e.isFile,
      isDirectory: e.isDirectory,
      file: (yes, no) => e.file((x) => setTimeout(yes, 40, x), no),
      createReader: () => { const d = e.createReader(); return { readEntries: (yes, no) => d.readEntries((l) => yes(l.map(late)), no) }; },
    });
    DataTransferItem.prototype.webkitGetAsEntry = function () { return late(f.call(this)); };
  });
  await go(page, '/');
  await page.fill('#text', 'a draft');
  await slow();
  await drop([many]);
  await page.waitForSelector('#reading', { timeout: 1000 });
  assert((await page.textContent('#reading [role="status"]')).includes('Reading many'));
  assert(await page.isDisabled('#publish'), 'something can be pinned meanwhile');
  await page.waitForFunction(() => /^[\d,]+ files$/.test(document.querySelector('#reading .sofar').textContent));
  await accessible(page, 'Reading');
  if (process.env.KUNAI_SCREENS) await page.screenshot({ path: path.join(process.env.KUNAI_SCREENS, 'reading.png') });
  await page.click('#stop-reading');
  assert.strictEqual(await page.inputValue('#text'), 'a draft');
  assert(await page.isVisible('#text') && await page.isEnabled('#publish'));
  await page.waitForTimeout(1500);
  assert.strictEqual(await page.locator('#folder .picks').count(), 0, 'a cancelled folder came back');
  await drop([many]);
  await page.waitForSelector('#folder .picks');
  assert.strictEqual(await chosen(), '3,000 files selected');
  assert.strictEqual(await page.locator('#reading').count(), 0);
  assert(await page.isEnabled('#publish'));
  ok('a folder that takes a while shows that it is being read, counts its files, and can be cancelled without losing the draft');

  // Beside the editor a browser would open the file in place of the page.
  await go(page, '/');
  await page.fill('#text', 'a draft');
  await drop([at('b.txt')], 'nav.side');
  await page.waitForTimeout(500);
  assert.strictEqual(page.url(), `${base}/`);
  assert.strictEqual(await page.inputValue('#text'), 'a draft');
  ok('a file dropped beside the editor does not take the page and its draft away');
});
