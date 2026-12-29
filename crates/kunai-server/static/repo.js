// A repository's branches, tags and history, for its owner. The names are
// sealed: they are opened in this browser, put in the page and behind the #
// of its address, which no browser sends. The server is asked for versions,
// by number or by the address of their block.
import * as kunai from './kunai.js';
import { $, el, icon, setIcon, leave, count, size, day } from './ui.js';

const BRANCHES = 'refs/heads/';
const TAGS = 'refs/tags/';
const isTag = (full) => full.startsWith(TAGS);
/// As it is said to a person.
export const said = (full) => (isTag(full) ? full.slice(TAGS.length) : full.replace(BRANCHES, ''));
/// `branch dev`, `tag v1.0`.
export const kindly = (full) => `${isTag(full) ? 'tag' : 'branch'} ${said(full)}`;

const encodePath = (p) => p.split('/').filter(Boolean).map(encodeURIComponent).join('/');

/// The one segment that stands for a name in an address: `@dev`,
/// `@feature%2Fx`, `@tags%2Fv1.0`.
function segment(full) {
  const n = said(full);
  if (isTag(full)) return `@${encodeURIComponent(`tags/${n}`)}`;
  return `@${encodeURIComponent(/^(tags|heads)\//.test(n) ? `heads/${n}` : n)}`;
}

function named(seg) {
  const n = decodeURIComponent(seg.slice(1));
  return n.startsWith('tags/') ? TAGS + n.slice(5) : BRANCHES + n.replace(/^heads\//, '');
}

/// What an address says behind the #: `{ref, path}` with the full name of a
/// branch or tag, or null for the default branch, or `{compare: [a, b]}`.
export function where(hash) {
  try {
    const segs = hash.replace(/^#/, '').split('/');
    if (segs[0] === 'compare' && segs.length === 3) {
      const side = (s) => (s.startsWith('@') ? { ref: named(s) } : /^v[1-9]\d*$/.test(s) ? { n: Number(s.slice(1)) } : null);
      const sides = segs.slice(1).map(side);
      if (sides.every(Boolean)) return { ref: null, path: '', compare: sides };
    }
    const ref = segs[0].startsWith('@') && segs[0].length > 1 ? named(segs[0]) : null;
    return { ref, path: ref || segs[0] === '' ? segs.slice(1).filter(Boolean).map(decodeURIComponent).join('/') : '' };
  } catch (_) { return { ref: null, path: '' }; } // not percent-encoded
}

/// What to put behind the # for a path of a branch; '' for the top of the
/// default branch.
export function hashOf(ref, main, path) {
  const at = ref && ref !== main ? segment(ref) : '';
  return at || path ? `#${at}/${encodePath(path)}` : '';
}

const side = (s) => (s.ref ? segment(s.ref) : `v${s.n}`);
const compareHash = (a, b) => `#compare/${side(a)}/${side(b)}`;

/// The branch or tag in an address, or what is shown without one.
export function pick(names, ref) {
  const all = [...names.branches, ...names.tags];
  if (ref) return all.find((r) => r.full === ref) || null;
  return all.find((r) => r.full === names.default) || all[0] || null;
}

/// The switcher above a repository's files. `before` is the version that
/// the one in view was built on, if there is one.
export function refBar({ pin, names, view, path, before }) {
  const bar = $('#refbar');
  const button = el('button', { type: 'button', id: 'ref-button', class: 'ghost strong', 'aria-expanded': 'false', 'aria-controls': 'ref-menu', 'aria-label': `Shown: ${kindly(view.full)}. Switch branch or tag` },
    icon('branch', 16), el('span', { class: 'name' }, said(view.full)), isTag(view.full) ? el('span', { class: 'chip' }, 'tag') : null, icon('chev', 14));
  const from = view.full !== names.default && names.default ? { ref: names.default } : before ? { n: before } : { ref: view.full };
  bar.replaceChildren(button, el('span', { class: 'mono refcount' }, `${count(names.branches.length, 'branch', 'branches')} · ${count(names.tags.length, 'tag')}`),
    el('a', { id: 'compare-link', class: 'ghost strong', href: `/p/${pin}${compareHash(from, { ref: view.full })}` }, 'Compare'));
  bar.hidden = false;

  let menu = null;
  const close = (back) => {
    if (!menu) return;
    leave(menu);
    menu = null;
    button.setAttribute('aria-expanded', 'false');
    if (back) button.focus();
  };
  const list = (label, refs, words) => {
    const some = refs.filter((r) => r.name.toLowerCase().includes(words));
    if (!refs.length) return null;
    return el('section', { 'aria-label': label }, el('h2', { class: 'cap' }, label, el('span', {}, String(refs.length))),
      some.length ? el('ul', {}, ...some.map((r) => el('li', { 'data-name': r.name }, el('a', { href: `/p/${pin}${hashOf(r.full, names.default, path)}`, 'aria-current': r.full === view.full ? 'true' : null },
        el('span', { class: 'name' }, r.name), r.full === names.default ? el('span', { class: 'chip' }, 'default') : null, r.full === view.full ? icon('check', 16) : null)))) : el('p', { class: 'small' }, 'None with that name.'));
  };
  button.addEventListener('click', () => {
    if (menu) { close(true); return; }
    const all = el('div', { class: 'reflists' });
    // What is typed here stays here.
    const find = el('input', { type: 'text', id: 'ref-find', autocomplete: 'off', spellcheck: 'false', placeholder: 'Find a branch or tag', 'aria-label': 'Find a branch or tag' });
    const show = () => { const w = find.value.trim().toLowerCase(); all.replaceChildren(...[list('Branches', names.branches, w), list('Tags', names.tags, w)].filter(Boolean)); };
    find.addEventListener('input', show);
    find.addEventListener('keydown', (ev) => { if (ev.key === 'Enter') { ev.preventDefault(); $('a', all)?.click(); } });
    menu = el('div', { id: 'ref-menu', class: 'refmenu', role: 'group', 'aria-label': 'Branches and tags' }, find, all);
    menu.addEventListener('keydown', (ev) => { if (ev.key === 'Escape') { ev.stopPropagation(); close(true); } });
    show();
    bar.append(menu);
    button.setAttribute('aria-expanded', 'true');
    find.focus();
  });
  document.addEventListener('click', (ev) => { if (menu && !bar.contains(ev.target)) close(false); });
}

/// The first line of a version's commit message, or nothing.
function subject(access, x) {
  try {
    const v = new kunai.K.Version(access, x.cid, x.bytes);
    const m = v.meta();
    v.free();
    return m?.subject || '';
  } catch (_) { return ''; } // under a key from before a re-key
}

const PAGE = 25;

/// The versions that the branch in view leads to, over every parent, the
/// newest first, a page at a time. `rowOf(n)` says what the server has of one.
export async function showHistory({ pin, access, tip, view, names, path, n, rowOf }) {
  const line = kunai.history(pin, tip);
  const ol = $('#history ol');
  const older = $('#older-page');
  const hash = hashOf(view.full, names.default, path);
  const button = el('button', { type: 'button', id: 'older-versions', class: 'linkish' }, 'Older versions');
  let all = 0;
  const more = async () => {
    const some = await line.more(PAGE);
    all += some.length;
    const rows = [];
    for (const x of some) {
      const here = await rowOf(x.v.n);
      const gone = here?.removed || here?.denied;
      const merge = x.v.parents.length > 1;
      const head = [el('b', {}, `v${x.v.n}`), merge ? el('span', { class: 'chip merge', title: `A merge of ${x.v.parents.length} versions` }, 'merge') : null];
      const words = gone ? (here.by_instance ? 'removed by the instance' : here.removed ? 'removed by you' : 'not served here') : null;
      const top = x.cid === tip.cid;
      const inner = [el('span', { class: `dot${top ? ' full' : ''}` }), el('span', {}, el('span', {}, ...head), el('span', { class: 'subject' }, subject(access, x)),
        el('span', { class: 'mono' }, words || el('time', { datetime: new Date(x.v.created * 1000).toISOString() }, day(x.v.created))))];
      rows.push(el('li', { 'data-n': x.v.n, 'data-cid': x.cid, 'data-content': x.v.content, 'data-parents': x.v.parents.length },
        gone ? el('span', { class: 'ver gone' }, ...inner) : el('a', { class: 'ver', href: `/p/${pin}${top ? '' : `/v/${x.v.n}`}${hash}`, 'aria-current': x.v.n === n ? 'true' : null }, ...inner)));
    }
    ol.append(...rows);
    older.hidden = line.done;
    $('#version-count').textContent = line.done ? String(all) : `${all}+`;
  };
  ol.replaceChildren();
  older.replaceChildren(button);
  button.addEventListener('click', async () => {
    button.disabled = true;
    try { await more(); } catch (e) { console.warn(e); button.textContent = `Not read: ${e.message}`; }
    button.disabled = false;
  });
  await more();
}

// --- Comparing ------------------------------------------------------------------------------

const TEXT_MAX = 1 << 20;
const FILES_AT_ONCE = 200;
const OPEN_FIRST = 10;

/// `#compare/<a>/<b>`: what `b` has different from `a`, worked out here.
export async function comparePage({ pin, access, names, sides, tip, rowOf }) {
  const box = el('section', { id: 'compare', class: 'box', 'aria-label': 'Compare' });
  $('#content').replaceChildren(box);
  $('#content').dataset.kind = 'folder';
  setIcon($('#kind-icon'), 'folder');
  $('#refbar')?.remove();
  const recent = await kunai.history(pin, tip).more(50);
  const numbers = new Set(recent.map((x) => x.v.n));
  sides.forEach((s) => s.n && numbers.add(s.n));
  const choose = (which, label) => {
    const at = side(sides[which]);
    const option = (value, words) => el('option', { value, selected: value === at }, words);
    const group = (words, some) => (some.length ? el('optgroup', { label: words }, ...some) : null);
    const s = el('select', { id: `compare-${which ? 'new' : 'old'}`, 'aria-label': label },
      sides[which].ref && !pick(names, sides[which].ref) ? option(at, said(sides[which].ref)) : null,
      group('Branches', names.branches.map((r) => option(segment(r.full), r.name))),
      group('Tags', names.tags.map((r) => option(segment(r.full), r.name))),
      group('Versions', [...numbers].sort((a, b) => b - a).map((n) => option(`v${n}`, `v${n}`))));
    s.addEventListener('change', () => { location.hash = `compare/${$('#compare-old').value}/${$('#compare-new').value}`; });
    return s;
  };
  const list = el('ul', { class: 'changes', id: 'changes' });
  const total = el('p', { class: 'none', id: 'compare-total', role: 'status' }, 'Comparing…');
  box.append(el('div', { class: 'compare-head' }, el('span', {}, 'What changed from'), choose(0, 'From'), el('span', {}, 'to'), choose(1, 'To'),
    el('a', { id: 'compare-swap', class: 'ghost strong', href: compareHash(sides[1], sides[0]) }, 'Swap'), el('a', { id: 'compare-done', class: 'linkish', href: `/p/${pin}${hashOf(sides[1].ref, names.default, '')}` }, 'Back to the files')), total, list);

  const open = async (s) => {
    const cid = s.ref ? pick(names, s.ref)?.at : (await rowOf(s.n))?.cid;
    if (!cid) throw new Error(s.ref ? `there is no ${kindly(s.ref)}` : `there is no version ${s.n}`);
    return kunai.olderVersion(access, cid);
  };
  let [a, b, changes] = [];
  try {
    [a, b] = await Promise.all(sides.map(open));
    changes = await kunai.compare(a, b);
  } catch (e) {
    total.textContent = `Not compared: ${e.status === 404 || e.status === 410 ? 'the content of one of them was removed' : e.message}.`;
    return;
  }
  const kinds = [['added', 'added'], ['modified', 'changed'], ['deleted', 'deleted']].map(([k, w]) => [changes.filter((c) => c.change === k).length, w]).filter(([n]) => n);
  total.textContent = changes.length ? `${count(changes.length, 'file')}: ${kinds.map(([n, w]) => `${n} ${w}`).join(', ')}` : 'They have the same files.';
  if (changes.length) total.className = 'boxname';
  let shown = 0;
  const rest = el('button', { type: 'button', class: 'linkish', id: 'more-changes', onclick: () => next() }, 'More files');
  const next = () => {
    const some = changes.slice(shown, shown + FILES_AT_ONCE);
    list.append(...some.map((c) => changed(c, a, b)));
    shown += some.length;
    if (shown < changes.length) list.after(rest); else rest.remove();
  };
  next();
  for (const d of [...list.querySelectorAll('details')].slice(0, OPEN_FIRST)) await d.show?.();
}

const LETTER = { added: 'A', modified: 'M', deleted: 'D' };

/// One changed file: its lines are fetched and compared when it is opened.
function changed(c, a, b) {
  const plus = el('span', { class: 'mono plusminus' });
  const body = el('div', { class: 'diff' });
  const d = el('details', {}, el('summary', {}, el('span', { class: 'mono letter', title: c.change }, LETTER[c.change]), el('span', { class: 'name' }, c.path), plus, icon('chev', 14)), body);
  let ready = null;
  const text = async (v, e) => (e ? kunai.readPath(v, c.path) : null);
  const load = async () => {
    const either = [c.old, c.new].filter(Boolean);
    const say = (words) => { body.replaceChildren(el('p', { class: 'none' }, words)); };
    if (either.some((e) => e.kind === 'gitlink')) { say('A submodule. Only the commit it points at is kept here.'); return; }
    if (c.same_bytes) { say(`The same bytes: ${c.old.kind === 'exec' || c.new.kind === 'exec' ? 'only whether it can be run changed' : 'only its kind changed'}.`); return; }
    if (either.some((e) => e.size > TEXT_MAX)) { say(`Too large to compare here: ${either.map((e) => size(e.size)).join(' → ')}.`); return; }
    const [x, y] = (await Promise.all([text(a, c.old), text(b, c.new)])).map((r) => r?.result);
    if ((x && !x.text) || (y && !y.text)) { say(`Not a text file: ${either.map((e) => size(e.size)).join(' → ')}.`); return; }
    const read = (f) => (f ? new TextDecoder().decode(f.bytes) : '');
    const lines = kunai.K.text_hunks(read(x), read(y));
    const n = (op) => lines.filter((l) => l[0] === op).length;
    plus.textContent = [n('+') ? `+${n('+')}` : '', n('-') ? `−${n('-')}` : ''].filter(Boolean).join(' ');
    if (!lines.length) { say(either.length === 1 ? 'An empty file.' : 'Only the end of the last line changed.'); return; }
    const as = { '@': 'hunk', '+': 'add', '-': 'del', ' ': 'same' };
    body.replaceChildren(el('pre', { tabindex: '0', 'aria-label': `What changed in ${c.path}` }, ...lines.map((l) => el('span', { class: as[l[0]] }, `${l}\n`))));
  };
  const show = () => (ready ||= load().catch((e) => { console.warn(e); body.replaceChildren(el('p', { class: 'none' }, `Not compared: ${e.status === 404 || e.status === 410 ? 'its content was removed' : e.message}`)); }));
  d.addEventListener('toggle', () => { if (d.open) show(); });
  d.show = async () => { d.open = true; await show(); };
  return el('li', { 'data-path': c.path, 'data-change': c.change }, d);
}
