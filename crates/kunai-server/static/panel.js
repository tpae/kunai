// The list of pins. As a page of its own: favorites, saved links, then every
// pin with the last changed first; a long list is drawn only where it is in
// view, and read as it is scrolled to. Beside every page: the first few.
import * as kunai from './kunai.js';
import * as book from './book.js';
import { $, $$, el, icon, day, count, KIND_ICON } from './ui.js';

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
  b.replaceChildren(icon(on ? 'starf' : 'star', 18));
}

/// Rows of one height in `ul`, of which only those in view exist. `draw`
/// makes a row of an item; `more(n)` is asked for the first `n` when rows
/// come into view that are not read yet.
const SPARE = 6;
function lane(ul, scroller, { height, draw, sign, more }) {
  let items = [];
  let total = 0;
  const nodes = new Map();
  let asked = 0;
  function place() {
    const seen = scroller.clientHeight;
    const top = ul.offsetParent ? ul.getBoundingClientRect().top - scroller.getBoundingClientRect().top : 0;
    const from = Math.max(0, Math.floor(-top / height) - SPARE);
    const to = Math.min(total, Math.max(0, Math.ceil((seen - top) / height)) + SPARE);
    const keep = new Set();
    let after = null;
    for (let i = from; i < to; i++) {
      const p = items[i];
      const id = p ? `${p.pin} ${sign(p)}` : `wait ${i}`;
      keep.add(id);
      let li = nodes.get(id);
      if (!li) {
        li = p ? draw(p) : el('li', { class: 'wait', 'aria-hidden': 'true' }, el('span', {}));
        nodes.set(id, li);
      }
      li.style.top = `${i * height}px`;
      if (p) { li.setAttribute('aria-setsize', total); li.setAttribute('aria-posinset', i + 1); }
      // In the order of the list, for the keyboard and for readers.
      const next = after ? after.nextSibling : ul.firstChild;
      if (next !== li) ul.insertBefore(li, next);
      after = li;
    }
    for (const [id, li] of nodes) {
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
  const soon = () => { if (!due) { due = true; requestAnimationFrame(() => { due = false; place(); }); } };
  scroller.addEventListener('scroll', soon, { passive: true });
  new ResizeObserver(soon).observe(scroller);
  return (all, count) => {
    items = all;
    total = count;
    ul.style.height = `${total * height}px`;
    place();
  };
}

/// Draw the rows of a short list again. The one with the focus keeps it.
function fill(ul, items, draw) {
  const back = ul.contains(document.activeElement) ? document.activeElement : null;
  const [id, tag] = [back?.closest('li').dataset.id, back?.localName];
  ul.replaceChildren(...items.map(draw));
  if (back) $(tag, $$('li', ul).find((li) => li.dataset.id === id))?.focus();
}

/// A short list: the first few, and all of them when asked.
function few(box, max, draw) {
  const ul = $('ul', box);
  const b = $('.all', box);
  let open = false;
  let last = [];
  const show = (items) => {
    last = items;
    box.hidden = !items.length;
    $('.cap span', box).textContent = items.length ? items.length.toLocaleString('en-US') : '';
    const some = open ? items : items.slice(0, max);
    fill(ul, some, draw);
    b.hidden = items.length <= max;
    b.textContent = open ? 'Fewer' : `All ${items.length.toLocaleString('en-US')}`;
  };
  b.addEventListener('click', () => { open = !open; show(last); });
  return show;
}

/// Wire one panel. `at` has its elements: `root`, `scroller`, `search`,
/// `list`, `count`, `empty`, `none`, `favorites`, `saved`; `height` of a
/// row, and whether it is `large`, with version and date. The sidebar has the
/// first `max` rows and no `search`, `none`, `favorites` or `saved`; the
/// search box has no `count` and no `favorites`.
export function panel(at) {
  const here = () => $('#pin')?.dataset.pin; // an own pin is known once it is open
  const at0 = location.origin + location.pathname;
  let type = '';

  function pinRow(p) {
    const on = book.isFavorite(p.index);
    const b = el('button', { type: 'button', class: 'ib star' });
    showStar(b, on, pinName(p));
    b.addEventListener('click', () => star(p.index, b.getAttribute('aria-pressed') !== 'true').catch((e) => { b.title = e.message; }));
    const name = el('span', { class: 'name' }, pinName(p));
    return el('li', { 'data-id': p.pin },
      el('a', { href: `/p/${p.pin}`, 'aria-current': p.pin === here() ? 'page' : null, title: pinName(p), onclick: () => kunai.rememberIndex(p.pin, p.index) },
        icon(pinIcon(p), at.large ? 22 : 18),
        at.large ? el('span', { class: 'words' }, name, el('span', { class: 'sub' }, el('span', {}, `v${p.n || 1}`), p.branches ? el('span', { class: 'refs' }, `${count(p.branches, 'branch', 'branches')}${p.tags ? `, ${count(p.tags, 'tag')}` : ''}`) : null, el('span', {}, day(p.updated || p.created || 0)))) : name),
      b);
  }

  // The saved link whose removal waits for a second click. The rows are drawn
  // again whenever something of the list was read, which must not answer it.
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

  const long = at.max ? (all) => fill(at.list, all.slice(0, at.max), pinRow) : lane(at.list, at.scroller, {
    height: at.height,
    draw: pinRow,
    sign: (p) => `${p.n} ${p.branches} ${p.tags} ${p.updated} ${p.name} ${book.isFavorite(p.index)}`,
    more: (n) => (looking() ? book.all() : book.reach(n)).then(show).catch(console.warn),
  });
  const favorites = at.favorites ? few(at.favorites, 5, pinRow) : () => {};
  const saved = at.saved ? few(at.saved, 5, savedRow) : () => {};
  const words = () => (at.search ? at.search.value : '');
  const looking = () => words().trim() !== '' || type !== '';

  function show() {
    const top = book.seen();
    const { rows, total, whole } = book.list();
    const kind = (l) => (type ? l.filter((p) => (p.kind || 'text') === type) : l);
    const some = kind(matching(rows, words()));
    // While it searches, only what was found so far is there to show.
    long(some, looking() ? some.length : total);
    favorites(kind(matching(top?.favorites || [], words())));
    saved(type ? [] : matching(top?.saved || [], words()));
    if (at.count) at.count.textContent = total || at.large ? total.toLocaleString('en-US') : '';
    at.empty.hidden = total > 0;
    if (at.none) at.none.hidden = !(total && !some.length && whole);
    if (looking() && !whole) book.all().then(show).catch(console.warn);
  }

  if (at.search) at.search.addEventListener('input', show);
  // Read all of the list before the first letter, so that what is asked of
  // the server cannot depend on what is typed.
  if (at.search) at.search.addEventListener('focus', () => book.all().then(() => { at.search.dataset.ready = 'true'; }).catch(console.warn));
  document.addEventListener('book-changed', show);
  return { show, only(t) { type = t; show(); }, first: () => $('a', at.list) || [at.favorites, at.saved].filter((x) => x && !x.hidden).map((x) => $('a', x)).find(Boolean) };
}
