// Blocks read from an address that is not the server's: where they come
// from, how many at a time, what a block that was changed does, and files
// too large for a browser. Usage: node s8-blocks.cjs <base-url>
const { base, person, go, verdict, publish, landed, pin, folder, accessible, cliFor, run, clipboard, assert, kunai } = require('./lib.cjs');

const AT = base.replace('localhost', '127.0.0.1');
const isBlock = (u) => u.startsWith(`${AT}/ipfs/`);

run('s8-blocks', async (browser, ok) => {
  const mid = require('crypto').randomBytes(9 * 1048536 + 5); // does not compress
  const huge = Buffer.alloc(101 * 1024 * 1024, 7);
  const dir = folder('model', { 'README.md': '# Weights\n', 'mid.bin': mid, "it's huge.bin": huge });

  const u = await person(browser, { blocksAt: AT, expected: /status of|Do not trust|hash/ });
  const { page } = u;
  // The owner's key also publishes from the terminal: too much for the page.
  await pin(page, 'first.md', '# first\n');
  const cli = await cliFor(page);
  const own = `/p/${cli('publish', dir).match(/\/p\/([a-z0-9]+)/)[1]}`;

  const seen = [];
  const when = [];
  page.on('request', (r) => { seen.push(r.url()); });
  page.on('requestfinished', (r) => { if (isBlock(r.url())) when.push(r.timing()); });
  await go(page, own);
  assert.equal((await verdict(page)).state, 'verified');
  await go(page, `${own}#/mid.bin`);
  assert.equal((await verdict(page)).state, 'verified');
  const blocks = seen.filter(isBlock);
  assert(blocks.length >= 11, `${blocks.length} blocks`);
  const atServer = seen.filter((x) => x.startsWith(`${base}/ipfs/`));
  // Records are CBOR, everything encrypted is raw.
  assert(atServer.every((x) => x.includes('/ipfs/bafyrei')), `the server was asked for ${atServer}`);
  // By the browser's own clock: its events come here in any order.
  const spans = when.filter((t) => t.responseEnd >= 0).map((t) => [t.startTime, t.startTime + t.responseEnd]);
  const most = Math.max(...spans.map(([at]) => spans.filter(([from, to]) => from <= at && at < to).length));
  assert(most > 1 && most <= 6, `${most} at a time`);
  ok(`the owner's page reads blocks from the block address, ${most} at a time; the server gives the records`);

  // The list of pins is read beside the page: all of it shares the six.
  // Each tenth block is refused once and asked for again.
  const several = await (await kunai(page)).evaluate(async ({ getBlock }) => {
    const real = window.fetch;
    const busy = new Set(['b0', 'b10', 'b20', 'b30']);
    let n = 0;
    let most = 0;
    window.fetch = async (url) => {
      most = Math.max(most, ++n);
      await new Promise((done) => setTimeout(done, 20));
      n--;
      return busy.delete(url.split('/').pop()) ? new Response('', { status: 503 }) : new Response('x');
    };
    try {
      const read = await Promise.all(Array.from({ length: 40 }, (_, i) => getBlock(`b${i}`)));
      return { most, read: read.length };
    } finally { window.fetch = real; }
  });
  assert.deepStrictEqual(several, { most: 6, read: 40 });
  ok('several readers in one page share the six');

  seen.length = 0;
  await go(page, `${own}#/${encodeURIComponent("it's huge.bin")}`);
  await page.waitForSelector('#too-large');
  assert.equal((await verdict(page)).state, 'verified');
  assert.strictEqual(await page.textContent('#pin-title'), "it's huge.bin");
  assert.match(await page.textContent('#too-large'), /^106 MB/);
  const line = await page.textContent('#get-line');
  assert.strictEqual(line, `kunai get '${base}${own}/files/it%27s%20huge.bin' -o 'it'\\''s huge.bin'`.replace('%27', line.includes('%27') ? '%27' : "'\\''"));
  await page.click('#copy-get');
  assert.strictEqual(await clipboard(page), line);
  assert(seen.length < 30 && !(await page.locator('#download').count()));
  await accessible(page, 'a file too large for the page');
  ok("a file too large for the browser: its name, its size and the command, and none of its pieces are fetched");

  const link = cli('share', `${base}${own}`).trim().split('\n').pop().match(/https?:\S+/)[0];
  const r = await person(browser, { blocksAt: AT });
  await go(r.page, `${link}/files/${encodeURIComponent('mid.bin')}`);
  assert.equal((await verdict(r.page)).state, 'verified');
  await r.page.waitForSelector('#too-large');
  assert.strictEqual(await r.page.textContent('#get-line'), `kunai get '${link}/files/mid.bin' -o 'mid.bin'`);
  assert.strictEqual(await r.page.locator('#download, #raw-link').count(), 0);
  await accessible(r.page, 'a large file at a link');
  await go(r.page, `${link}/files/README.md`);
  assert.equal((await verdict(r.page)).state, 'verified');
  assert(r.requests.some((x) => x.toString().startsWith(`${AT}/ipfs/`)));
  ok('at a share link the same, above what the server reads out for a link');
  r.clean('the reader');

  // One byte of one block is wrong, at the address and nowhere else.
  // A large one: a small one that the address lacks may share an object with
  // others, and is the server's to give.
  const sizes = await Promise.all(blocks.map(async (x) => Number((await fetch(x, { method: 'HEAD' })).headers.get('content-length'))));
  const bad = blocks.findLast((_, i) => sizes[i] > 65536);
  assert(bad, `blocks of ${sizes}`);
  await page.route(bad, async (route) => {
    const got = await route.fetch();
    const b = Buffer.from(await got.body());
    b[9] ^= 1;
    await route.fulfill({ response: got, body: b });
  });
  await go(page, `${own}#/mid.bin`);
  const v = await verdict(page);
  assert.equal(v.state, 'failed');
  assert.match(v.problem, /hash/);
  await page.unroute(bad);
  ok('a block that does not match its hash is refused');

  // The address has lost one; then it is slow to answer at all.
  await page.route(bad, (route) => route.fulfill({ status: 403, headers: { 'Access-Control-Allow-Origin': '*' }, body: 'AccessDenied' }));
  seen.length = 0;
  await go(page, `${own}#/mid.bin`);
  assert.equal((await verdict(page)).state, 'failed');
  assert(seen.includes(bad.replace(AT, base)), 'the server was not asked why');
  await page.unroute(bad);
  const small = blocks.findLast((x, i) => sizes[i] <= 65536 && x.includes('/bafkrei'));
  await page.route(small, (route) => route.fulfill({ status: 403, headers: { 'Access-Control-Allow-Origin': '*' }, body: 'AccessDenied' }));
  seen.length = 0;
  await go(page, `${own}#/mid.bin`);
  assert.equal((await verdict(page)).state, 'verified');
  assert(seen.includes(small.replace(AT, base)), 'the server was not asked for a small block');
  await page.unroute(small);
  let failures = 2;
  await page.route(bad, (route) => (failures-- > 0 ? route.fulfill({ status: 503, headers: { 'Access-Control-Allow-Origin': '*' }, body: '' }) : route.continue()));
  await go(page, `${own}#/mid.bin`);
  assert.equal((await verdict(page)).state, 'verified');
  ok('a large block missing at the address: the server is asked why; a small one it gives; a 503 is tried again');
  u.clean('the owner');
});
