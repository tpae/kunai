// Rows of pins: what a pin is called, which ones some words name, and a long
// list that is drawn only where it is in view and read as it is scrolled to.
import * as kunai from './kunai.js';
import * as book from './book.js';
import { $, $$, el, day, count } from './ui.js';

export const pinName = (p) => p.name || (p.kind === 'folder' ? 'Untitled folder' : 'Untitled pin');

/// Which of `items` the words name. Runs here, on names this browser
/// already has: a search is never sent anywhere.
export function matching(items, words) {
  const all = words.toLowerCase().split(/\s+/).filter(Boolean);
  return all.length ? items.filter((p) => { const n = pinName(p).toLowerCase(); return all.every((w) => n.includes(w)); }) : items;
}

/// Star a pin, or take its star. The rows say so themselves.
export const star = (index, on) => book.change({ op: 'star', i: index, on, at: kunai.now() });

/// Rows of one height in `ul`, of which only those in view exist. `draw`
/// makes a row of an item; `more(n)` is asked for the first `n` when rows
/// come into view that are not read yet.
const SPARE = 6;
function lane(ul, { height, draw, sign, more }) {
  let items = [];
  let total = 0;
  const nodes = new Map();
  let asked = 0;
  function place() {
    const seen = innerHeight;
    const top = ul.offsetParent ? ul.getBoundingClientRect().top : 0;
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
  document.addEventListener('scroll', soon, { passive: true });
  addEventListener('resize', soon);
  return (all, n) => {
    items = all;
    total = n;
    ul.style.height = `${total * height}px`;
    place();
  };
}

/// A short list: the first few, and all of them when asked.
function few(box, max, draw) {
  const ul = $('ul', box);
  const b = $('.all', box);
  let open = false;
  let last = [];
  const show = (items) => {
    last = items;
    const back = document.activeElement?.closest?.('li')?.dataset.id;
    box.hidden = !items.length;
    ul.replaceChildren(...(open ? items : items.slice(0, max)).map(draw));
    if (back) $$('li', ul).find((li) => li.dataset.id === back)?.querySelector('button')?.focus();
    b.hidden = items.length <= max;
    b.textContent = open ? 'Fewer' : `All ${items.length.toLocaleString('en-US')}`;
  };
  b.addEventListener('click', () => { open = !open; show(last); });
  return show;
}

/// `/pins`: favorites, saved links and every pin, the last changed first.
/// `words()` is what the line's field says. Returns what draws them anew.
export function pinRows(words) {
  let type = '';

  function pinRow(p) {
    const on = book.isFavorite(p.index);
    const b = el('button', { type: 'button', class: 'star', 'aria-pressed': String(on), 'aria-label': `Favorite ${pinName(p)}`, title: on ? 'Take out of favorites' : 'Add to favorites',
      onclick: () => star(p.index, !on).catch((e) => { b.title = e.message; }) }, on ? '★' : '☆');
    const refs = p.branches ? `${count(p.branches, 'branch', 'branches')}${p.tags ? `, ${count(p.tags, 'tag')}` : ''}   ` : '';
    return el('li', { class: 'pinrow', 'data-id': p.pin },
      el('a', { class: 'r', href: `/p/${p.pin}`, title: pinName(p), onclick: () => kunai.rememberIndex(p.pin, p.index) },
        el('span', { class: 'name' }, pinName(p)), el('span', { class: 'sub' }, refs ? el('span', { class: 'refs date' }, refs) : null, `v${p.n || 1}`, el('span', { class: 'date' }, `   ${day(p.updated || p.created || 0)}`))), b);
  }

  // The saved link whose removal waits for a second press. The rows are drawn
  // again whenever something of the list was read, which must not answer it.
  let asked = null;
  function savedRow(s) {
    const b = el('button', { type: 'button', class: 'forget', 'aria-label': `Remove the saved link ${s.name}`, title: 'Remove' });
    const ask = (on) => {
      if (on) asked = s.link; else if (asked === s.link) asked = null;
      b.classList.toggle('sure', on);
      b.textContent = on ? 'Remove' : '×';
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
    return el('li', { class: `pinrow${s.ended ? ' ended' : ''}`, 'data-id': s.link },
      el('a', { class: 'r', href: s.link, title: s.name }, el('span', { class: 'name' }, s.name), s.ended ? el('span', { class: 'sub' }, 'Ended') : null), b);
  }

  const long = lane($('#pinlist'), {
    height: 64,
    draw: pinRow,
    sign: (p) => `${p.n} ${p.branches} ${p.tags} ${p.updated} ${p.name} ${book.isFavorite(p.index)}`,
    more: (n) => (looking() ? book.all() : book.reach(n)).then(show).catch(console.warn),
  });
  const favorites = few($('#page-favorites'), 5, pinRow);
  const saved = few($('#page-saved'), 5, savedRow);
  const looking = () => words().trim() !== '' || type !== '';

  function show() {
    const top = book.seen();
    const { rows, total, whole } = book.list();
    const kind = (l) => (type ? l.filter((p) => (p.kind || 'text') === type) : l);
    const some = kind(matching(rows, words()));
    const q = words().trim() !== '';
    // While it searches, only what was found so far is there to show.
    favorites(q ? [] : kind(top?.favorites || []));
    saved(type ? [] : matching(top?.saved || [], words()));
    $('#all-cap').textContent = q ? 'Found' : 'All';
    $('#pin-count').textContent = count(total, 'pin');
    $('#saved-count').textContent = count(top?.saved.length || 0, 'saved link');
    const empty = total === 0;
    $('#pins-empty').hidden = !empty;
    $('#types').hidden = empty;
    $('#pins-none').hidden = !(total && !some.length && whole);
    $('#all-cap').hidden = empty || !some.length;
    long(some, looking() ? some.length : total);
    if (looking() && !whole) book.all().then(show).catch(console.warn);
  }
  document.addEventListener('book-changed', show);
  return { show, only(t) { type = t; show(); }, first: () => $('#pinlist a') || $('#page-saved a') };
}
