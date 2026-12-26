// An instance that asks for proof of work: the app does it, says so while it
// lasts, and goes on answering; and what it costs on a slower processor.
// Usage: node s11-work.cjs <base-url> [dark|light]
const { person, go, landed, kunai, folder, accessible, run, assert, path } = require('./lib.cjs');

const theme = process.argv[3] || 'dark';

run(`s11-work ${theme}`, async (browser, ok) => {
  const u = await person(browser, { theme, expected: /status of 428/ });
  const { page } = u;
  // Hold the work after its first piece until the page is looked at.
  await page.addInitScript(() => {
    const post = MessagePort.prototype.postMessage;
    window.held = [];
    MessagePort.prototype.postMessage = function (...a) { if (window.hold) window.held.push(() => post.apply(this, a)); else post.apply(this, a); };
  });
  const free = () => page.evaluate(() => { window.hold = false; window.held.splice(0).forEach((f) => f()); });
  // One time in 200 the first piece has the answer: then there is nothing to see.
  let seen = false;
  for (let i = 0; i < 4 && !seen; i++) {
    await go(page, '/');
    await page.evaluate(() => { window.hold = true; });
    await page.fill('#text', `pin ${i}\n`);
    await page.click('#publish');
    seen = await page.waitForFunction(() => window.held.length > 0, null, { timeout: 5000 }).then(() => true, () => false);
    if (!seen) await free();
  }
  assert(seen, 'the work is never under way');
  assert.match(await page.textContent('#panel[data-panel=work]'), /A moment of work first.*a little computing/);
  for (const [size, w] of [['', 1280], ['Phone', 390]]) {
    await page.setViewportSize({ width: w, height: 860 });
    await page.waitForTimeout(250);
    await accessible(page, `Work in ${theme} at ${w}`);
    if (process.env.KUNAI_SCREENS) await page.screenshot({ path: path.join(process.env.KUNAI_SCREENS, `Work${size}${theme === 'light' ? 'Light' : ''}.png`) });
  }
  await page.setViewportSize({ width: 1280, height: 860 });
  await free();
  await landed(page);
  // The account pin's own work, which comes after, is not spoken of.
  await page.waitForTimeout(1500);
  assert.strictEqual(await page.locator('[data-panel=work]').count(), 0);
  ok('it says that it works, at desktop and phone width, and pins when it is done');

  await go(page, '/');
  await page.setInputFiles('#dir', folder('nine', Object.fromEntries([...Array(9)].map((_, i) => [`f${i}.txt`, `${i} ${'x'.repeat(900)}\n`.repeat(1500)]))));
  await page.click('#publish');
  await landed(page, true, 60000);
  ok('a folder of several streams goes up with one piece of work');

  if (theme !== 'dark') return;
  const phone = await person(browser, { phone: true, theme, expected: /status of 428/ });
  await go(phone.page, '/');
  const cdp = await phone.page.context().newCDPSession(phone.page);
  for (const slower of [1, 4, 6]) {
    await cdp.send('Emulation.setCPUThrottlingRate', { rate: slower });
    const rate = await (await kunai(phone.page)).evaluate(async (k) => {
      const t = performance.now();
      let n = 0;
      while (performance.now() - t < 2000) { k.K.work_attempt('measure', 26, 1e9 + n, 20000); n += 20000; }
      return n / (performance.now() - t) * 1000;
    });
    const secs = (bits) => (2 ** bits / rate).toFixed(2);
    console.log(`     processor ${slower}x slower: ${Math.round(rate / 1000)} thousand tries a second; on average ${[16, 18, 20, 22].map((b) => `${b} bits ${secs(b)} s`).join(', ')}`);
  }
  // And one pin, all of it, on the slowest.
  await phone.page.fill('#text', 'from a phone\n');
  const t = Date.now();
  await phone.page.click('#publish');
  await landed(phone.page, true, 90000);
  console.log(`     a pin at 6x slower and 20 bits: ${((Date.now() - t) / 1000).toFixed(1)} s in all`);
  ok('a phone with a slow processor pins too');
});
