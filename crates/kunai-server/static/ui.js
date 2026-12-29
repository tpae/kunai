// Small helpers for building and wiring the page.

export const $ = (s, from = document) => from.querySelector(s);
export const $$ = (s, from = document) => [...from.querySelectorAll(s)];

export function el(tag, attrs = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === null || v === undefined || v === false) continue;
    if (k === 'class') e.className = v;
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v === true ? '' : v);
  }
  e.append(...kids.flat().filter((k) => k !== null && k !== undefined && k !== false));
  return e;
}

const SVG = 'http://www.w3.org/2000/svg';

/// An icon of the page's sprite; with a label when it says something alone.
export function icon(name, size, label) {
  const s = document.createElementNS(SVG, 'svg');
  s.setAttribute('width', size);
  s.setAttribute('height', size);
  if (label) {
    s.setAttribute('role', 'img');
    s.setAttribute('aria-label', label);
    s.classList.add('dim');
  } else {
    s.setAttribute('aria-hidden', 'true');
  }
  const u = document.createElementNS(SVG, 'use');
  u.setAttribute('href', `#i-${name}`);
  s.append(u);
  return s;
}

/// Another icon in the same place: nothing is taken out of the page.
export function setIcon(where, name) {
  const u = $('use', where);
  if (u.getAttribute('href') !== `#i-${name}`) u.setAttribute('href', `#i-${name}`);
}

/// Words, where they are not those already.
export function say(node, words) {
  if (node && node.textContent !== words) node.textContent = words;
}

/// A bar that fills, as the server draws it (`meter` in pages.rs).
export function bar() {
  const s = document.createElementNS(SVG, 'svg');
  const r = document.createElementNS(SVG, 'rect');
  for (const [k, v] of [['viewBox', '0 0 1 1'], ['preserveAspectRatio', 'none']]) s.setAttribute(k, v);
  for (const [k, v] of [['width', 1], ['height', 1], ['transform', 'scale(0 1)']]) r.setAttribute(k, v);
  s.append(r);
  return s;
}

/// How much of a bar is filled, 0 to 1. It is scaled, not made wider.
export const fill = (bar, part) => $('rect', bar).setAttribute('transform', `scale(${Math.max(0, Math.min(1, part || 0)).toFixed(4)} 1)`);

// --- Arriving and leaving ---------------------------------------------------------
//
// What moves, for how long and along which curve is in the style sheet; this
// gives and takes the classes.

const root = document.documentElement;
document.addEventListener('animationend', (ev) => { if (ev.target.classList) ev.target.classList.remove('arrive', 'room', 'close-up'); });

/// Whether a part of the page is still an outline (`data-wait`, theme.js).
export const waits = (part) => (root.dataset.wait || '').split(' ').includes(part);

/// Put what is ready in the place of its outline: `nodes` fade in there.
export function settle(part, ...nodes) {
  const left = (root.dataset.wait || '').split(' ').filter((x) => x && x !== part);
  if (left.length) root.dataset.wait = left.join(' '); else delete root.dataset.wait;
  arrive(...nodes);
}

export function arrive(...nodes) {
  for (const n of nodes) if (n) n.classList.add('arrive');
}

/// Let `node` fade out, then take it away. For everybody but the eye it is
/// gone at once.
export function leave(node, then = () => {}) {
  node.inert = true;
  node.removeAttribute('id');
  node.classList.add('going');
  const [a] = node.getAnimations?.().filter((x) => x.animationName === 'leave') || [];
  const done = () => { node.remove(); then(); };
  if (a) a.finished.then(done, done); else done();
}

/// Make the rows of `list` those of `items`, keeping every row that is there
/// already. `nodes` is the memory of the list: a map from `key(item)` to its
/// row. A row is drawn anew only when `sign(item)` changed. Once the list was
/// there (`moves`), a new row fades in and the others make room, and a row
/// that is gone fades out before they close up.
export function rows(list, items, nodes, { key, sign, draw, moves = true }) {
  const was = [...nodes.keys()];
  const now = items.map(key);
  const staying = new Set(now);
  const gone = was.filter((k) => !staying.has(k));
  const focus = list.contains(document.activeElement) ? document.activeElement : null;
  const [had, tag] = [focus?.closest('li')?.dataset.id, focus?.localName];
  const kept = was.filter((k) => staying.has(k));
  const at = new Map(kept.map((k, i) => [k, i]));
  const close = (from) => { if (moves) for (const k of now.slice(from)) if (at.has(k)) nodes.get(k)?.li.classList.add('close-up'); };
  for (const k of gone) {
    const { li } = nodes.get(k);
    nodes.delete(k);
    if (moves && was.length) leave(li, () => close(was.indexOf(k))); else li.remove();
  }
  let after = null;
  items.forEach((item, i) => {
    const k = now[i];
    const s = sign(item);
    let n = nodes.get(k);
    const old = n?.li;
    if (!n || n.sign !== s) {
      n = { li: draw(item), sign: s };
      nodes.set(k, n);
      if (old) old.replaceWith(n.li); else if (moves && was.length) arrive(n.li);
    }
    // Down by what came in above it, or taken up from where it was.
    if (moves && old && i !== at.get(k)) n.li.classList.add(i > at.get(k) ? 'room' : 'arrive');
    let next = after ? after.nextElementSibling : list.firstElementChild;
    while (next && next !== n.li && next.classList.contains('going')) next = next.nextElementSibling;
    if (next !== n.li) list.insertBefore(n.li, next);
    after = n.li;
  });
  // Remembered in the order in which they are shown: what is below a row that goes depends on it.
  for (const k of now) { const n = nodes.get(k); nodes.delete(k); nodes.set(k, n); }
  if (had && !document.activeElement?.closest?.('li')) $(tag, nodes.get(had)?.li || list)?.focus();
}

export async function copy(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch (_) {
    return false;
  }
}

/// Say `text` in a node for a moment.
export function flash(node, text, ms = 1400) {
  if (node.dataset.was === undefined) node.dataset.was = node.textContent;
  node.textContent = text;
  arrive(node);
  clearTimeout(node.flashing);
  node.flashing = setTimeout(() => {
    node.textContent = node.dataset.was;
    arrive(node);
    delete node.dataset.was;
  }, ms);
}

/// `612 B`, `4.2 kB`, `84 MB`: as the server writes them.
export function size(n) {
  if (n < 1000) return `${n} B`;
  const [div, unit] = n < 1e6 ? [1e3, 'kB'] : n < 1e9 ? [1e6, 'MB'] : [1e9, 'GB'];
  const v = n / div;
  return `${(v < 100 ? v.toFixed(1) : v.toFixed(0)).replace(/\.0$/, '')} ${unit}`;
}

/// Limits, in the units they are set in: `100 MiB`.
export function human(n) {
  if (n === null || n === undefined) return 'no limit';
  for (const [u, name] of [[2 ** 30, 'GiB'], [2 ** 20, 'MiB'], [2 ** 10, 'KiB']]) {
    if (n >= u) return `${Math.round((n / u) * 10) / 10} ${name}`;
  }
  return `${n} bytes`;
}

export const day = (ts) => new Date(ts * 1000).toISOString().slice(0, 10);
/// The first letters of the first two words of a name, where no picture is.
export function showInitials(disc, name) {
  const words = (name || '').split(/\s+/).filter(Boolean).slice(0, 2);
  const letters = words.map((w) => [...w][0]).join('').toUpperCase();
  const old = $('.ini', disc);
  if (old && letters) say(old, letters);
  else if (old) old.remove();
  else if (letters) disc.append(el('span', { class: 'ini', 'aria-hidden': 'true' }, letters));
}

export const short = (k) => (k.length <= 9 ? k : `${k.slice(0, 4)}…${k.slice(-4)}`);
export const count = (n, one, many = `${one}s`) => `${n.toLocaleString('en-US')} ${n === 1 ? one : many}`;

export const KIND_ICON = { text: 'doc', code: 'code', html: 'win', data: 'tbl', folder: 'folder' };

export function fileIcon(name) {
  const e = name.includes('.') ? name.split('.').pop().toLowerCase() : '';
  if (['png', 'jpg', 'jpeg', 'gif', 'webp', 'svg', 'avif', 'ico'].includes(e)) return 'img';
  if (['md', 'markdown', 'txt', ''].includes(e)) return 'doc';
  if (['csv', 'tsv'].includes(e)) return 'tbl';
  if (['html', 'htm'].includes(e)) return 'win';
  return 'code';
}

export const mac = /Mac|iPhone|iPad/.test(navigator.platform || '');
export const phone = () => matchMedia('(max-width:760px)').matches;

/// Hand the person bytes to keep as a file.
export function save(bytes, name, type = 'application/octet-stream') {
  const url = URL.createObjectURL(new Blob([bytes], { type }));
  el('a', { href: url, download: name }).click();
  setTimeout(() => URL.revokeObjectURL(url), 60000);
}

/// A single text holds one block.
export const TEXT_MAX = 1024 * 1024 - 64;
export const bytesOf = (text) => new TextEncoder().encode(text).length;

/// What to know before pinning: a title, words or nodes, and buttons.
export const alertBox = (title, words, buttons = []) => el('div', { class: 'alert', role: 'alert' }, icon('alert', 20),
  el('span', { class: 'said' }, el('strong', {}, title), ...[words].flat().map((w) => (typeof w === 'string' ? el('span', {}, w) : w))), ...buttons);

/// `n` bytes of text are more than one text holds; `plan` if more than the
/// plan has room for in one file.
export function tooLongWords(n, instead = 'Pin it as a file instead, or remove something.') {
  const file = limits().file_size;
  const plan = !!file && n > file;
  const name = planName().toLowerCase();
  return plan ? { plan, title: `This is over the ${name} limit`, words: `This pin is ${size(n)} and the ${name} plan holds ${human(file)} in one file. Remove something, or get more room.` }
    : { plan, title: 'This is too long for one text', words: `It is ${size(n)}, and a text holds ${human(1 << 20)}. ${instead}` };
}

/// Title and words for what the scan found in a text about to be pinned.
export const secretWords = (hits) => [hits.length === 1 ? `Line ${hits[0].line} looks like a secret key` : `${hits.length} lines look like secret keys`,
  `${hits.length === 1 ? `It looks like: ${hits[0].kind}.` : `${hits.slice(0, 5).map((h) => `Line ${h.line}: ${h.kind}`).join('. ')}.`} Take it out before you pin: every version is kept until you unpin it, and whoever reads it may keep a copy.`];

/// `+2 −1` of a `K.line_diff`, or nothing.
export function tally(diff) {
  const n = (op) => diff.filter((l) => l.op === op).length;
  return n('+') || n('-') ? `+${n('+')} −${n('-')}` : '';
}

/// A `K.line_diff` with three lines around each change, like every diff.
export function drawDiff(box, diff) {
  const near = new Set();
  diff.forEach((l, i) => { if (l.op !== ' ') for (let j = i - 3; j <= i + 3; j++) near.add(j); });
  const rows = [];
  let a = 0;
  let b = 0;
  let skipped = 0;
  const flush = () => { if (skipped) rows.push(el('div', { class: 'skip-lines' }, `${skipped} unchanged ${skipped === 1 ? 'line' : 'lines'}`)); skipped = 0; };
  diff.forEach((l, i) => {
    if (l.op !== '+') a++;
    if (l.op !== '-') b++;
    if (!near.has(i)) { skipped++; return; }
    flush();
    rows.push(el('div', { class: l.op === '+' ? 'add' : l.op === '-' ? 'del' : null }, el('span', { class: 'no' }, String(l.op === '-' ? a : b)),
      el('span', { class: 'mark' }, l.op === '-' ? '−' : l.op), el('code', {}, l.text)));
  });
  flush();
  if (diff.length && !near.size) { box.replaceChildren(el('p', { class: 'none' }, 'Only the end of the last line changed.')); return; }
  box.replaceChildren(rows.length ? el('div', { class: 'diffs' }, ...rows.slice(0, 4000)) : el('p', { class: 'none' }, 'No changes yet.'));
}

/// The warning before a link is made that reaches what the scans found.
/// Older versions count too: a link that follows the latest opens them.
export function secretsIn(found) {
  const where = (f) => `${f.path ? `${f.path}, line` : 'Line'} ${f.line} in v${f.n}: ${f.kind}`;
  return el('div', { class: 'alert', id: 'share-secrets', role: 'alert' }, icon('alert', 20),
    el('span', { class: 'said' }, el('strong', {}, found.length === 1 ? 'This link would show what looks like a secret key' : `This link would show ${found.length} lines that look like secret keys`),
      el('ul', {}, ...found.slice(0, 5).map((f) => el('li', {}, where(f)))), found.length > 5 ? el('span', {}, `And ${found.length - 5} more.`) : null,
      el('span', {}, `Whoever has the link can read ${found.length === 1 ? 'it' : 'them'}, in older versions too.`)));
}

/// `3 minutes`, `7 days`: about how long.
export function span(secs) {
  const n = (x, unit) => count(Math.floor(x), unit);
  if (secs < 60) return 'less than a minute';
  if (secs < 3600) return n(secs / 60, 'minute');
  if (secs < 86400) return n(secs / 3600, 'hour');
  return n(secs / 86400, 'day');
}

/// What the instance's default plan allows: the plan of a new pin.
export const limits = () => JSON.parse(document.body.dataset.limits || '{}');
export const planName = (p = document.body.dataset.plan || 'free') => p[0].toUpperCase() + p.slice(1);

/// Give the view buttons and the sortable headers of `root` their work.
export function wireView(root) {
  for (const seg of $$('.view-as', root)) {
    seg.addEventListener('click', (ev) => {
      const b = ev.target.closest('[data-show]');
      if (!b) return;
      for (const x of $$('[data-show]', seg)) {
        const on = x === b;
        x.setAttribute('aria-pressed', String(on));
        const shown = $(`.as-${x.dataset.show}`, seg.parentElement);
        if (shown) shown.hidden = !on;
      }
    });
  }
  for (const t of $$('table.rows', root)) sortable(t);
}

/// Each press on a header: up, down, then the order of the file again.
function sortable(table) {
  const body = $('tbody', table);
  const heads = $$('thead th', table);
  const rows = [...body.rows];
  let by = -1;
  let dir = 0;
  const number = (s) => Number(s.replace(/,/g, ''));
  heads.forEach((th, i) => {
    $('button', th).addEventListener('click', () => {
      if (by !== i) {
        by = i;
        dir = 1;
      } else if (dir === 1) {
        dir = -1;
      } else {
        by = -1;
        dir = 0;
      }
      heads.forEach((h, j) => {
        h.setAttribute('aria-sort', j !== by ? 'none' : dir > 0 ? 'ascending' : 'descending');
        $('.dir', h).textContent = j !== by ? '' : dir > 0 ? '↑' : '↓';
      });
      if (by < 0) {
        body.append(...rows);
        return;
      }
      const num = th.classList.contains('num');
      // Empty cells stay at the end, whichever way the rest goes.
      const keyed = rows.map((r) => [r.cells[i].textContent.trim(), r]);
      keyed.sort(([a], [b]) => {
        if (!a || !b) return (a ? 0 : 1) - (b ? 0 : 1);
        return dir * (num ? number(a) - number(b) : a.localeCompare(b, undefined, { numeric: true }));
      });
      body.append(...keyed.map((k) => k[1]));
    });
  });
}

/// Line numbers that select: press one, then another with shift. They are
/// one stop for the keyboard; the arrows move between them. Returns what is
/// selected (everything, when nothing is), or null when there are no lines.
export function wireLines(root, changed) {
  const lines = $$('.ln', root);
  if (!lines.length) return null;
  let a = 0;
  let b = 0;
  const no = lines.map((l) => $('.no', l));
  no.forEach((n, i) => {
    n.setAttribute('role', 'button');
    n.setAttribute('aria-label', `Line ${i + 1}`);
    n.tabIndex = i ? -1 : 0;
  });
  const pick = (i, extend) => {
    if (extend && a) {
      b = i + 1;
    } else if (a === i + 1 && b === i + 1) {
      a = 0;
      b = 0;
    } else {
      a = i + 1;
      b = i + 1;
    }
    const lo = Math.min(a, b);
    const hi = Math.max(a, b);
    lines.forEach((l, j) => l.classList.toggle('sel', lo > 0 && j + 1 >= lo && j + 1 <= hi));
    if (changed) changed();
  };
  root.addEventListener('click', (ev) => {
    const i = no.indexOf(ev.target.closest('.no'));
    if (i >= 0) pick(i, ev.shiftKey);
  });
  root.addEventListener('keydown', (ev) => {
    const i = no.indexOf(ev.target);
    if (i < 0) return;
    if (ev.key === 'Enter' || ev.key === ' ') {
      ev.preventDefault();
      pick(i, ev.shiftKey);
      return;
    }
    const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: no.length - 1 }[ev.key];
    if (to === undefined || !no[to]) return;
    ev.preventDefault();
    no[i].tabIndex = -1;
    no[to].tabIndex = 0;
    no[to].focus();
  });
  return {
    label() {
      if (!a) return lines.length === 1 ? '1' : `1–${lines.length}`;
      return a === b ? `L${a}` : `L${Math.min(a, b)}–L${Math.max(a, b)}`;
    },
    text() {
      const some = lines.slice(a ? Math.min(a, b) - 1 : 0, a ? Math.max(a, b) : undefined);
      return `${some.map((l) => $('code', l).textContent.replace(/\n$/, '')).join('\n')}\n`;
    },
  };
}

/// The one way for text to become HTML or a script's address, which the
/// policy of the pages asks for where the browser knows Trusted Types. HTML
/// is only ever what kunai-render wrote, which sanitizes it; a script's address
/// is only ever a `blob:` that folder.js made of files it checked.
const rules = {
  createHTML: (html) => html,
  createScriptURL: (url) => {
    if (!url.startsWith('blob:')) throw new TypeError('not a script of this app');
    return url;
  },
};
export const trusted = window.trustedTypes ? trustedTypes.createPolicy('kunai', rules) : rules;

/// Copy, and say so on a button that is only an icon.
export async function copyBy(b, text) {
  const good = await copy(text);
  if (b.dataset.said) return good;
  const svg = $('svg', b);
  const label = b.getAttribute('aria-label');
  const was = $('use', svg).getAttribute('href').slice(3);
  const show = (name) => { setIcon(svg, name); arrive(svg); };
  b.dataset.said = 'true';
  b.setAttribute('aria-label', good ? 'Copied' : 'Copy failed');
  show(good ? 'check' : 'x');
  setTimeout(() => { show(was); b.setAttribute('aria-label', label); delete b.dataset.said; }, 1400);
  return good;
}
