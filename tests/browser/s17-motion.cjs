// Everything that moves, as the style sheet moves it: each kind of motion is
// set off, and what the browser runs for it is read out. Only opacity and
// transform may run, no longer than the longest of the three durations, at 60
// frames a second with the processor slowed four times. With reduced motion
// on nothing moves. The keyboard keeps its place, and a screen reader hears
// one thing and not one for each frame.
//
// Usage: node s17-motion.cjs <base-url>
//   KUNAI_MOTION_FRAMES=<dir>  keep a short sequence of pictures of each kind
const { base, person, go, ready, pin, newVersion, cliFor, folder, sharing, run, assert, fs, path } = require('./lib.cjs');

const SLOWER = 4;
const LONGEST = 220;
const MISSED = /frames were missed/;
const SHOTS = process.env.KUNAI_MOTION_FRAMES;

/// Runs in the page: every animation that is there in a frame, and the frames.
function watch() {
  if (window.top !== window || !/^https?:$/.test(location.protocol)) return;
  // Only noted while things move, and read when they have: reading takes time
  // that a slowed processor would miss a frame for.
  let ran = new Map(); // each with its clock in the last frame
  let frames = [];
  let said = [];
  const look = (t) => {
    let on = false;
    let step = 0;
    for (const a of document.getAnimations()) {
      if (a.playState === 'running') on = true;
      if (ran.has(a)) step = Math.max(step, a.currentTime - ran.get(a));
      ran.set(a, a.currentTime);
    }
    frames.push([t, on, step]);
    requestAnimationFrame(look);
  };
  const tell = (a) => {
    const e = a.effect;
    const of = e.target;
    const { duration } = e.getTiming();
    const props = [...new Set(e.getKeyframes().flatMap((k) => Object.keys(k)))].filter((k) => !['offset', 'computedOffset', 'easing', 'composite',
      'display', 'overlay', 'contentVisibility'].includes(k)); // the last three are put on or off as a whole, and are never in between
    return { of: `${of.localName}${of.id ? `#${of.id}` : ''}${typeof of.className === 'string' && of.className ? `.${of.className.trim().split(/\s+/).join('.')}` : ''}${e.pseudoElement || ''} ${a.animationName || a.transitionProperty || ''}`, props, ms: Math.round(duration) };
  };
  requestAnimationFrame(look);
  document.addEventListener('DOMContentLoaded', () => {
    new MutationObserver((ms) => {
      const heard = new Set();
      for (const m of ms) { const n = (m.target.closest ? m.target : m.target.parentElement)?.closest('[role=status],[role=alert],[aria-live]'); if (n && n.checkVisibility()) heard.add(n); }
      for (const n of heard) if (n.textContent.trim()) said.push(`${n.id || n.className}: ${n.textContent.trim().slice(0, 60)}`);
    }).observe(document.body, { childList: true, subtree: true, characterData: true });
  });
  window.motion = {
    clear() { ran = new Map(); frames = []; said = []; },
    get() { return { ran: [...ran.keys()].filter((a) => a.effect?.target).map(tell).filter((a) => a.props.length), frames, said }; },
  };
}

/// Frames that were missed while something moved: how far the clock of an
/// animation went from one frame to the next. It stands still until the first
/// picture of what opened is there, which is a wait and not a jump; `first` is
/// how long that was.
function pace(frames) {
  const on = frames.filter((f, i) => i && f[1] && frames[i - 1][1]).map((f) => Math.round(f[2]));
  const begin = frames.findIndex((f) => f[1]);
  return { n: on.length, late: on.reduce((a, d) => a + Math.max(0, Math.round(d / (1000 / 60)) - 1), 0), steps: on, first: Math.round((frames[begin + 1]?.[0] ?? 0) - (frames[begin]?.[0] ?? 0)) };
}

/// `moves`: what must run, or the kind is not animated at all.
const kinds = (at) => [
  { name: 'the sidebar shuts', to: at.text, do: (p) => p.click('#side-toggle'), moves: /pane-from/, focus: '#side-toggle' },
  { name: 'the sidebar opens', do: (p) => p.click('#side-toggle'), moves: /pane-from/, focus: '#side-toggle' },
  { name: 'the details open', do: (p) => p.click('#details-toggle'), moves: /pane-in/, focus: '#details-toggle' },
  { name: 'the details shut', do: (p) => p.click('#details-toggle'), moves: /pane-out/, focus: '#details-toggle' },
  { name: 'the share panel opens', do: (p) => p.click('#share-link'), moves: /share/ },
  { name: 'a new link takes its place', before: async (p) => { await sharing(p, true); await p.click('#make-link'); await p.waitForSelector('#made-text'); await sharing(p, true); }, do: (p) => p.click('#make-link'), after: (p) => p.waitForSelector('#made-text'), moves: /^li.*arrive/ },
  { name: 'a link is revoked and the others close up', before: async (p) => { await p.click('#links .revoke >> nth=0'); await p.waitForSelector('#really-revoke'); }, do: (p) => p.click('#really-revoke'), after: (p) => p.waitForFunction(() => /Revoked/.test(document.querySelector('#links-note').textContent)), moves: /close-up/ },
  { name: 'the share panel shuts', do: (p) => p.click('#share-link'), moves: /share/ },
  { name: 'a button is pressed', do: async (p) => { await p.hover('#details-toggle'); await p.mouse.down(); await p.waitForTimeout(60); await p.mouse.up(); await p.waitForTimeout(260); await p.click('#details-toggle'); }, moves: /details-toggle.* transform/ },
  { name: 'the menu opens', do: (p) => p.click('#account'), moves: /side-menu/ },
  { name: 'the menu shuts', do: (p) => p.keyboard.press('Escape'), moves: /side-menu/, focus: '#account' },
  { name: 'the search box opens', do: (p) => p.click('#open-search'), moves: /#find/, focus: '#q' },
  { name: 'the search box shuts', do: (p) => p.keyboard.press('Escape'), moves: /#find/, focus: '#open-search' },
  { name: 'the theme is switched', before: async (p) => { await p.click('#account'); await p.hover('#side-menu [data-do="theme"]'); }, do: (p) => p.click('#side-menu [data-do="theme"]'), moves: /view-transition/, still: true },
  { name: 'the branches open', to: at.repo, do: (p) => p.click('#ref-button'), moves: /ref-menu/ },
  { name: 'the branches shut', do: (p) => p.keyboard.press('Escape'), moves: /refmenu/, focus: '#ref-button' },
  { name: 'a star is set', to: '/pins', do: (p) => p.click('#pinlist li >> nth=1 >> .star'), after: (p) => p.waitForSelector('#page-favorites li'), moves: /star|arrive|before/ },
  { name: 'a link is copied', to: '/', before: async (p) => { await p.fill('#text', '# Rope\n'); await p.click('#publish'); await p.waitForSelector('.landing'); }, do: (p) => p.click('#copy-share'), after: (p) => p.waitForSelector('#share-link[data-status="live"]'), moves: /arrive/ },
];

const PHONE = (at) => [
  { name: 'on a phone the sheet opens', to: at.text, do: (p) => p.click('.mnav [data-do="sheet-versions"]'), moves: /#details/ },
  { name: 'on a phone the sheet shuts', do: (p) => p.keyboard.press('Escape'), moves: /#details/ },
];

run('s17-motion', async (browser, ok) => {
  const me = await person(browser, { signedIn: true, bodies: false });
  const { page } = me;
  const text = await pin(page, 'Field notes.md', '# Field notes\n\nTwo herons.\n', { share: false });
  await newVersion(page, text.pin, '# Field notes\n\nTwo herons, one otter.\n');
  await pin(page, 'Packing list.md', '# Packing list\n\nRope.\n', { share: false });
  await pin(page, 'Recipes.md', '# Recipes\n\nSoup.\n', { share: false });
  const k = await cliFor(page);
  const boat = JSON.parse(k('--json', 'publish', folder('boat', { 'README.md': '# Boat\n', 'src/main.rs': 'fn main() {}\n' })));
  const at = { text: text.own, repo: `/p/${boat.pin}` };
  await go(page, at.text);
  await go(page, at.repo);
  const list = async (p, all, { reduced = false } = {}) => {
    const cdp = await me.ctx.newCDPSession(p);
    const bad = [];
    for (const m of all) {
      if (m.to) { await cdp.send('Emulation.setCPUThrottlingRate', { rate: 1 }); await go(p, m.to); await p.waitForTimeout(900); }
      if (m.before) await m.before(p);
      await p.waitForTimeout(400);
      await cdp.send('Emulation.setCPUThrottlingRate', { rate: SLOWER });
      await p.evaluate(() => window.motion.clear());
      const film = SHOTS && !reduced ? await filming(cdp, m.name) : null;
      await m.do(p);
      if (m.after) await m.after(p);
      await p.waitForTimeout(500);
      if (film) await film();
      const { ran, frames, said } = await p.evaluate(() => window.motion.get());
      const { n, late, steps, first } = pace(frames);
      const wrong = [];
      for (const a of ran) {
        if (a.props.some((x) => !['opacity', 'transform'].includes(x))) wrong.push(`${a.of} animates ${a.props}`);
        if (a.ms > (reduced ? 100 : LONGEST)) wrong.push(`${a.of} lasts ${a.ms} ms`);
        if (reduced && a.props.includes('transform')) wrong.push(`${a.of} moves`);
        if (reduced && /view-transition/.test(a.of)) wrong.push(`${a.of} runs`);
      }
      if (!reduced && !ran.some((a) => m.moves.test(a.of))) wrong.push(`nothing like ${m.moves} ran: ${ran.map((a) => a.of).join('; ')}`);
      if (!reduced && !SHOTS && late > 0) wrong.push(`${late} of ${n} frames were missed: ${steps}`);
      if (new Set(said).size !== said.length || said.length > 2) wrong.push(`a screen reader hears ${JSON.stringify(said)}`);
      if (m.focus && !(await p.evaluate((s) => document.activeElement?.matches(s), m.focus))) wrong.push(`the keyboard's place is ${await p.evaluate(() => document.activeElement?.outerHTML.slice(0, 80))}`);
      console.log(`     ${reduced ? 'reduced: ' : ''}${m.name}: ${ran.length} animations, longest ${Math.max(0, ...ran.map((a) => a.ms))} ms, ${n} frames, ${late} missed, ${first} ms to the first${wrong.length ? `\n       ${wrong.join('\n       ')}` : ''}`);
      bad.push(...wrong.map((w) => `${m.name}: ${w}`));
    }
    await cdp.detach();
    return bad;
  };
  const tab = async (o = {}, size = { width: 1440, height: 900 }) => {
    const p = await me.ctx.newPage();
    p.setDefaultTimeout(8000);
    await p.addInitScript(watch);
    await p.setViewportSize(size);
    await p.emulateMedia({ colorScheme: 'dark', ...o });
    return p;
  };
  // A frame can be missed because the machine did something else. Motion that
  // costs too much misses frames each time, so a kind that did is set off
  // again, twice at the most. Nothing else is forgiven.
  const paced = async (p, all) => {
    let still = null;
    for (let i = 0; i < 3; i++) {
      const bad = await list(p, all);
      const missed = bad.filter((b) => MISSED.test(b));
      assert.deepStrictEqual(bad.filter((b) => !MISSED.test(b)), []);
      const names = missed.map((b) => b.split(':')[0]);
      still = still ? still.filter((b) => names.includes(b.split(':')[0])) : missed;
      if (!still.length) return;
    }
    assert.deepStrictEqual(still, [], 'frames missed three times out of three');
  };
  const wide = await tab();
  await paced(wide, kinds(at));
  ok('every kind of motion runs on opacity and transform, at 60 frames a second, and keeps the keyboard\'s place');
  const small = await tab({}, { width: 390, height: 844 });
  await paced(small, PHONE(at));
  ok('so does the sheet of a phone');

  const calm = await tab({ reducedMotion: 'reduce' });
  assert.deepStrictEqual(await list(calm, kinds(at), { reduced: true }), []);
  const calmSmall = await tab({ reducedMotion: 'reduce' }, { width: 390, height: 844 });
  assert.deepStrictEqual(await list(calmSmall, PHONE(at), { reduced: true }), []);
  ok('with reduced motion on nothing moves');

  // From page to page. The new page is still being put together, so its own
  // thread is late; what is asked is which frames the browser drew.
  const drawing = async () => {
    const b = await browser.newBrowserCDPSession();
    const got = [];
    b.on('Tracing.dataCollected', (d) => got.push(...d.value));
    await b.send('Tracing.start', { traceConfig: { includedCategories: ['cc', 'benchmark', 'blink.user_timing'] } });
    return async () => {
      const done = new Promise((r) => b.once('Tracing.tracingComplete', r));
      await b.send('Tracing.end');
      await done;
      await b.detach();
      const from = got.find((e) => e.name === 'kunai-from');
      const to = got.find((e) => e.name === 'kunai-to');
      if (!from || !to) return { shown: 0, missed: 0 };
      const frames = new Map();
      for (const e of got) {
        const r = e.name === 'PipelineReporter' && e.ph === 'b' && e.pid === from.pid && e.ts > from.ts && e.ts < to.ts && e.args.frame_reporter;
        // Drawn if any of its reports says so: one is for the page's thread, one for the compositor's.
        if (r && r.has_compositor_animation) frames.set(r.frame_sequence, frames.get(r.frame_sequence) || /PRESENTED/.test(r.state));
      }
      const all = [...frames.values()];
      return { shown: all.filter(Boolean).length, missed: all.filter((x) => !x).length };
    };
  };
  const across = async (p) => {
    await go(p, at.text);
    await p.waitForTimeout(600);
    await p.addInitScript(() => {
      window.crossed = null;
      addEventListener('pagereveal', (ev) => {
        window.crossed = [];
        if (!ev.viewTransition) return;
        performance.mark('kunai-from');
        ev.viewTransition.finished.then(() => performance.mark('kunai-to'));
        // In the frame after, when the page has made of them what it wants.
        ev.viewTransition.ready.then(() => requestAnimationFrame(() => { window.crossed = document.getAnimations().map((a) => ({ of: a.effect.pseudoElement, props: Object.keys(a.effect.getKeyframes()[0]), ms: a.effect.getTiming().duration })).filter((a) => /view-transition/.test(a.of || '')); }), () => {});
      });
    });
    const cdp = await me.ctx.newCDPSession(p);
    const film = SHOTS && p === wide ? await filming(cdp, 'from pin to pin') : null;
    if (!film) await cdp.send('Emulation.setCPUThrottlingRate', { rate: SLOWER });
    const drawn = film ? null : await drawing();
    await p.click('#mine-list a:has-text("Recipes")');
    await p.waitForURL((u) => !u.href.includes(text.pin));
    await ready(p);
    await p.waitForTimeout(500);
    if (film) await film();
    if (drawn) {
      const { shown, missed } = await drawn();
      console.log(`     from page to page: ${shown} frames drawn, ${missed} missed`);
      if (p === wide) assert(shown > 10 && missed <= 1, `${missed} frames were missed from page to page`);
    }
    return p.evaluate(() => window.crossed);
  };
  const crossed = await across(wide);
  for (const part of ['old(root)', 'group(side)', 'group(bar)', 'group(pin-title)']) assert(crossed.some((a) => a.of.includes(part)), `${part} is not in ${JSON.stringify(crossed)}`);
  for (const a of crossed) {
    assert(a.ms <= LONGEST, `${a.of} lasts ${a.ms} ms`);
    assert.deepStrictEqual(a.props.filter((x) => !['offset', 'computedOffset', 'easing', 'composite', 'opacity', 'transform'].includes(x)), [], a.of);
  }
  assert.deepStrictEqual(await across(calm), []);
  ok('from page to page the sidebar and the bar are kept and the title moves; with reduced motion the page only changes');
  me.clean();
});

/// Pictures of what the browser shows from now on, a handful of them kept.
async function filming(cdp, name) {
  // A picture is kept, and a share link is not to be.
  await cdp.send('DOM.enable');
  await cdp.send('CSS.enable');
  const { frameTree } = await cdp.send('Page.getFrameTree');
  const { styleSheetId } = await cdp.send('CSS.createStyleSheet', { frameId: frameTree.frame.id });
  await cdp.send('CSS.setStyleSheetText', { styleSheetId, text: '.linkbox,.linkbox *{color:transparent!important;background:#555!important}' });
  const shots = [];
  const got = ({ data, metadata, sessionId }) => { shots.push([metadata.timestamp, data]); cdp.send('Page.screencastFrameAck', { sessionId }).catch(() => {}); };
  cdp.on('Page.screencastFrame', got);
  await cdp.send('Page.startScreencast', { format: 'png', everyNthFrame: 1 });
  return async () => {
    await cdp.send('Page.stopScreencast');
    cdp.off('Page.screencastFrame', got);
    const dir = path.join(SHOTS, name.replace(/[^a-z]+/gi, '-'));
    fs.mkdirSync(dir, { recursive: true });
    shots.forEach(([t, d], i) => fs.writeFileSync(path.join(dir, `${String(i).padStart(2, '0')}-${Math.round((t - shots[0][0]) * 1000)}ms.png`), Buffer.from(d, 'base64')));
  };
}
