// The list of your pins, the last changed first. A long one is drawn only where
// it is in view, and read as it is scrolled to. Also the page of a dead link.
import * as kunai from './kunai.js';
import * as book from './book.js';
import { $, el, icon, iconButton, asks, day, say, settle, rows as drawRows, KIND_ICON } from './ui.js';

const pinName = (p) => p.name || (p.kind === 'folder' ? 'Untitled folder' : 'Untitled pin');

/// Which of `items` the words name. Runs here, on names this browser
/// already has: a search is never sent anywhere.
function matching(items, words) {
  const all = words.toLowerCase().split(/\s+/).filter(Boolean);
  return all.length ? items.filter((p) => { const n = pinName(p).toLowerCase(); return all.every((w) => n.includes(w)); }) : items;
}

/// Rows of one height in `ul`, of which only those in view exist. `draw`
/// makes a row of an item; `more(n)` is asked for the first `n` when rows
/// come into view that are not read yet.
const SPARE = 6;
function lane(ul, { height, draw, sign, more }) {
  let items = null;
  let total = 0;
  const nodes = new Map(); // by pin: { li, sign, i }
  let asked = 0;
  /// `moved`: the list itself changed, and not only what of it is in view.
  function place(moved = false) {
    const seen = innerHeight;
    const { top } = ul.getBoundingClientRect();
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
  addEventListener('scroll', soon, { passive: true });
  addEventListener('resize', soon);
  return (all, count, moves) => {
    const moved = moves && !!items;
    items = all;
    total = count;
    ul.style.height = `${total * height}px`;
    place(moved);
  };
}

/// Height of a row, as in the style sheet.
const ROW = 56;

function pinRow(p) {
  const name = el('span', { class: 'name' }, pinName(p));
  return el('li', { 'data-id': p.pin }, el('a', { href: `/p/${p.pin}`, title: pinName(p), onclick: (ev) => {
    kunai.rememberIndex(p.pin, p.index);
    // Its name goes to the bar of the page it opens (style.css, "From page to page").
    for (const x of document.querySelectorAll('.goes')) x.classList.remove('goes');
    name.classList.add('goes');
    if (!ev.ctrlKey && !ev.metaKey && !ev.shiftKey) document.documentElement.dataset.leaving = '';
  } }, icon(KIND_ICON[p.kind] || 'doc', 20), name, el('time', { class: 'mono' }, day(p.updated || p.created || 0))));
}

/// A link that was saved while the app still offered to. Nobody else can list
/// them, so they stay until they are taken out.
function savedRow(s) {
  const b = iconButton('x', `Remove the saved link ${s.name}`, {}, 16);
  b.addEventListener('click', () => asks(b, `Remove the saved link ${s.name} for good`, () => book.change({ op: 'forget', link: s.link, at: kunai.now() }), console.warn));
  return el('li', { class: s.ended ? 'ended' : null, 'data-id': s.link }, el('a', { href: s.link, title: s.name }, icon('link', 20), el('span', { class: 'name' }, s.name)), b);
}

/// Say it while the list of pins is being put together again.
function showPhase() {
  const n = $('#rebuilding');
  const { trouble, phase, found } = book.state;
  n.hidden = phase !== 'rebuilding' && !trouble;
  if (!n.hidden) n.textContent = trouble ? `The last change to this list is only on this device: ${trouble}. It goes to your account when it can.` : `Looking for your pins${found ? `: ${found} found` : ''}…`;
}

export async function pinsPage() {
  const search = $('#pq');
  const saved = new Map();
  const words = () => search.value.trim();
  const long = lane($('#pinlist'), {
    height: ROW,
    draw: pinRow,
    sign: (p) => `${p.updated} ${p.kind} ${p.name}`,
    more: (n) => (words() ? book.all() : book.reach(n)).then(() => show()).catch(console.warn),
  });
  let was = null; // what was looked for
  let drawn = false; // until its first rows are read, their outline stands there
  /// Put the list on the page as it is now. What is there already stays.
  function show() {
    const top = book.seen();
    const { rows, total, whole } = book.list();
    if (!top && !['none', 'closed', 'ready'].includes(book.state.phase)) return;
    const some = matching(rows, words());
    const links = matching(top?.saved || [], words());
    const moves = words() === was; // a search is an answer, not a change of the list
    was = words();
    // While it searches, only what was found so far is there to show.
    long(some, words() ? some.length : total, moves);
    drawRows($('#saved'), links, saved, { draw: savedRow, sign: (l) => `${l.name} ${l.ended}`, key: (l) => l.link, moves });
    $('#saved').hidden = !links.length;
    say($('#pin-count'), total ? total.toLocaleString('en-US') : '');
    $('#pins-empty').hidden = total > 0 || (top?.saved.length || 0) > 0;
    $('#pins-none').hidden = !(words() && whole && !some.length && !links.length && $('#pins-empty').hidden);
    // How many rows there are, for the outline of the next time.
    try { localStorage.setItem('kunai-rows', String(Math.min(9, total))); } catch (_) { /* storage is off */ }
    if (words() && !whole) book.all().then(() => show()).catch(console.warn);
  }
  search.addEventListener('input', show);
  // Read all of the list before the first letter, so that what is asked of
  // the server cannot depend on what is typed.
  search.addEventListener('focus', () => book.all().then(() => { search.dataset.ready = 'true'; }).catch(console.warn));
  search.addEventListener('keydown', (ev) => { if (ev.key === 'Enter' && words()) $('#lists li a')?.click(); });
  document.addEventListener('book-changed', () => { showPhase(); if (drawn) show(); });
  await book.reach(20);
  drawn = true;
  show();
  settle($('#lists'));
  await book.sync(true).catch((e) => console.warn(e)); // the page says so
}

/// The page of a link that does not work. When it was kept, the list says
/// from now on that it ended.
export async function deadPage() {
  const token = location.pathname.match(/^\/s\/([^/]+)/)?.[1];
  // Other pages that only say something, such as "slow down" or "no such
  // file", say nothing about the link.
  if (!token || !$('#turned-off') || !(await kunai.getSeed())) return;
  await book.isOpen();
  const link = `${location.origin}/s/${token}`;
  const s = book.savedAt(link);
  if (!s) return;
  if (!s.ended) await book.change({ op: 'ended', link, at: kunai.now() });
  $('.notice .words').append(el('p', { id: 'was-saved' }, 'You saved it as ', el('b', {}, s.name), '.'));
}
