// The parts every page has: the sidebar, the search over the page, the details
// panel, the shortcuts, the theme, and who is signed in here.
import * as kunai from './kunai.js';
import * as book from './book.js';
import { panel } from './panel.js';
import { $, $$, el, short, planName, mac, phone, showInitials } from './ui.js';

const root = document.documentElement;

function keep(key, value) {
  try {
    if (value === null) localStorage.removeItem(key); else localStorage.setItem(key, value);
  } catch (_) { /* storage is off: the choice lasts for this page */ }
}

// --- Panels --------------------------------------------------------------------------

function nameSide() {
  const open = root.dataset.side !== 'shut';
  const b = $('#side-toggle');
  b.setAttribute('aria-expanded', String(open));
  b.setAttribute('aria-label', open ? 'Collapse sidebar' : 'Expand sidebar');
  b.title = b.getAttribute('aria-label');
}

function openSide(open) {
  root.dataset.side = open ? 'open' : 'shut';
  keep('kunai-side', root.dataset.side);
  nameSide();
}

const railButton = () => $('#details-toggle');

export function openRail(open) {
  if (open) root.dataset.rail = 'open'; else delete root.dataset.rail;
  // Beside the page it stays as it was left; over the page it does not.
  if (matchMedia('(min-width:1041px)').matches) keep('kunai-rail', open ? 'open' : null);
  if (railButton()) railButton().setAttribute('aria-expanded', String(open));
  if (open) document.dispatchEvent(new Event('details-open'));
}

let before = null;

/// Everything about sharing: a panel under the Share button, on a phone a
/// sheet. `form` false leaves the form for a new link shut.
export function openShare(open, form = true) {
  if (phone()) { openSheet(open ? 'links' : null); return; }
  const p = $('#share');
  if (p.hidden === !open) return;
  const inside = p.contains(document.activeElement);
  p.hidden = !open;
  $('#share-link').setAttribute('aria-expanded', String(open));
  if (!open) { if (inside) $('#share-link').focus(); return; }
  p.focus({ preventScroll: true });
  if (form) document.dispatchEvent(new Event('share-open'));
}

const sheet = () => $(root.dataset.sheet === 'links' ? '#share' : '#details');

/// On a phone the details come up from the bottom, one part at a time.
export function openSheet(which) {
  const d = which === 'links' ? $('#share') : sheet();
  if (which) {
    const from = root.dataset.sheet;
    if (from) openSheet(null);
    before = from ? before : document.activeElement;
    root.dataset.sheet = which;
    if (which === 'links') d.hidden = false;
    d.setAttribute('role', 'dialog');
    d.setAttribute('aria-modal', 'true');
    d.setAttribute('aria-label', { versions: 'Versions', links: 'Share links', more: 'More' }[which]);
    d.tabIndex = -1;
    d.focus();
    document.dispatchEvent(new Event('details-open'));
  } else if (root.dataset.sheet) {
    d.removeAttribute('aria-modal');
    if (root.dataset.sheet === 'links') { d.hidden = true; document.dispatchEvent(new Event('share-shut')); }
    else {
      d.removeAttribute('role');
      d.setAttribute('aria-label', 'Details');
    }
    delete root.dataset.sheet;
    if (before) before.focus();
  }
}

/// Tab stays inside an open sheet.
function holdFocus(ev) {
  if (!root.dataset.sheet || ev.key !== 'Tab') return;
  const d = sheet();
  const stops = $$('a[href],button:not(:disabled),input,select', d).filter((x) => x.offsetParent !== null);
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
  $('#side-menu [data-do="theme"] .word').textContent = to;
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

/// How many of them are beside every page.
const RECENT = 5;
let side = null;
let find = null;

export async function refreshPins() {
  side.show();
  await book.reach(RECENT);
  side.show();
}

// --- Search --------------------------------------------------------------------------

/// Up and down go through the field and the rows under it.
function walk(ev) {
  if (ev.key !== 'ArrowDown' && ev.key !== 'ArrowUp') return;
  const stops = [$('#q'), ...$$('#find li a')];
  const at = document.activeElement;
  const li = at.closest('li');
  const to = stops[stops.indexOf(li ? $('a', li) : at) + (ev.key === 'ArrowDown' ? 1 : -1)];
  ev.preventDefault();
  if (to) to.focus();
}

// --- Who is here ---------------------------------------------------------------------

let face = null; // the picture as a URL of this page, and which one it is

/// The profile's picture, or the initials of its name, in every place for
/// it, and the name itself. A picture is only ever an <img> of bytes that are
/// one.
export async function showWho() {
  const p = book.seen()?.profile;
  const which = p?.avatar ? `${p.avatar} ${p.at}` : null;
  if (which !== (face && face.which)) {
    const got = which && await book.avatar();
    if (face) URL.revokeObjectURL(face.url);
    face = got ? { which, url: URL.createObjectURL(new Blob([got.bytes], { type: got.type })) } : null;
  }
  for (const d of $$('.macc .disc, .account .disc, .mine .disc, #me-picture')) {
    showInitials(d, p?.name);
    const old = $('img', d);
    if (old && old.src === face?.url) continue;
    if (old) old.remove();
    if (face) d.append(el('img', { alt: '', src: face.url }));
  }
  // On a page of an own pin: who wrote it.
  if ($('.mine') && $('#pin').dataset.pin) for (const at of ['#author', '#mby-key']) $(at).textContent = p?.name || 'You';
  const seed = await kunai.getSeed();
  if (seed) {
    $('.account .key').textContent = p?.name || short(kunai.K.account_id(seed));
    $('.account .key').classList.toggle('named', !!p?.name);
  }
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
  $('#account').title = o.state === 'none' ? 'More' : 'Account and more';
  await refreshPins();
  if (o.state === 'none') { $('#account').removeAttribute('aria-label'); return; }
  await kunai.ready;
  await showWho();
  $('#account').setAttribute('aria-label', `Account ${$('.account .key').textContent}`);
  try {
    const u = await kunai.usage();
    const words = u.percent === null ? planName(u.account.plan) : `${planName(u.account.plan)}, ${u.percent}%`;
    $('.account .words').textContent = words;
    $('.account .meter span').style.width = `${u.percent || 0}%`;
    $('#account').setAttribute('aria-label', `Account ${$('.account .key').textContent}, ${words}`);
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
  $('#find').close();
  if (document.body.dataset.page === 'editor') document.dispatchEvent(new Event('new-pin')); else location.href = '/';
}

function search() {
  if (phone()) {
    const pq = $('#pq');
    if (pq) pq.focus(); else location.href = '/pins';
    return;
  }
  const d = $('#find');
  if (d.open) { d.close(); return; }
  if (root.dataset.sheet) openSheet(null);
  $('#q').value = '';
  d.showModal();
  find.show();
  $('#q').focus();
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
    if ($('#find').open || $('#side-menu').matches(':popover-open')) return; // the browser shuts these
    if (root.dataset.sheet) openSheet(null);
    else if ($('#share') && !$('#share').hidden) openShare(false);
    else if (root.dataset.rail && !matchMedia('(min-width:1041px)').matches) { openRail(false); railButton().focus(); }
  }
}

const DO = {
  side() { openSide(root.dataset.side === 'shut'); },
  rail() { openRail(!root.dataset.rail); },
  search,
  theme: switchTheme,
  share() { openShare(phone() || $('#share').hidden); },
  'share-close': () => openShare(false),
  'sheet-close': () => openSheet(null),
  'sheet-versions': () => openSheet('versions'),
  'sheet-links': () => openSheet('links'),
  'sheet-more': () => openSheet('more'),
};

export async function shell() {
  side = panel({
    list: $('#mine-list'), count: $('#to-mine .count'), empty: $('#mine-empty'), max: RECENT,
  });
  find = panel({
    scroller: $('#find .results'), search: $('#q'), list: $('#found'), empty: $('#found-empty'), none: $('#found-none'),
    saved: $('#found-saved'), height: 46,
  });
  for (const k of $$('kbd[data-key]')) k.textContent = LABELS[k.dataset.key];
  for (const a of $$('[data-do="new"]')) a.setAttribute('aria-keyshortcuts', 'Alt+N');
  $('#open-search').setAttribute('aria-keyshortcuts', mac ? 'Meta+K' : 'Control+K');
  if (railButton()) railButton().setAttribute('aria-expanded', String(!!root.dataset.rail));
  nameSide();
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
  document.addEventListener('pointerdown', (ev) => {
    const p = $('#share');
    if (p && !p.hidden && !phone() && !ev.target.closest('#share,[data-do="share"]')) openShare(false);
  });
  $('#q').addEventListener('keydown', (ev) => { if (ev.key === 'Enter' && ev.target.value.trim()) find.first()?.click(); });
  $('#find').addEventListener('keydown', walk);
  // A press beside the box lands on the dialog itself.
  $('#find').addEventListener('click', (ev) => { if (ev.target === ev.currentTarget || ev.target.closest('a')) ev.currentTarget.close(); });
  document.addEventListener('book-changed', () => { showPhase(); refreshPins().then(showWho).catch(console.error); });
  document.addEventListener('pins-changed', () => refreshAccount().catch(console.error));
  // Another tab may have made a pin or signed in.
  window.addEventListener('pageshow', (ev) => { if (ev.persisted) refreshAccount().catch(console.error); });
  await refreshAccount();
}
