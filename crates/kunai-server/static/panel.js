// The list of pins. As a page of its own: favorites, saved links, then every
// pin with the last changed first; a long list is drawn only where it is in
// view, and read as it is scrolled to. Beside every page: the first few.
import * as kunai from './kunai.js';
import * as book from './book.js';
import { $, el, icon, setIcon, day, count, say, rows as drawRows, KIND_ICON } from './ui.js';

export const pinName = (p) => p.name || (p.kind === 'folder' ? 'Untitled folder' : 'Untitled pin');
const pinIcon = (p) => KIND_ICON[p.kind] || 'doc';

/// Which of `items` the words name. Runs here, on names this browser
/// already has: a search is never sent anywhere.
function matching(items, words) {
  const all = words.toLowerCase().split(/\s+/).filter(Boolean);
  return all.length ? items.filter((p) => { const n = pinName(p).toLowerCase(); return all.every((w) => n.includes(w)); }) : items;
}

/// Star a pin, or take its star. The rows say so themselves.
export async function star(index, on) {
  await book.change({ op: 'star', i: index, on, at: kunai.now() });
}

export function showStar(b, on, name) {
  b.setAttribute('aria-pressed', String(on));
  b.setAttribute('aria-label', `Favorite${name ? ` ${name}` : ''}`);
  b.title = on ? 'Take out of favorites' : 'Add to favorites';
  setIcon(b, on ? 'starf' : 'star');
}

/// Rows of one height in `ul`, of which only those in view exist. `draw`
/// makes a row of an item; `more(n)` is asked for the first `n` when rows
/// come into view that are not read yet.
const SPARE = 6;
function lane(ul, scroller, { height, draw, sign, more }) {
  let items = null;
  let total = 0;
  const nodes = new Map(); // by pin: { li, sign, i }
  let asked = 0;
  /// `moved`: the list itself changed, and not only what of it is in view.
  function place(moved = false) {
    const seen = scroller.clientHeight;
    const top = ul.offsetParent ? ul.getBoundingClientRect().top - scroller.getBoundingClientRect().top : 0;
    const from = Math.max(0, Math.floor(-top / height) - SPARE);
    const to = Math.min(total, Math.max(0, Math.ceil((seen - top) / height)) + SPARE);
    const keep = new Set();
    let after = null;
    for (let i = from; i < to; i++) {
      const p = items[i];
      const id = p ? p.pin : `wait ${i}`;
      const s = p ? sign(p) : '';
      keep.add(id);
      let n = nodes.get(id);
      if (!n || n.sign !== s) {
        const li = p ? draw(p) : el('li', { class: 'wait', 'aria-hidden': 'true' }, el('span', {}));
        // Drawn anew under the keyboard: the same thing in it keeps the focus.
        const had = n?.li.contains(document.activeElement) ? document.activeElement.localName : null;
        if (n) n.li.replaceWith(li);
        if (had) $(had, li)?.focus();
        if (moved && !n && !nodes.has(`wait ${i}`)) li.classList.add('arrive');
        n = { li, sign: s, i: n ? n.i : i };
        nodes.set(id, n);
      }
      if (n.i !== i || !n.li.style.top) {
        if (moved && n.i !== i) n.li.classList.add(n.i < i ? 'room' : i === n.i - 1 ? 'close-up' : 'arrive');
        n.i = i;
        n.li.style.top = `${i * height}px`;
      }
      if (p) { n.li.setAttribute('aria-setsize', total); n.li.setAttribute('aria-posinset', i + 1); }
      // In the order of the list, for the keyboard and for readers.
      const next = after ? after.nextSibling : ul.firstChild;
      if (next !== n.li) ul.insertBefore(n.li, next);
      after = n.li;
    }
    for (const [id, { li }] of nodes) {
      if (keep.has(id) || li.contains(document.activeElement)) continue; // what has the focus stays
      li.remove();
      nodes.delete(id);
    }
    if (to > items.length && to > asked) {
      asked = to;
      more(to).finally(() => { asked = 0; });
    }
  }
  let due = false;
  const soon = () => { if (!due && items) { due = true; requestAnimationFrame(() => { due = false; place(); }); } };
  scroller.addEventListener('scroll', soon, { passive: true });
  new ResizeObserver(soon).observe(scroller);
  return (all, count, moves) => {
    const moved = moves && !!items;
    items = all;
    total = count;
    ul.style.height = `${total * height}px`;
    place(moved);
  };
}

/// A short list: the first few, and all of them when asked.
function few(box, max, { draw, sign, key }) {
  const b = $('.all', box);
  const nodes = new Map();
  let open = false;
  let last = [];
  const show = (items, moves) => {
    last = items;
    box.hidden = !items.length;
    say($('.cap span', box), items.length ? items.length.toLocaleString('en-US') : '');
    drawRows($('ul', box), open ? items : items.slice(0, max), nodes, { key, sign, draw, moves });
    b.hidden = items.length <= max;
    say(b, open ? 'Fewer' : `All ${items.length.toLocaleString('en-US')}`);
  };
  b.addEventListener('click', () => { open = !open; show(last, false); });
  return show;
}

/// Wire one panel. `at` has its elements: `root`, `scroller`, `search`,
/// `list`, `count`, `empty`, `none`, `favorites`, `saved`; `height` of a
/// row, and whether it is `large`, with version and date. The sidebar has the
/// first `max` rows and no `search`, `none`, `favorites` or `saved`; the
/// search box has no `count` and no `favorites`.
export function panel(at) {
  // An own pin's address names it; an address of one version does not.
  const here = () => $('#pin')?.dataset.pin || location.pathname.match(/^\/p\/([^/]+)/)?.[1];
  const at0 = location.origin + location.pathname;
  let type = '';

  function pinRow(p) {
    const on = book.isFavorite(p.index);
    const b = el('button', { type: 'button', class: 'ib star' }, icon('star', 18));
    showStar(b, on, pinName(p));
    b.addEventListener('click', () => star(p.index, b.getAttribute('aria-pressed') !== 'true').catch((e) => { b.title = e.message; }));
    const name = el('span', { class: 'name' }, pinName(p));
    return el('li', { 'data-id': p.pin },
      el('a', { href: `/p/${p.pin}`, 'aria-current': p.pin === here() ? 'page' : null, title: pinName(p), onclick: (ev) => {
        kunai.rememberIndex(p.pin, p.index);
        // Its name goes to the bar of the page it opens (style.css, "From page to page").
        for (const x of document.querySelectorAll('.goes')) x.classList.remove('goes');
        name.classList.add('goes');
        if (!ev.ctrlKey && !ev.metaKey && !ev.shiftKey) document.documentElement.dataset.leaving = '';
      } },
        icon(pinIcon(p), at.large ? 22 : 18),
        at.large ? el('span', { class: 'words' }, name, el('span', { class: 'sub' }, el('span', {}, `v${p.n || 1}`), p.branches ? el('span', { class: 'refs' }, `${count(p.branches, 'branch', 'branches')}${p.tags ? `, ${count(p.tags, 'tag')}` : ''}`) : null, el('span', {}, day(p.updated || p.created || 0)))) : name),
      b);
  }

  // The saved link whose removal waits for a second click. A row may be drawn
  // again meanwhile, which must not answer it.
  let asked = null;

  function savedRow(s) {
    const b = el('button', { type: 'button', class: 'ib forget', 'aria-label': `Remove the saved link ${s.name}`, title: 'Remove' });
    const ask = (on) => {
      if (on) asked = s.link; else if (asked === s.link) asked = null;
      b.classList.toggle('sure', on);
      b.replaceChildren(on ? 'Remove' : icon('x', 16));
    };
    ask(asked === s.link);
    // A row that is replaced loses the focus as well, and the new one gets it.
    b.addEventListener('blur', () => setTimeout(() => { if (b.isConnected && document.activeElement !== b) ask(false); }));
    b.addEventListener('click', () => {
      // It cannot be brought back: only whoever made it has it.
      if (!b.classList.contains('sure')) { ask(true); return; }
      asked = null;
      book.change({ op: 'forget', link: s.link, at: kunai.now() }).catch(console.warn);
    });
    return el('li', { class: s.ended ? 'ended' : null, 'data-id': s.link },
      el('a', { href: s.link, 'aria-current': at0.startsWith(s.link) ? 'page' : null, title: s.name },
        icon('link', at.large ? 22 : 18), el('span', { class: 'name' }, s.name), s.ended ? el('span', { class: 'chip' }, 'Ended') : null),
      b);
  }

  // What a row says: it is drawn anew only when that changed.
  const sign = (p) => `${p.n} ${p.branches} ${p.tags} ${p.updated} ${p.kind} ${p.name} ${book.isFavorite(p.index)}`;
  const pins = { draw: pinRow, sign, key: (p) => p.pin };
  const links = { draw: savedRow, sign: (l) => `${l.name} ${l.ended}`, key: (l) => l.link };
  const first = new Map();
  const long = at.max ? (all, _, moves) => drawRows(at.list, all.slice(0, at.max), first, { ...pins, moves }) : lane(at.list, at.scroller, {
    height: at.height,
    draw: pinRow,
    sign,
    more: (n) => (looking() ? book.all() : book.reach(n)).then(() => show()).catch(console.warn),
  });
  const favorites = at.favorites ? few(at.favorites, 5, pins) : () => {};
  const saved = at.saved ? few(at.saved, 5, links) : () => {};
  const words = () => (at.search ? at.search.value : '');
  const looking = () => words().trim() !== '' || type !== '';
  /// Beside the page, its own row is marked: a page of a version by its address
  /// knows which one only once it is open.
  const mark = () => {
    for (const [pin, { li }] of first) {
      const a = $('a', li);
      if (pin === here()) a.setAttribute('aria-current', 'page'); else a.removeAttribute('aria-current');
    }
  };

  let drawn = false;
  let was = ''; // what was looked for
  /// Put the list on the page as it is now. What is there already stays, so
  /// that this may be called for every change; `false` while too little of the
  /// list was read to show it.
  function show() {
    if (at.asleep?.()) return false;
    const top = book.seen();
    const { rows, total, whole } = book.list();
    if (at.max && top && !whole && rows.length < at.max) return false;
    if (!top && !['none', 'closed', 'ready'].includes(book.state.phase)) return false;
    const kind = (l) => (type ? l.filter((p) => (p.kind || 'text') === type) : l);
    const some = kind(matching(rows, words()));
    const looked = `${type} ${words()}`;
    const moves = drawn && looked === was; // a search is an answer, not a change of the list
    was = looked;
    // While it searches, only what was found so far is there to show.
    long(some, looking() ? some.length : total, moves);
    favorites(kind(matching(top?.favorites || [], words())), moves);
    saved(type ? [] : matching(top?.saved || [], words()), moves);
    if (at.count) say(at.count, total || at.large ? total.toLocaleString('en-US') : '');
    if (at.empty.hidden !== total > 0) at.empty.hidden = total > 0;
    if (at.none) at.none.hidden = !(total && !some.length && whole);
    if (at.max) mark();
    drawn = true;
    if (looking() && !whole) book.all().then(() => show()).catch(console.warn);
    return true;
  }

  if (at.search) at.search.addEventListener('input', () => show());
  // Read all of the list before the first letter, so that what is asked of
  // the server cannot depend on what is typed.
  if (at.search) at.search.addEventListener('focus', () => book.all().then(() => { at.search.dataset.ready = 'true'; }).catch(console.warn));
  document.addEventListener('book-changed', () => { if (drawn) show(); });
  return { show, drawn: () => drawn, only(t) { type = t; show(); }, first: () => $('a', at.list) || [at.favorites, at.saved].filter((x) => x && !x.hidden).map((x) => $('a', x)).find(Boolean) };
}
