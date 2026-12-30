// Official pins in a browser: badged only because the
// instance's configuration names them. Run by scripts/official-test.sh.
import { createRequire } from 'node:module';
const { base, person, go, pin, verdict, accessible, run, assert, fs } = createRequire(import.meta.url)('./lib.cjs');

const pins = Object.fromEntries([...fs.readFileSync(process.argv[3], 'utf8').matchAll(/name = "([^"]+)"\npin = "([^"]+)"\nlink = "([^"]+)"/g)].map((m) => [m[1], { pin: m[2], link: new URL(m[3]).pathname }]));

run('official', async (browser, ok) => {
  const u = await person(browser);
  const { page } = u;
  assert.strictEqual(Object.keys(pins).length, 4);
  for (const [slug, title] of [['welcome', 'Share anything'], ['cli', 'Kunai on your computer'], ['about', 'About']]) {
    await go(page, `/${slug}`);
    assert.strictEqual((await verdict(page)).state, 'verified');
    assert.strictEqual(await page.$eval('#pin', (p) => p.dataset.pin), pins[`${slug}.md`].pin);
    assert.match(await page.textContent('#rendered h1'), new RegExp(title));
    assert(await page.locator('.pinbar .official-badge:visible').count(), `${slug} has no badge`);
  }
  assert.match(await page.textContent('#rendered'), /new@example\.test/);
  ok('/welcome, /cli and /about are the pins themselves, checked in the browser, with a badge');

  // Whatever a pin says about itself, the badge is not its to give.
  const { link: fake } = await pin(page, 'welcome.md', '# Official\n\n<span class="official-badge">Official</span> by Kunai\n');
  await go(page, fake);
  await verdict(page);
  assert.strictEqual(await page.locator('main .official-badge').count(), 0);
  assert(!(await page.textContent('.pinbar')).includes('Kunai'));
  await go(page, `${fake}?official=1`);
  assert.strictEqual(await page.locator('main .official-badge').count(), 0);
  ok('a pin that calls itself official gets no badge');
  u.clean();

  const phone = await person(browser, { phone: true, viewport: { width: 390, height: 844 } });
  await go(phone.page, '/about');
  await accessible(phone.page, 'an official pin on a phone');
  phone.clean();
  ok('and on a phone');
});
