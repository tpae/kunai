// Many blocks in one request: how the app reads the list of pins, what it
// keeps of the answers, and that it checks each block of them.
// Usage: node s12-together.cjs <base-url>
const { base, person, go, pin, run, assert } = require('./lib.cjs');

const part = (page, name) => page.evaluateHandle((n) => import(document.querySelector('script[type=module]').src.replace(/app\.js$/, n)), name);
const all = async (page) => (await part(page, 'book.js')).evaluate((b) => b.all().then((l) => l.rows.length));
const kept = (page) => page.evaluate(async () => (await caches.has('kunai-blocks') ? (await (await caches.open('kunai-blocks')).keys()).length : -1));

run('s12-together', async (browser, ok) => {
  const a = await person(browser, { signedIn: true });
  await pin(a.page, 'first.md', '# first\n');
  await (await part(a.page, 'book.js')).evaluate(async (b) => {
    const t = Math.floor(Date.now() / 1000) - 5000;
    await b.change(...Array.from({ length: 1200 }, (_, i) => ({ op: 'put', row: { i: i + 10, name: `note ${i}`, kind: 'text', size: 100, n: 1, created: t + i, updated: t + i } })));
    await b.sync(true);
  });
  const seed = await (await part(a.page, 'kunai.js')).evaluate((k) => k.exportSeed());

  /// Another device with this key, and what it asks for.
  const device = async (expected) => {
    const p = await person(browser, { expected });
    p.asked = [];
    p.page.on('request', (r) => {
      const u = new URL(r.url());
      if (u.pathname === '/api/v1/blocks') p.asked.push(JSON.parse(r.postData()).cids.length);
      else if (u.pathname.startsWith('/ipfs/bafkrei')) p.asked.push(u.pathname.slice(6));
    });
    await go(p.page, '/signin');
    p.signIn = async () => {
      await p.page.setInputFiles('#seed-import', { name: 'k.txt', mimeType: 'text/plain', buffer: Buffer.from(seed) });
      await p.page.waitForURL(`${base}/pins`);
      await p.page.waitForSelector('html[data-ready]');
    };
    return p;
  };
  const b = await device();
  await b.signIn();
  assert.strictEqual(await all(b.page), 1201);
  const many = b.asked.filter((x) => typeof x === 'number');
  assert(many.length > 0 && many.reduce((n, x) => n + x, 0) >= 10, JSON.stringify(b.asked));
  // The root alone, then what it names.
  assert(b.asked.length <= 5, JSON.stringify(b.asked));
  ok(`the files of 1,201 pins are read in ${b.asked.length} requests`);

  await b.page.waitForFunction(async () => (await (await caches.open('kunai-blocks')).keys()).length >= 10);
  b.asked.length = 0;
  await go(b.page, '/pins');
  assert.strictEqual(await all(b.page), 1201);
  assert.deepStrictEqual(b.asked.filter((x) => typeof x === 'number'), [], 'asked again for what is kept');
  // Sealed, as they are in the store.
  const readable = await b.page.evaluate(async () => {
    const c = await caches.open('kunai-blocks');
    const texts = await Promise.all((await c.keys()).map(async (k) => new TextDecoder('latin1').decode(await (await c.match(k)).arrayBuffer())));
    return texts.some((t) => t.includes('note 1'));
  });
  assert.strictEqual(readable, false);
  ok('the next page has them from this browser, where they are kept sealed');

  await (await part(b.page, 'kunai.js')).evaluate((k) => k.signOut());
  assert.strictEqual(await kept(b.page), -1);
  await b.clean('the second device');
  ok('a browser that signed out keeps none');

  // One byte of each answer is wrong.
  const c = await device();
  let bent = 0;
  await c.page.route('**/api/v1/blocks', async (route) => {
    const got = await route.fetch();
    const body = Buffer.from(await got.body());
    body[body.length - 1] ^= 1;
    bent++;
    await route.fulfill({ response: got, body });
  });
  await c.signIn();
  assert.strictEqual(await all(c.page), 1201);
  assert(bent > 0 && c.asked.filter((x) => typeof x === 'string').length > 1, JSON.stringify(c.asked));
  const wrong = await c.page.evaluate(async () => {
    const cache = await caches.open('kunai-blocks');
    const { K } = await import(document.querySelector('script[type=module]').src.replace(/app\.js$/, 'kunai.js'));
    const out = [];
    for (const k of await cache.keys()) {
      const hash = [...new Uint8Array(await crypto.subtle.digest('SHA-256', await (await cache.match(k)).arrayBuffer()))];
      const abc = 'abcdefghijklmnopqrstuvwxyz234567';
      let [n, bits, text] = [0, 0, 'b'];
      for (const b of [1, 0x55, 0x12, 0x20, ...hash]) for (n = ((n << 8) | b) & 0xfff, bits += 8; bits >= 5; bits -= 5) text += abc[(n >> (bits - 5)) & 31];
      text += abc[(n << (5 - bits)) & 31];
      if (!new URL(k.url).pathname.endsWith(text)) out.push(k.url);
    }
    return K && out;
  });
  assert.deepStrictEqual(wrong, []);
  await c.clean('the third device');
  ok('a block that is not what its hash says is not taken from an answer nor kept: it is fetched on its own');
});
