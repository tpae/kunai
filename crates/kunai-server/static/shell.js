// The parts every page has: the pins panel and its search, the details
// panel, the shortcuts, the theme, and who is signed in here.
import * as kunai from './kunai.js';
import * as book from './book.js';
import { $, $$, el, icon, short, planName, mac, phone, KIND_ICON } from './ui.js';

const root = document.documentElement;

function keep(key, value) {
  try {
    if (value === null) localStorage.removeItem(key); else localStorage.setItem(key, value);
  } catch (_) { /* storage is off: the choice lasts for this page */ }
}

// --- Panels --------------------------------------------------------------------------

export function openSide(open) {
  if (open) root.dataset.side = 'open'; else delete root.dataset.side;
  keep('kunai-side', open ? 'open' : null);
}

const railButton = () => $('#details-toggle');

export function openRail(open) {
  if (open) root.dataset.rail = 'open'; else delete root.dataset.rail;
  // Beside the page it stays as it was left; over the page it does not.
  if (matchMedia('(min-width:1041px)').matches) keep('kunai-rail', open ? 'open' : null);
  if (railButton()) railButton().setAttribute('aria-pressed', String(open));
  if (open) document.dispatchEvent(new Event('details-open'));
}

let before = null;

/// On a phone the details come up from the bottom, one part at a time.
export function openSheet(which) {
  const d = $('#details');
  if (which) {
    before = document.activeElement;
    root.dataset.sheet = which;
    d.setAttribute('role', 'dialog');
    d.setAttribute('aria-modal', 'true');
    d.setAttribute('aria-label', { versions: 'Versions', links: 'Share links', more: 'More' }[which]);
    d.tabIndex = -1;
    d.focus();
    document.dispatchEvent(new Event('details-open'));
  } else if (root.dataset.sheet) {
    delete root.dataset.sheet;
    d.removeAttribute('role');
    d.removeAttribute('aria-modal');
    d.setAttribute('aria-label', 'Details');
    if (before) before.focus();
  }
}

/// Tab stays inside an open sheet.
function holdFocus(ev) {
  if (!root.dataset.sheet || ev.key !== 'Tab') return;
  const d = $('#details');
  const stops = $$('a[href],button:not(:disabled),input', d).filter((x) => x.offsetParent !== null);
  if (!stops.length) return;
  const first = stops[0];
  const last = stops[stops.length - 1];
  const at = document.activeElement;
  if (ev.shiftKey && (at === first || at === d)) { ev.preventDefault(); last.focus(); }
  if (!ev.shiftKey && (at === last || !d.contains(at))) { ev.preventDefault(); first.focus(); }
}

// --- Theme ---------------------------------------------------------------------------

function isLight() {
  const t = root.dataset.theme;
  return t === 'light' || (t !== 'dark' && matchMedia('(prefers-color-scheme:light)').matches);
}

function nameTheme() {
  const to = isLight() ? 'Switch to dark' : 'Switch to light';
  for (const b of $$('.ib[data-do="theme"]')) {
    b.setAttribute('aria-label', to);
    b.title = to;
  }
}

/// The first press leaves the system's setting; a press that lands on what
/// the system says goes back to following it.
function switchTheme() {
  const to = isLight() ? 'dark' : 'light';
  const system = matchMedia('(prefers-color-scheme:light)').matches ? 'light' : 'dark';
  root.dataset.theme = to === system ? 'auto' : to;
  keep('kunai-theme', to === system ? null : to);
  nameTheme();
}

// --- Your pins -----------------------------------------------------------------------

export const pinName = (p) => p.name || (p.kind === 'folder' ? 'Untitled folder' : 'Untitled pin');
export const pinIcon = (p) => KIND_ICON[p.kind] || 'doc';

/// Which of `pins` the words name. Runs here, on names this browser already
/// has: a search is never sent anywhere.
export function matching(pins, words) {
  const all = words.toLowerCase().split(/\s+/).filter(Boolean);
  return pins.filter((p) => all.every((w) => pinName(p).toLowerCase().includes(w)));
}

let listed = [];

function showMine() {
  const words = $('#q').value;
  const here = $('#pin') ? $('#pin').dataset.pin : null;
  const some = matching(listed, words);
  $('#mine-list').replaceChildren(...some.map((p) => el('li', {},
    el('a', { href: `/p/${p.pin}`, 'aria-current': p.pin === here ? 'page' : null, title: pinName(p) },
      icon(pinIcon(p), 18), el('span', { class: 'name' }, pinName(p))))));
  $('#mine-count').textContent = String(book.list().total);
  $('#mine-empty').hidden = listed.length > 0;
  $('#mine-none').hidden = !(listed.length && !some.length);
}

export async function refreshPins() {
  listed = (await book.more()).rows;
  const total = book.list().total;
  const badge = $('#rail-pins .badge');
  badge.hidden = !total;
  badge.textContent = total > 99 ? '99+' : String(total);
  $('#rail-pins').setAttribute('aria-label', `Pins, ${total}`);
  showMine();
}

// --- Who is here ---------------------------------------------------------------------

let face = null; // the picture as a URL of this page, and which one it is

/// The profile's picture in every place for it, and its name beside the
/// key. A picture is only ever an <img> of bytes that are one.
export async function showWho() {
  const p = book.seen()?.profile;
  const which = p?.avatar ? `${p.avatar} ${p.at}` : null;
  if (which !== (face && face.which)) {
    const got = which && await book.avatar();
    if (face) URL.revokeObjectURL(face.url);
    face = got ? { which, url: URL.createObjectURL(new Blob([got.bytes], { type: got.type })) } : null;
  }
  for (const d of $$('.macc .disc, .account .disc, .side.shut .disc, #me-picture')) {
    const old = $('img', d);
    if (old && old.src === face?.url) continue;
    if (old) old.remove();
    if (face) d.append(el('img', { alt: '', src: face.url }));
  }
  const seed = await kunai.getSeed();
  if (seed) $('.account .key').textContent = p?.name || short(kunai.K.account_id(seed));
}

/// Say it while the list of pins is being put together again.
function showPhase() {
  for (const n of $$('.rebuilding')) {
    const { trouble } = book.state;
    n.hidden = book.state.phase !== 'rebuilding' && !trouble;
    n.textContent = trouble ? `The last change to this list is only on this device: ${trouble}. It goes to your account when it can.` : `Your list of pins is missing here. Looking for your pins${book.state.found ? `: ${book.state.found} found` : ''}…`;
  }
}

export async function refreshAccount() {
  const o = await kunai.ownership();
  const as = o.state === 'none' ? ['out', 'keyless'] : o.state === 'device' ? ['in', 'keyless'] : ['in'];
  for (const n of $$('[data-when]')) n.hidden = !as.includes(n.dataset.when);
  $('#mine').hidden = o.state === 'none';
  await refreshPins();
  if (o.state === 'none') return;
  await kunai.ready;
  const key = kunai.K.account_id(await kunai.getSeed());
  await showWho();
  try {
    const u = await kunai.usage();
    const words = u.percent === null ? planName(u.account.plan) : `${planName(u.account.plan)}, ${u.percent}%`;
    $('.account .words').textContent = words;
    $('.account .meter span').style.width = `${u.percent || 0}%`;
    $('.account').setAttribute('aria-label', `Account ${$('.account .key').textContent}, ${words}`);
  } catch (e) {
    // The panel works without it: the account page says why.
    $('.account .words').textContent = planName();
  }
}

// --- Shortcuts -----------------------------------------------------------------------

/// Browsers keep Ctrl+N and ⌘N for a new window and never tell the page, so
/// a new pin is Alt+N (⌥N), and the others too where they do arrive.
const LABELS = { new: mac ? '⌥N' : 'Alt N', search: mac ? '⌘K' : 'Ctrl K', pin: mac ? '⌘ ↵' : 'Ctrl ↵' };

function newPin() {
  if (document.body.dataset.page === 'editor') document.dispatchEvent(new Event('new-pin')); else location.href = '/';
}

function search() {
  if (phone()) {
    const pq = $('#pq');
    if (pq) pq.focus(); else location.href = '/pins';
    return;
  }
  openSide(true);
  $('#q').focus();
  $('#q').select();
}

function keys(ev) {
  holdFocus(ev);
  const cmd = (ev.ctrlKey || ev.metaKey) && !ev.altKey && !ev.shiftKey;
  if (ev.code === 'KeyN' && ((ev.altKey && !ev.ctrlKey && !ev.metaKey && !ev.shiftKey) || cmd)) {
    ev.preventDefault();
    newPin();
  } else if (ev.code === 'KeyK' && cmd) {
    ev.preventDefault();
    search();
  } else if (ev.key === 'Escape') {
    if (root.dataset.sheet) openSheet(null);
    else if (ev.target.id === 'q' && ev.target.value) { ev.target.value = ''; showMine(); }
    else if (root.dataset.rail && !matchMedia('(min-width:1041px)').matches) { openRail(false); railButton().focus(); }
  }
}

const DO = {
  side() {
    const open = !root.dataset.side;
    openSide(open);
    // The button that was pressed is gone: go to its twin.
    const twin = $(open ? '.side.open [data-do="side"]' : '.side.shut [data-do="side"]');
    if (twin) twin.focus();
  },
  rail() { openRail(!root.dataset.rail); },
  search,
  theme: switchTheme,
  'sheet-close': () => openSheet(null),
  'sheet-versions': () => openSheet('versions'),
  'sheet-links': () => openSheet('links'),
  'sheet-more': () => openSheet('more'),
};

export async function shell() {
  for (const k of $$('kbd[data-key]')) k.textContent = LABELS[k.dataset.key];
  for (const a of $$('[data-do="new"]')) a.setAttribute('aria-keyshortcuts', 'Alt+N');
  $('#q').setAttribute('aria-keyshortcuts', mac ? 'Meta+K' : 'Control+K');
  if (railButton()) railButton().setAttribute('aria-pressed', String(!!root.dataset.rail));
  nameTheme();
  matchMedia('(prefers-color-scheme:light)').addEventListener('change', nameTheme);
  document.addEventListener('click', (ev) => {
    const b = ev.target.closest('[data-do]');
    if (!b) return;
    if (b.dataset.do === 'new') {
      if (document.body.dataset.page === 'editor') { ev.preventDefault(); newPin(); }
      return;
    }
    if (DO[b.dataset.do]) DO[b.dataset.do]();
  });
  document.addEventListener('keydown', keys);
  $('#q').addEventListener('input', showMine);
  $('#q').addEventListener('keydown', (ev) => { if (ev.key === 'Enter' && ev.target.value.trim()) $('#mine-list a')?.click(); });
  document.addEventListener('book-changed', () => { showPhase(); refreshPins().then(showWho).catch(console.error); });
  document.addEventListener('pins-changed', () => refreshAccount().catch(console.error));
  // Another tab may have made a pin or signed in.
  window.addEventListener('pageshow', (ev) => { if (ev.persisted) refreshAccount().catch(console.error); });
  await refreshAccount();
}
