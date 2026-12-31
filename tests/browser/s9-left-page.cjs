// A page is left while its list of pins is on its way to the server, and the
// next page writes the list too: the server refuses the later one, the app
// merges, and no pin is missing. Also that `clean` in lib.cjs lets only such
// a refusal pass.
// Usage: node s9-left-page.cjs <base-url>
const { person, go, pin: publish, run, base, assert } = require('./lib.cjs');

run('s9-left-page', async (browser, ok) => {
  const A = await person(browser, { signedIn: true });
  const answers = [];
  A.page.on('response', (r) => { if (r.url() === `${base}/api/v1/publish`) answers.push(r.status()); });
  let n = 0;
  let held = null;
  await A.ctx.route('**/api/v1/publish', async (r) => {
    n++;
    if (n === 4) { held = r.request(); return; } // the list with the second pin
    if (n === 5) {
      const late = await fetch(held.url(), { method: 'POST', headers: { 'content-type': held.headers()['content-type'] }, body: held.postDataBuffer() });
      assert.strictEqual(late.status, 200);
    }
    await r.continue();
  });
  const names = ['one.md', 'two.md', 'three.md'];
  for (const name of names) {
    await publish(A.page, name, `# ${name}\n`, { share: false });
    await A.page.waitForTimeout(1500);
  }
  await go(A.page, '/pins');
  await A.page.waitForFunction(() => document.querySelectorAll('#pinlist li:not(.wait)').length === 3);
  const list = await A.page.textContent('#pinlist');
  assert(answers.includes(409), `the pages did not meet: ${answers}`);
  assert(names.every((x) => list.includes(x)), list);
  await A.clean();
  ok('a list that two pages wrote at once is merged, and no pin is missing');

  // Seen all it wants while the list is still on its way for the second time.
  const D = await person(browser, { signedIn: true });
  let first = true;
  await D.ctx.route('**/api/v1/publish', async (r) => {
    if (first) { first = false; return r.fulfill({ status: 409, contentType: 'application/json', body: '{"error":"conflict","message":"x"}' }); }
    await new Promise((later) => setTimeout(later, 1000));
    return r.fulfill({ status: 200, contentType: 'application/json', body: '{}' });
  });
  const post = () => fetch('/api/v1/publish', { method: 'POST', body: 'x' });
  await D.page.evaluate(post);
  const again = D.page.evaluate(post);
  await D.clean();
  await again;
  ok('a refusal is forgiven when the second try is only late');

  // A refusal that nothing follows, and one of another address.
  const B = await person(browser, { signedIn: true });
  await B.ctx.route('**/api/v1/publish', (r) => r.fulfill({ status: 409, contentType: 'application/json', body: '{"error":"conflict","message":"x"}' }));
  await B.page.evaluate(() => fetch('/api/v1/publish', { method: 'POST', body: 'x' }));
  await assert.rejects(B.clean(), /not made again/);
  const C = await person(browser);
  await C.ctx.route('**/api/v1/stage', (r) => r.fulfill({ status: 409, contentType: 'application/json', body: '{}' }));
  await go(C.page, '/about');
  await C.page.evaluate(() => fetch('/api/v1/stage', { method: 'POST', body: 'x' }));
  await C.page.waitForTimeout(200);
  await assert.rejects(C.clean(), /status of 409/);
  ok('any other refusal still fails a test');
});
