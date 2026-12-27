// The timestamp in Details: stamping from the app, what the instance reports
// for the owner and for a reader, and that no page asks another host.
// Two calendars and two sources of block headers run in this process.
// Usage: KUNAI_TEST_SKY=<port> node s14-stamp.cjs <base-url>
const http = require('http');
const { createHash } = require('crypto');
const { base, person, go, pin, details, newVersion, accessible, run, assert } = require('./lib.cjs');

const PORT = Number(process.env.KUNAI_TEST_SKY);
const HEIGHT = 900123;
const TIME = 1777896000; // 2026-05-04 12:00 UTC
const sha = (b) => createHash('sha256').update(b).digest();
const varint = (n) => { const out = []; do { out.push((n & 127) | (n > 127 ? 128 : 0)); n = Math.floor(n / 128); } while (n); return Buffer.from(out); };
const sized = (b) => Buffer.concat([varint(b.length), b]);

const sent = [];
let up = true;
let root = null; // of the one block, once there is one
const header = () => Buffer.concat([Buffer.alloc(36, 7), root, Buffer.from(new Uint32Array([TIME, 0, 0]).buffer)]);
const hash = () => sha(sha(header())).reverse().toString('hex');
const servers = [0, 1, 2, 3].map((i) => http.createServer(async (rq, rs) => {
  const chunks = [];
  for await (const c of rq) chunks.push(c);
  const body = Buffer.concat(chunks);
  if (rq.method === 'POST') sent.push(body);
  const [, what, of] = rq.url.split('/');
  if (!up) return rs.writeHead(503).end();
  if (what === 'digest') {
    return rs.end(Buffer.concat([Buffer.from('0083dfe30d2ef90c8e', 'hex'), sized(sized(Buffer.from(`http://127.0.0.1:${PORT + i}`)))]));
  }
  if (what === 'timestamp' && root && of === root.toString('hex')) {
    return rs.end(Buffer.concat([Buffer.from('000588960d73d71901', 'hex'), sized(varint(HEIGHT))]));
  }
  if (root && what === 'block-height') return rs.end(hash());
  if (root && what === 'block') return rs.end(header().toString('hex'));
  return rs.writeHead(404).end();
}).listen(PORT + i, '127.0.0.1'));

run('s14-stamp', async (browser, ok) => {
  await Promise.all(servers.map((s) => s.listening || new Promise((r) => { s.once('listening', r); })));
  const a = await person(browser, { signedIn: true, expected: /502|Not stamped|calendar/ });
  const p = await pin(a.page, 'plan.md', '# the plan\n');
  await go(a.page, p.own);
  await details(a.page);
  await a.page.waitForSelector('#stamp:not([hidden])');
  assert.strictEqual(await a.page.isVisible('#stamped'), false);
  assert.strictEqual(sent.length, 0);
  ok('a version without a proof has no row, and its owner "Stamp this version"');

  up = false;
  await a.page.click('#stamp');
  await a.page.waitForSelector('#stamp:has-text("Not stamped: ")');
  assert.strictEqual(await a.page.isVisible('#stamped'), false);
  up = true;
  sent.length = 0;
  ok('without a calendar it says so, and can be pressed again');

  await a.page.click('#stamp');
  await a.page.waitForSelector('#stamped:not([hidden])');
  assert.strictEqual(await a.page.textContent('#existed'), 'Timestamp pending');
  assert.strictEqual(await a.page.isVisible('#stamp'), false);
  const today = await a.page.textContent('#author-says time');
  assert.match(await a.page.textContent('#author-says'), /^Author says /);
  assert.strictEqual(await a.page.textContent('#proof-command'), `kunai proof ${p.pin} --version 1`);
  assert.deepStrictEqual(sent.map((b) => b.length), [32, 32]);
  assert(sent[0].equals(sent[1]));
  ok('it is pending, and each calendar got 32 bytes');

  const r = await person(browser);
  await go(r.page, p.link);
  await details(r.page).catch(() => {});
  if (!(await r.page.isVisible('#stamped'))) await r.page.click('#details-toggle');
  assert.strictEqual(await r.page.textContent('#existed'), 'Timestamp pending');

  [root] = sent;
  for (let i = 0; ; i++) {
    const h = (await (await fetch(p.link)).headers).get('kunai-timestamp');
    if (h === `complete; block=${HEIGHT}; time=${TIME}`) break;
    assert(i < 60, h);
    await new Promise((x) => { setTimeout(x, 250); });
  }
  for (const [who, to] of [[a, p.own], [r, p.link]]) {
    await go(who.page, to);
    if (!(await who.page.isVisible('#stamped'))) await who.page.click('#details-toggle');
    await who.page.waitForSelector('#existed time');
    assert.match(await who.page.textContent('#existed'), /^Existed by .*2026.*block 900123$|^Existed by .*May.*block 900123$/);
    assert.strictEqual(await who.page.getAttribute('#existed time', 'datetime').then((t) => new Date(t.replace(' UTC', 'Z').replace(' ', 'T')).getTime() / 1000), TIME);
    assert.strictEqual(await who.page.textContent('#author-says time'), today);
    const all = await who.page.textContent('#stamped');
    assert(all.includes('This is what the instance reports. To check it: kunai proof '), all);
    assert(!/original|first|owner|copied|authorship/i.test(all), all);
    await accessible(who.page);
  }
  assert.strictEqual(await r.page.locator('#stamp').count(), 0);
  if (process.env.KUNAI_SHOT) for (const [n, w] of [['owner', a], ['reader', r]]) await w.page.screenshot({ path: `${process.env.KUNAI_SHOT}-${n}.png` });
  ok('once Bitcoin has it, owner and reader see "Existed by", the block and the command that checks it');

  await newVersion(a.page, p.pin, '# the plan, again\n');
  await go(a.page, p.own);
  await details(a.page);
  await a.page.waitForSelector('#stamp:not([hidden])');
  assert.strictEqual(await a.page.isVisible('#stamped'), false);
  await go(a.page, `${p.own}/v/1`);
  await details(a.page);
  await a.page.waitForSelector('#existed time');
  ok('a proof is of one version');

  const s = await person(browser, { phone: true, viewport: { width: 390, height: 844 } });
  await go(s.page, `${p.link}/v/1`);
  await s.page.click('[data-do="sheet-versions"]');
  await s.page.waitForSelector('#details', { state: 'visible' });
  if (process.env.KUNAI_SHOT) await s.page.screenshot({ path: `${process.env.KUNAI_SHOT}-phone.png` });
  assert(await s.page.isVisible('#existed'), 'the row on a phone');
  ok('a phone has the row too');

  for (const x of [a, r, s]) x.clean();
  assert(a.requests.length > 10);
  ok('no page asked another host');
  servers.forEach((x) => { x.close(); x.closeAllConnections(); });
});
