// Iteration 2, milestone 0, in a real browser:
//  1. the browser remembers the head sequence it just wrote (publish, new
//     version), not only those it read;
//  2. a rolled-back head is refused unless the reader confirms, and the
//     confirmation names the sequence accepted and the one abandoned.
// Usage: node m0-rollback.cjs <base-url>
const { base, person, go, pin: publish, newVersion, verdict, seen, run, assert } = require('./lib.cjs');

run('m0-rollback', async (browser, ok) => {
  const { page, clean } = await person(browser);
  const { pin } = await publish(page, 'note.md', 'version one\n', { share: false });
  assert.strictEqual(await seen(page, pin), '1');
  ok('publishing a new pin records head sequence 1');
  const old = Buffer.from(await (await fetch(`${base}/api/v1/ipns/${pin}`)).arrayBuffer());
  const info1 = await (await fetch(`${base}/api/v1/pins/${pin}`)).json();
  const oldHead = Buffer.from(await (await fetch(`${base}/api/v1/blocks/${info1.head}`)).arrayBuffer());
  await newVersion(page, pin, 'version two\n');
  assert.strictEqual(await seen(page, pin), '2');
  ok('publishing a new version records head sequence 2');

  const { pin: ppin } = await publish(page, 'secret.md', 'secret\n');
  await newVersion(page, ppin, 'secret two\n');

  // --- A rolled-back head: refused unless confirmed.
  await page.route(`**/api/v1/ipns/${pin}`, (r) => r.fulfill({ status: 200, contentType: 'application/vnd.ipfs.ipns-record', body: old }));
  let message = '';
  page.once('dialog', (d) => { message = d.message(); d.dismiss(); });
  await go(page, `/p/${pin}`);
  let v = await verdict(page);
  assert.strictEqual(v.state, 'failed');
  assert.match(v.problem, /rollback/i);
  assert.match(message, /sequence 1/);
  assert.match(message, /sequence 2/);
  assert.match(message, /lost on this instance/i);
  assert.strictEqual(await seen(page, pin), '2', 'declining keeps the remembered sequence');
  ok('declining the confirmation refuses the rolled-back head');

  // What a restored instance serves: the old head record, and version 1 as the latest.
  await page.route(`**/api/v1/blocks/${info1.head}`, (r) => r.fulfill({ status: 200, contentType: 'application/vnd.ipld.raw', body: oldHead }));
  page.once('dialog', (d) => d.accept());
  await go(page, `/p/${pin}/v/1`);
  v = await verdict(page);
  assert.strictEqual(v.state, 'verified', v.problem);
  assert.strictEqual(await seen(page, pin), '1', 'accepting resets the remembered sequence for this pin');
  assert.strictEqual(await seen(page, ppin), '2', 'other pins keep theirs');
  ok('accepting resets the remembered sequence for that pin only');

  let asked = false;
  page.once('dialog', (d) => { asked = true; d.dismiss(); });
  await go(page, `/p/${pin}/v/1`);
  assert.strictEqual((await verdict(page)).state, 'verified');
  assert(!asked, 'no second confirmation');
  ok('after accepting, the restored state verifies without asking again');
  clean();
});
