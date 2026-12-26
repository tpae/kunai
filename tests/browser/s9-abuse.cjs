// What the app says and offers about pins without an account, reports, and
// removal by the instance.
// Usage: node s9-abuse.cjs <base-url>
const { execFileSync } = require('child_process');
const { base, person, go, pin: publish, text, accessible, run, assert } = require('./lib.cjs');

const op = (...args) => execFileSync('target/debug/kunai-server', args, { encoding: 'utf8', env: { ...process.env, KUNAI_DATA: process.env.KUNAI_TEST_DATA, KUNAI_PUBLIC_URL: base, RUST_LOG: 'warn' } });

run('s9-abuse', async (browser, ok) => {
  const A = await person(browser);
  const B = await person(browser);
  const { page } = A;

  const one = await publish(page, 'a.txt', 'the first');
  assert.match(await page.textContent('#keep-words'), /^Kept until \d{4}-\d\d-\d\d, and only this browser can edit it\.$/);
  await page.click('#keep-open');
  assert.match(await page.textContent('#keep-ways'), /into your account.*unless somebody opens it through a link/s);
  await accessible(page, 'the notice');
  await Promise.all([page.waitForEvent('download'), page.click('#keep-file')]);
  await page.waitForFunction(() => /It stays/.test(document.querySelector('#keep-words').textContent));
  assert.ok(op('owned', one.pin).includes(one.pin));
  assert.match(op('owned', one.pin), /account/);
  ok('after publishing, the page says until when a pin without an account stays, and keeping the key keeps it');

  const next = await publish(page, 'a2.txt', 'the next');
  assert.match(await page.textContent('#keep-it'), /^Kept until [\d-]+\.Add it to my account$/);
  await page.click('#claim-pin');
  await page.waitForFunction(() => /It stays/.test(document.querySelector('#keep-words').textContent));
  assert.match(op('owned', next.pin), /account/);
  ok('with the key kept elsewhere only the day and one link are left');

  const two = await publish(page, 'b.txt', 'the second');
  await go(B.page, two.link);
  assert.strictEqual(await B.page.getAttribute('#report', 'href'), '/report');
  await go(B.page, '/report');
  await accessible(B.page, 'the report form');
  await B.page.fill('[name=link]', two.link);
  await B.page.fill('[name=reason]', 'It is spam <b>');
  await B.page.click('form.report button');
  await B.page.waitForFunction(() => !document.querySelector('form.report'));
  await accessible(B.page, 'after a report');
  const list = op('report', 'list');
  assert.ok(list.includes(two.link) && list.includes('It is spam <b>'), list);
  op('report', 'close', '1');
  ok('a link can be reported from its page, and the report reaches the operator');

  op('remove', two.pin, '--reason', 'spam');
  await B.page.goto(two.link);
  assert.match(await text(two.link).catch((e) => String(e)), /removed by the instance|410/);
  assert.match(await B.page.textContent('main'), /the instance removed it/);
  await go(page, two.own);
  assert.match(await page.textContent('main'), /the instance removed it. Its owner is told the same/);
  await page.waitForFunction((p) => !document.querySelector(`a[href="/p/${p}"]`), two.pin);
  assert.ok(await page.locator(`a[href="/p/${one.pin}"]`).count());
  ok('a visitor and the owner read that the instance removed it');

  A.clean();
  // The form sends the link it is about, and nothing else does.
  assert.deepStrictEqual(B.bad, []);
});
