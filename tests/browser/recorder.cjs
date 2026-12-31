// What a person sees while a page loads: put into the page before any script
// of its own, and read out when it has settled. Not a test itself.
//
// Each animation frame it notes which elements can be seen, where they are and
// what they say, so that what comes, goes or moves after the first paint is
// known by name. Beside it, every change of the document is watched, painted
// or not, since a list that is built three times costs the same time either way.

/// Runs in the page. `readable` is the selector of what the page is for. With
/// `light` only the time is taken: looking at every element in each frame is
/// itself work, which a slowed processor does slowly.
function record({ readable, light }) {
  if (window.top !== window || !/^https?:$/.test(location.protocol)) return;
  if (light) {
    let at = null;
    const look = (t) => {
      const e = [...document.querySelectorAll(readable)].find((x) => (x.textContent.trim() || x.localName === 'textarea') && x.checkVisibility({ visibilityProperty: true }));
      let o = e ? 1 : 0;
      for (let x = e; x; x = x.parentElement) o *= Number(getComputedStyle(x).opacity);
      if (o >= 0.5) at = t; else requestAnimationFrame(look);
    };
    requestAnimationFrame(look);
    const paint = () => performance.getEntriesByName('first-paint')[0]?.startTime ?? null;
    window.readableAt = () => (at === null || paint() === null ? null : { paint: paint(), readable: Math.max(at, paint()) });
    return;
  }
  const samples = [];
  const changes = [];
  const shifts = [];
  const animations = new Map();
  const ids = new WeakMap();
  let next = 0;
  const id = (e) => { if (!ids.has(e)) ids.set(e, ++next); return ids.get(e); };
  /// A name that a person can find in the source.
  const call = (e) => {
    const own = (x) => `${x.localName}${x.id ? `#${x.id}` : ''}${typeof x.className === 'string' && x.className ? `.${x.className.trim().split(/\s+/).join('.')}` : ''}`;
    let near = e.parentElement;
    while (near && !near.id && near !== document.body) near = near.parentElement;
    return e.id || !near || near === document.body ? own(e) : `${near.id ? `#${near.id}` : near.localName} ${own(e)}`;
  };
  // What only stands in for something else may go when that is there.
  const standsIn = (e) => !!e.closest('.outline,.waiting');
  const strength = (e) => { let o = 1; for (let x = e; x; x = x.parentElement) o *= Number(getComputedStyle(x).opacity); return o; };
  const seen = (e, box) => box.width > 1 && box.height > 1 && box.bottom > 0 && box.right > 0 && box.top < innerHeight && box.left < innerWidth
    && e.checkVisibility({ visibilityProperty: true });

  // What comes in with the page itself is not put in by anybody.
  let parsing = true;
  const parsed = new Set();
  document.addEventListener('readystatechange', () => { if (parsing) { took(observer.takeRecords()); parsing = false; } });
  const took = (all) => {
    const t = performance.now();
    const batch = new Map();
    const note = (n, what, at) => { if (n.nodeType === 1 && !n.closest?.('head')) changes.push({ t, what, id: id(n), name: at ? `${call(at)} > ${n.localName}` : call(n), out: standsIn(n) || !!at?.closest?.('.outline,.waiting') }); };
    for (const m of all) {
      if (m.type === 'attributes') { note(m.target, m.target.hidden ? 'hide' : 'show'); continue; }
      if (!parsing) for (const n of m.addedNodes) note(n, 'add', m.target);
      for (const n of m.removedNodes) note(n, 'remove', m.target);
      if (m.target.matches?.('ul,ol') && !standsIn(m.target) && [...m.addedNodes].some((n) => n.nodeType === 1)) batch.set(m.target, true);
    }
    for (const list of batch.keys()) {
      // A list that comes with the page may come in two pieces: built once.
      if (parsing) { if (parsed.has(list)) continue; parsed.add(list); }
      changes.push({ t, what: 'list', id: id(list), name: call(list) });
    }
  };
  const observer = new MutationObserver(took);
  observer.observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ['hidden'] });
  try { new PerformanceObserver((l) => { for (const s of l.getEntries()) shifts.push({ t: s.startTime, value: s.value, of: s.sources.map((x) => (x.node ? call(x.node.nodeType === 1 ? x.node : x.node.parentElement) : '?')), rects: s.sources.map((x) => [x.previousRect, x.currentRect].map((r) => [r.x, r.y, r.width, r.height].map(Math.round).join()).join(' > ')) }); }).observe({ type: 'layout-shift', buffered: true }); } catch (_) { /* another browser */ }

  let readableAt = null;
  const frame = (t) => {
    if (document.body) {
      const now = new Map();
      for (const e of document.body.querySelectorAll('*:not(svg *):not(script):not(noscript)')) {
        const box = e.getBoundingClientRect();
        if (!seen(e, box)) continue;
        let words = '';
        for (const n of e.childNodes) if (n.nodeType === 3) words += n.data.trim();
        now.set(id(e), { name: call(e), box: [box.x, box.y, box.width, box.height].map(Math.round).join(' '), words, leaf: !e.childElementCount, out: standsIn(e) });
      }
      const text = [...document.querySelectorAll('#main h1')].filter((e) => e.checkVisibility({ visibilityProperty: true })).map((e) => e.textContent).join(' ');
      const shown = (s) => [...document.querySelectorAll(s)].some((e) => seen(e, e.getBoundingClientRect()));
      samples.push({ t, now, private: /This pin is private/.test(text), signedOut: shown('#to-signin') });
      if (readableAt === null && readable) {
        const e = [...document.querySelectorAll(readable)].find((x) => (x.textContent.trim() || x.localName === 'textarea') && seen(x, x.getBoundingClientRect()));
        if (e && strength(e) >= 0.5) readableAt = t;
      }
      for (const a of document.getAnimations()) {
        const props = new Set(a.transitionProperty ? [a.transitionProperty] : a.effect.getKeyframes().flatMap((k) => Object.keys(k)).filter((k) => !['offset', 'easing', 'composite', 'computedOffset'].includes(k)));
        const time = a.effect.getComputedTiming();
        const of = `${call(a.effect.target)}${a.effect.pseudoElement || ''} ${a.animationName || a.transitionProperty}`;
        animations.set(of, { of, props: [...props], ms: time.iterations === Infinity ? 'endless' : time.duration });
      }
    }
    requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);

  window.seenSoFar = () => {
    const paint = performance.getEntriesByName('first-paint')[0]?.startTime ?? 0;
    // The first frame that was painted is the last one begun before that.
    let from = 0;
    samples.forEach((s, i) => { if (s.t <= paint) from = i; });
    const painted = samples.slice(from);
    const looks = [];
    let was = null;
    const [came, went, moved] = [[], [], []];
    // Where a thing begins and how tall it is. Words may get longer to the
    // right, and a box that holds others may end lower when one is put under all of them.
    const place = (x) => { const [l, top, , h] = x.box.split(' '); return `${l} ${top} ${x.leaf ? h : ''}`; };
    const visible = new Map(); // id -> whether it was seen, gone
    const flips = new Set();
    for (const s of painted) {
      const key = [...s.now].map(([i, x]) => `${i} ${x.box} ${x.words}`).join('\n');
      if (looks.at(-1)?.key !== key) looks.push({ key, t: s.t });
      if (was) {
        for (const [i, x] of s.now) {
          const y = was.get(i);
          if (!y) { came.push(x.name); if (visible.get(i) === 'gone' && !x.out) flips.add(`${x.name}: shown, hidden, shown`); }
          // A box that gets its first child is no leaf from then on, and has not moved.
          else if (y.box !== x.box && place(y) !== place(x) && !x.out) moved.push(`${x.name}: ${y.box} -> ${x.box}`);
        }
        for (const [i, y] of was) if (!s.now.has(i)) { went.push(y.name); visible.set(i, 'gone'); if (!y.out) flips.add(`${y.name}: shown, then gone`); }
      }
      was = s.now;
    }
    // Painted or not: what was put in and taken out again, and lists built twice.
    const life = new Map();
    for (const c of changes) {
      if (c.out || (c.what !== 'list' && c.t < paint)) continue;
      const l = life.get(`${c.what === 'list' ? 'list' : c.what === 'add' || c.what === 'remove' ? 'node' : 'hidden'} ${c.id}`) || { name: c.name, did: [] };
      l.did.push(c.what);
      life.set(`${c.what === 'list' ? 'list' : c.what === 'add' || c.what === 'remove' ? 'node' : 'hidden'} ${c.id}`, l);
    }
    const churn = [];
    const lists = {};
    for (const l of life.values()) {
      if (l.did[0] === 'list') { lists[l.name] = Math.max(lists[l.name] || 0, l.did.length); continue; }
      const s = l.did.filter((x, i) => x !== l.did[i - 1]);
      if (/add,remove|show,hide|hide,show/.test(s.join())) churn.push(`${l.name}: ${s.join(', ')}`);
    }
    const gaps = painted.slice(1).map((s, i) => s.t - painted[i].t);
    return {
      paint, readable: readableAt === null ? null : Math.max(readableAt, paint), looks: looks.length, lookAt: looks.map((l) => Math.round(l.t)),
      changes: came.length + went.length, came, went, moved, flips: [...flips], churn, lists,
      shift: shifts.filter((s) => s.t >= 0).reduce((n, s) => n + s.value, 0), shifts,
      private: painted.filter((s) => s.private).length, signedOut: painted.filter((s) => s.signedOut).length,
      frames: painted.length, longest: Math.max(0, ...gaps), animations: [...animations.values()],
    };
  };
}

module.exports = { record };
