// The line: the one bar at the bottom of every page, and the one panel that
// can open above it. A page says what the line shows at rest; a panel brings
// what it shows while it is open. Verbs, pins and keys are in the panel that
// "/" opens.
import * as kunai from './kunai.js';
import * as book from './book.js';
import { $, $$, el, icon, day, trap } from './ui.js';
import { matching, pinName } from './rows.js';

const root = document.documentElement;
const line = () => $('#line');
const panel = () => $('#panel');

// --- The line ------------------------------------------------------------------------------

/// What it shows with no panel open, and the panel that is.
let base = null;
let over = null;

/// Everything a state can have. `acts` are buttons `{id, label, run, href,
/// main, disabled, name, pressed}`; `input` is a field `{id, label, holder,
/// value, typed, enter}`; `tap` is what a press on the words does.
const EMPTY = { icon: 'mk', pre: '', text: '', sub: '', tap: null, input: null, acts: [], esc: null, slash: false, progress: null };

function draw() {
  const s = over ? { ...EMPTY, ...over.state, esc: over.state.esc || (() => close()) } : { ...EMPTY, ...base };
  const bar = line();
  const held = document.activeElement;
  const pressed = $('#line-acts').contains(held);
  bar.dataset.state = over ? over.name : base?.name || 'rest';
  $('.i', bar).replaceChildren(icon(s.icon, s.icon === 'mk' ? 22 : 18));
  $('#line-pre').replaceChildren(...[s.pre].flat());
  words(s);
  field(s.input);
  $('#line-acts').replaceChildren(...s.acts.filter(Boolean).map(button));
  const key = $('#line-key');
  key.hidden = !s.esc && !s.slash;
  key.setAttribute('aria-label', s.esc ? s.escName || 'Close' : 'Find or do something');
  $('kbd', key).textContent = s.esc ? 'Esc' : '/';
  key.run = s.esc || (() => openLine());
  const fill = $('.fill', bar);
  fill.style.width = `${s.progress ?? 0}%`;
  for (const [k, v] of [['role', 'progressbar'], ['aria-label', 'Upload progress'], ['aria-valuemin', 0], ['aria-valuemax', 100], ['aria-valuenow', s.progress]]) if (s.progress === null) fill.removeAttribute(k); else fill.setAttribute(k, v);
  if (s.progress === null) fill.setAttribute('aria-hidden', 'true'); else fill.removeAttribute('aria-hidden');
  stops();
  if (held?.id && !held.isConnected && bar.contains($(`#${held.id}`))) $(`#${held.id}`).focus();
  // A button that was pressed is grey while it works and may be another one
  // after: the focus waits for it, unless it was taken elsewhere meanwhile.
  const now = document.activeElement;
  const gone = !now || now === document.body || now.disabled;
  waits = gone && (waits || pressed);
  if (!waits) return;
  const to = $('#line-acts .main:not(:disabled)') || $('#line-acts > :not(:disabled)');
  if (to) { to.focus(); stops(to); waits = false; }
}
let waits = false;

function words(s) {
  const old = $('#line-text');
  const run = s.tap || (s.slash ? () => openLine() : null);
  const at = el(run ? 'button' : 'div', { id: 'line-text', type: run ? 'button' : null, 'aria-label': s.tapName || null, title: s.text }, el('span', { class: 't' }, s.text), s.sub ? el('span', { class: 's' }, s.sub) : null);
  at.run = run;
  at.hidden = !!s.input;
  old.replaceWith(at);
}

/// A field stays the same element while its state is drawn again, so that
/// what is typed and the place in it stay.
function field(f) {
  let at = $('#line input');
  if (!f) { at?.remove(); return; }
  if (at?.id !== f.id || !at.does) {
    at?.remove();
    at = el('input', { id: f.id, type: 'text', autocomplete: 'off', spellcheck: 'false', maxlength: f.max || 400, autocapitalize: 'off' });
    at.value = f.value || '';
    $('#line-text').after(at);
    at.addEventListener('input', () => { at.does.value = at.value; at.does.typed?.(at.value); });
    at.addEventListener('focus', () => at.does.focus?.());
    at.addEventListener('blur', () => at.does.blur?.());
    at.addEventListener('keydown', (ev) => { if (ev.key === 'Enter' && !ev.isComposing && at.does.enter) { ev.preventDefault(); at.does.enter(at.value); } });
  }
  at.does = f;
  at.setAttribute('aria-label', f.label);
  at.placeholder = f.holder || '';
}

function button(a) {
  const same = $$('#line-acts > *').find((x) => x.id === a.id && (x.tagName === 'A') === !!a.href);
  const b = same || el(a.href ? 'a' : 'button', { id: a.id, type: a.href ? null : 'button' });
  b.className = `act${a.main ? ' main' : ''}`;
  if (b.textContent !== a.label) b.textContent = a.label;
  if (a.href) b.href = a.href; else b.disabled = !!a.disabled;
  for (const [k, v] of [['aria-label', a.name], ['aria-pressed', a.pressed], ['download', a.download]]) if (v === undefined || v === null) b.removeAttribute(k); else b.setAttribute(k, v);
  b.run = a.run;
  return b;
}

/// The line is one stop for Tab; the arrows go along it.
const along = () => $$('button,a[href],input', line()).filter((x) => !x.hidden && !x.disabled);
function stops(at) {
  const all = along();
  const one = all.includes(at) ? at : all.includes(document.activeElement) ? document.activeElement : $('input', line()) || all.find((x) => x.classList.contains('main')) || all[0];
  for (const x of all) x.tabIndex = x === one ? 0 : -1;
}

function walk(ev) {
  const all = along();
  const i = all.indexOf(ev.target);
  if (i < 0 || ev.ctrlKey || ev.metaKey || ev.altKey) return;
  const t = ev.target;
  if (t.tagName === 'INPUT') {
    // Inside a field the arrows belong to it, until they reach its end.
    const end = ev.key === 'ArrowRight' && t.selectionStart === t.value.length;
    const start = ev.key === 'ArrowLeft' && t.selectionEnd === 0;
    if (!end && !start) return;
  }
  const to = { ArrowRight: all[i + 1], ArrowLeft: all[i - 1], Home: all[0], End: all[all.length - 1] }[ev.key];
  if (!to) return;
  ev.preventDefault();
  stops(to);
  to.focus();
}

/// What the line shows when nothing is open above it.
export function rest(state) {
  base = state;
  draw();
}
export const resting = () => base;
/// Change some of what the line shows, at rest or for the panel `name`.
export function update(some, name) {
  if (name) { if (over?.name === name) Object.assign(over.state, some); } else base = { ...base, ...some };
  draw();
}

/// Tell whoever does not see the line what changed on it.
export function tell(text) {
  const s = $('#said');
  s.textContent = '';
  requestAnimationFrame(() => { s.textContent = text; });
}

/// One grey row above the line, or none.
export function note(...kids) {
  $('#under-line').replaceChildren(...kids);
  $('#under-line').hidden = !kids.length;
}

// --- The panel -------------------------------------------------------------------------------

/// Open `body` above the line. `state` is what the line shows meanwhile.
/// Whatever was open closes. `closed` is called when this one is.
export function open(name, { label, body, state = {}, focus, closed, role = 'dialog' }) {
  const back = over ? over.back : document.activeElement;
  if (over) put();
  over = { name, state, back, id: back?.id, closed };
  const p = panel();
  p.replaceChildren(...[body].flat().filter(Boolean));
  delete p.dataset.loaded;
  p.dataset.panel = name;
  p.setAttribute('role', role);
  p.setAttribute('aria-label', label);
  p.scrollTop = 0;
  p.hidden = false;
  root.dataset.panel = name;
  line().setAttribute('aria-controls', 'panel');
  draw();
  const at = focus === undefined ? $$('button,a[href],input,select,textarea', p).find((x) => x.offsetParent) || p : focus;
  (typeof at === 'string' ? $(at) : at)?.focus();
  return p;
}

/// Take the panel's own things back before another one opens.
function put() {
  const was = over;
  over = null;
  was.closed?.();
  // What the page keeps for itself goes back to where it waits.
  for (const x of $$('[data-kept]', panel())) $('#kept').append(x);
  delete root.dataset.panel;
  delete panel().dataset.typing;
  panel().hidden = true;
  panel().replaceChildren();
  line().removeAttribute('aria-controls');
  return was;
}

export function close(refocus = true) {
  if (!over) return;
  const was = put();
  draw();
  if (!refocus) return;
  const to = was.back?.isConnected && was.back !== document.body && was.back.offsetParent ? was.back : was.id ? $(`#${CSS.escape(was.id)}`) : null;
  if (to) to.focus(); else if (document.activeElement === document.body || !document.activeElement) $('#main').focus({ preventScroll: true });
}

export const opened = () => over?.name || null;

/// A question with its answers in the line: `acts` are its buttons.
export function ask(name, { label, title, words: said = [], icon: i = 'alert', acts, text, closed, esc }) {
  return open(name, {
    label, closed, role: 'alertdialog', focus: `#${acts.find((a) => a.main)?.id || acts[0].id}`,
    body: el('div', { class: 'pad said-by', role: 'alert' }, title ? el('p', { class: 'strong' }, title) : null, ...said.map((w) => (typeof w === 'string' ? el('p', {}, w) : w)), el('p', { class: 'strong', id: 'ask-problem' })),
    state: { icon: i, text: text || label, acts, esc },
  });
}

// --- The open line ------------------------------------------------------------------------------

/// What the page adds to the verbs: `() => [[key, label, run | href, id]]`,
/// in the order they are shown.
let verbs = () => [];
export function setVerbs(f) { verbs = f; }

const go = (href) => () => { location.href = href; };

function newPin() {
  close(false);
  if (document.body.dataset.page === 'editor') document.dispatchEvent(new Event('new-pin')); else location.href = '/';
}

export async function openLine({ typing = false } = {}) {
  if (over?.name === 'open') { $('#line-field').focus(); return; }
  const own = verbs();
  const all = [['N', 'New', newPin, 'verb-new'], ...own, ['P', 'All pins', go('/pins'), 'verb-pins'], ['U', 'You', go('/me'), 'verb-you']];
  const keys = new Map(all.map((v) => [v[0], v]));
  const run = (v) => { if (over?.name === 'open') close(); v[2](); };
  const bar = el('div', { class: 'verbs', role: 'group', 'aria-label': 'Do something' }, ...all.map((v) => el('button', { type: 'button', id: v[3], 'aria-keyshortcuts': v[0], onclick: () => run(v) }, el('kbd', { 'aria-hidden': 'true' }, v[0]), v[1])));
  const found = el('ul', { class: 'found', id: 'found', 'aria-label': 'Your pins' });
  const status = el('p', { class: 'quiet', id: 'found-none', role: 'status', hidden: true });
  const show = () => list(found, status, bar);
  const p = open('open', {
    label: 'Find or do something', body: [bar, found, status], closed: () => document.removeEventListener('book-changed', show),
    focus: panel(),
    state: {
      icon: 'search',
      input: {
        id: 'line-field', label: 'Find a pin, or do something', holder: 'Find a pin, or do something', typed: show,
        // Read all of the list before the first letter, so that what is asked
        // of the server cannot depend on what is typed.
        focus: () => { p0().dataset.typing = 'true'; book.all().then(() => { if ($('#line-field')) $('#line-field').dataset.ready = 'true'; show(); }).catch(console.warn); },
        blur: () => { delete p0().dataset.typing; },
        enter: () => { if ($('#line-field').value.trim()) $('a', found)?.click(); },
      },
    },
  });
  p.onkeys = (ev) => {
    if (ev.ctrlKey || ev.metaKey || ev.altKey || ev.target.id === 'line-field') return;
    const v = keys.get(ev.key.toUpperCase());
    const a = /^[1-9]$/.test(ev.key) ? $(`a[data-n="${ev.key}"]`, found) : null;
    if (v || a) { ev.preventDefault(); if (v) run(v); else a.click(); return; }
    // Any other letter starts a search, and "/" puts the cursor there.
    if (ev.key === '/') { ev.preventDefault(); $('#line-field').focus(); } else if (ev.key.length === 1 && ev.key !== ' ') $('#line-field').focus();
  };
  document.addEventListener('book-changed', show);
  show();
  if (typing) $('#line-field').focus();
  if (await kunai.getSeed()) await book.reach(9).then(show).catch(console.warn);
}
const p0 = () => panel();

/// The pins under the verbs: the first nine, or those that the words name.
/// The words stay in this browser, which has all the names.
const MOST = 40;
function list(ul, status, bar) {
  const q = $('#line-field')?.value.trim() || '';
  bar.hidden = !!q;
  const { rows, total, whole } = book.list();
  const top = book.seen();
  const here = $('#pin')?.dataset.pin;
  const pins = matching(rows, q);
  const links = q ? matching(top?.saved || [], q) : [];
  const back = document.activeElement?.closest?.('#found a')?.getAttribute('href');
  const row = (href, name, sub, date, i, extra = {}) => el('li', {}, el('a', { href, 'data-n': i < 9 ? i + 1 : null, ...extra }, i < 9 ? el('kbd', { 'aria-hidden': 'true' }, String(i + 1)) : null, el('span', { class: 'name' }, name), sub ? el('span', { class: 'sub' }, sub) : null, date ? el('span', { class: 'sub date' }, date) : null));
  let items = pins.slice(0, q ? MOST : 9).map((p, i) => row(`/p/${p.pin}`, pinName(p), `v${p.n || 1}`, day(p.updated || p.created || 0), i, { 'aria-current': p.pin === here ? 'page' : null, onclick: () => kunai.rememberIndex(p.pin, p.index) }));
  items.push(...links.slice(0, 10).map((s, i) => row(s.link, s.name, s.ended ? 'Ended' : 'Saved link', null, items.length + i)));
  // Whoever has no key yet finds the pins that the operator names.
  if (!top && !q) items = $$('#official a').map((a, i) => row(a.getAttribute('href'), a.dataset.name, 'Official', null, i));
  ul.replaceChildren(...items);
  if (back) $$('a', ul).find((a) => a.getAttribute('href') === back)?.focus();
  const { trouble, phase, found } = book.state;
  const words = trouble ? `The last change to this list is only on this device: ${trouble}. It goes to your account when it can.`
    : phase === 'rebuilding' ? `Your list of pins is missing here. Looking for your pins${found ? `: ${found} found` : ''}…`
      : q && !items.length && (whole || !top) ? 'No pin has that name.' : !q && top && !total ? 'Nothing pinned yet. Your pins will show up here.' : pins.length > MOST ? `${pins.length - MOST} more in All pins.` : '';
  status.textContent = words;
  status.hidden = !words;
}

// --- Keys ----------------------------------------------------------------------------------------

const writes = (t) => t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName)) && !/^(checkbox|radio|button|submit)$/.test(t.type);

function key(ev) {
  if (ev.defaultPrevented || ev.isComposing) return;
  const cmd = (ev.ctrlKey || ev.metaKey) && !ev.altKey && !ev.shiftKey;
  if (ev.code === 'KeyN' && ((ev.altKey && !ev.ctrlKey && !ev.metaKey && !ev.shiftKey) || cmd)) { ev.preventDefault(); newPin(); return; }
  if (ev.code === 'KeyK' && cmd) { ev.preventDefault(); if (over?.name === 'open') close(); else if ($('#line input#find')) $('#find').focus(); else openLine({ typing: true }); return; }
  if (ev.key === 'Escape') {
    const esc = over ? over.state.esc || close : base?.esc;
    if (esc) { ev.preventDefault(); esc(); }
    return;
  }
  if (over && ev.key === 'Tab') { trap(ev, $('#dock')); return; }
  if (over?.name === 'open') { panel().onkeys?.(ev); return; }
  if (ev.key === '/' && !cmd && !ev.altKey && !writes(ev.target) && !over) {
    ev.preventDefault();
    if ($('#line input#find')) $('#find').focus(); else openLine();
  }
}

// --- Theme -----------------------------------------------------------------------------------------

export function isLight() {
  const t = root.dataset.theme;
  return t === 'light' || (t !== 'dark' && matchMedia('(prefers-color-scheme:light)').matches);
}

/// The first press leaves the system's setting; a press that lands on what
/// the system says goes back to following it.
export function switchTheme() {
  const to = isLight() ? 'dark' : 'light';
  const system = matchMedia('(prefers-color-scheme:light)').matches ? 'light' : 'dark';
  root.dataset.theme = to === system ? 'auto' : to;
  try { if (to === system) localStorage.removeItem('kunai-theme'); else localStorage.setItem('kunai-theme', to); } catch (_) { /* storage is off: the choice lasts for this page */ }
}

// --- Ready -------------------------------------------------------------------------------------------

export function wireLine() {
  $('#dock').addEventListener('click', (ev) => {
    const b = ev.target.closest('#line button, #line a');
    if (!b || !b.run || b.disabled) return;
    if (b.tagName === 'A') ev.preventDefault();
    b.run(ev);
  });
  line().addEventListener('keydown', walk);
  line().addEventListener('focusin', (ev) => stops(ev.target));
  document.addEventListener('keydown', key);
  // A press beside the open line puts it away; other panels hold something
  // the person may be in the middle of.
  document.addEventListener('pointerdown', (ev) => { if (over?.name === 'open' && !$('#dock').contains(ev.target)) close(false); });
  // Keep the line above a phone's keyboard, where that covers the page.
  const v = window.visualViewport;
  if (v) {
    const lift = () => root.style.setProperty('--keys', v.scale > 1.01 ? '0px' : `${Math.max(0, Math.round(innerHeight - v.height - v.offsetTop))}px`);
    v.addEventListener('resize', lift);
    v.addEventListener('scroll', lift);
  }
  // Until a page says more, the line works with what the server wrote on it.
  const key0 = $('#line-key');
  if (!base) {
    if (!key0.hidden) key0.run = () => openLine();
    const words = $('#line-text');
    if (words.dataset.opens) {
      const b = el('button', { type: 'button', id: 'line-text', hidden: words.hidden }, ...words.childNodes);
      b.run = () => openLine();
      words.replaceWith(b);
    }
    stops();
  }
}
