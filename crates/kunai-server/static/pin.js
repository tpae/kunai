// A pin's page. At a share link the server renders the pin and this checks
// it against the raw signed blocks. At a pin's own address the server's page
// is blank, and this opens the pin with its owner's key, on the device. The
// token of a link and the key are never put in a request.
import * as kunai from './kunai.js';
import { $, $$, el, icon, setIcon, iconButton, asks, name as label, settle, arrive, rows as drawRows, copy, copyBy, size, count, day, span, endOf, save, fileIcon, secretsIn, KIND_ICON, wireView, wireLines, trusted } from './ui.js';
import * as book from './book.js';
import { where, hashOf, pick, kindly } from './repo.js';

const SHOW_MAX = 25 * 1024 * 1024;
/// A file above this is not read in the browser at all: its page has the
/// command that fetches it.
const READ_MAX = 100 * 1024 * 1024;
const quoted = (t) => `'${t.replaceAll("'", "'\\''")}'`;
const encodePath = (p) => p.split('/').filter(Boolean).map(encodeURIComponent).join('/');
const join = (a, b) => (a ? `${a}/${b}` : b);
const utc = (ts) => `${new Date(ts * 1000).toISOString().slice(0, 16).replace('T', ' ')} UTC`;

const root = document.documentElement;

/// This browser does not open the pin: the page for everybody, once.
function nobody() {
  delete root.dataset.own;
  settle($('.notice', $('#main')));
}

/// `/s/<token>` and below.
export async function pinPage() {
  await kunai.ready;
  const token = location.pathname.split('/')[2];
  await page({
    owner: false,
    d: $('#pin').dataset,
    href: (p) => `${$('#pin').dataset.base}/files/${encodePath(p)}`,
    open: async (d) => {
      const access = await kunai.sharedAccess(token);
      if (access.pin() !== d.pin) throw new Error('the server described a different pin than the one this link opens');
      const only = access.only();
      if (only && only !== d.version) throw new Error('the server shows another version than the one this link is for');
      const got = await kunai.openVersion(access, d.version);
      if (!only && got.tip.v.n > Number(d.latest)) got.note = `The newest version, v${got.tip.v.n}, is not shown here: the server says that its author removed it`;
      return { access, ...got };
    },
  });
}

/// `/p/<pin>`, `/p/<pin>/v/<n>` and `/v/<cid>`, in the browser of whoever
/// owns the pin. The path in a folder is after the #, so that no file name
/// is ever sent. For anybody else the page is as the server sent it.
///
/// Everything is worked out first, behind the outline that theme.js put there,
/// and shown in one step (`reveal`).
export async function ownPage() {
  await kunai.ready;
  const K = kunai.K;
  const at = location.pathname.split('/').filter(Boolean);
  let [pin, n, cid] = [at[1], at[2] === 'v' ? Number(at[3]) : null, null];
  if (!(await kunai.getSeed())) { nobody(); return; }
  if (at[0] === 'v') {
    cid = at[1];
    try { const v = K.verify_version('', cid, await kunai.getBlock(cid)); [pin, n] = [v.pin, v.n]; } catch (_) { nobody(); return; }
  }
  let index;
  try { index = await kunai.ownedIndex(pin); } catch (_) { index = null; } // not a pin's address
  if (index === null) { nobody(); return; }
  root.dataset.own = 'wait'; // a browser whose storage does not say so has the key all the same
  // Asked for at once; read below, where one that failed is in its place.
  const latestState = kunai.fetchState(pin).then((state) => ({ state }), (error) => ({ error }));

  const before = new URLSearchParams(location.search).get('before');
  const { ref, path } = where(location.hash);
  // What the server has of each version, by number.
  const known = new Map();
  const learnRows = (list) => { for (const v of list) known.set(v.n, v); return list; };
  const rowOf = async (k) => {
    if (!known.has(k)) learnRows((await kunai.getJSON(`/api/v1/pins/${pin}?before=${k + 1}`)).versions);
    return known.get(k);
  };
  let [info, state, names, view, tip] = [];
  try {
    const from = before || (n ? n + 25 : null);
    info = await kunai.getJSON(`/api/v1/pins/${pin}${from ? `?before=${from}` : ''}`);
    // The newest that remains is what a link shows, and so does this.
    let list = learnRows(info.versions);
    if (!info.removed) {
      const got = await latestState;
      if (got.error) throw got.error;
      ({ state } = got);
      names = state.v.tree ? await kunai.namesOf(index, state) : null;
      if (names) {
        view = pick(names, ref);
        if (!view) { noName(pin, ref); return; }
        tip = view.at === state.h.version ? { cid: view.at, bytes: state.version, v: state.v } : await kunai.recordAt(pin, view.at);
      }
    }
    if (view && !n && !cid) {
      // The newest that remains of what is in view, over its first parents.
      let at = tip;
      let row = await rowOf(at.v.n);
      while (row?.removed && at.v.prev) { at = await kunai.recordAt(pin, at.v.prev); row = await rowOf(at.v.n); }
      list = row ? [row] : [];
    }
    while (!n && !view && list.length && list.every((v) => v.removed) && list[list.length - 1].n > 1) list = (await kunai.getJSON(`/api/v1/pins/${pin}?before=${list[list.length - 1].n}`)).versions;
    const shown = n ? (list.find((v) => v.n === n) || (names && await rowOf(n))) : list.find((v) => !v.removed);
    if (info.removed || !shown || shown.removed || shown.denied) throw Object.assign(new Error('gone'), { status: 410, instance: info.by_instance || !!shown?.by_instance || (!n && list.some((v) => v.by_instance)) });
    cid = shown.cid;
    n = shown.n;
  } catch (e) {
    if (e.status === 404 || e.status === 410 || e.status === 451) notHere(e.status, e.instance || e.status === 451); else trouble(e);
    if (e.status === 410) await unlist(index).catch((x) => console.warn(x));
    return;
  }

  const newest = info.versions.find((v) => !v.removed);
  // A version by number is older than the branch in view, unless it is its tip.
  const byNumber = at[2] === 'v' || at[0] === 'v';
  const latest = view ? tip.v.n : before || byNumber ? Math.max(n, info.latest) : n;
  const old = view ? byNumber && n !== tip.v.n : n < latest && !(newest && newest.n === n && !before);
  const base = old ? `/p/${pin}/v/${n}` : `/p/${pin}`;
  let got;
  try {
    const access = await kunai.ownerAccess(index);
    got = { access, ...(await kunai.openVersion(access, cid, state)) };
  } catch (e) { trouble(e); return; }
  window.addEventListener('hashchange', () => { delete root.dataset.ready; location.reload(); });

  const meta = got.version.meta();
  const v = got.target.v;
  const name = meta.title || (v.tree ? 'Untitled folder' : 'Untitled pin');
  const box = $('#pin');
  Object.assign(box.dataset, { pin, version: cid, content: v.content, n, latest: old ? latest : n, link: `/p/${pin}`, base, path, ref: view?.full || '', name, lang: meta.lang, repo: v.tree, whole: 'true', fixed: 'false' });
  const hash = (p) => (view ? hashOf(view.full, names.default, p) : p ? `#/${encodePath(p)}` : '');
  blanks({ pin, n, name, old, info, latest, before, hash: hash(path) });
  await page({ owner: true, index, names, view, d: box.dataset, href: (p) => `${base}${hash(p)}` || base, open: async () => got, old });
}

/// The page of a pin that the instance removed, in its owner's browser.
export async function offTheList() {
  await kunai.ready;
  const at = location.pathname.split('/').filter(Boolean);
  if (at[0] !== 'p' || !(await kunai.getSeed())) return;
  const index = await kunai.ownedIndex(at[1]);
  if (index !== null) await unlist(index);
}

/// The list still has this pin, removed from somewhere that could not say
/// so. Only a pin that is gone whole is taken off.
async function unlist(index) {
  if (kunai.K.is_account_index(index)) return;
  const op = await book.found(await kunai.getSeed(), index);
  if (op?.op === 'gone') await book.change(op);
}

function notHere(status, instance) {
  const box = $('#private-pin');
  box.id = 'unavailable';
  box.dataset.status = status;
  setIcon($('.round', box), 'x');
  $('h1', box).textContent = 'This pin is not available';
  $('p', box).textContent = instance ? 'The instance removed it.' : 'It may have been deleted by its owner, or removed under our content policy.';
  document.title = 'This pin is not available · kunai';
  nobody();
}

/// The address names a branch or tag that this pin does not have.
function noName(pin, ref) {
  const box = $('#private-pin');
  box.id = 'no-name';
  setIcon($('.round', box), 'branch');
  $('h1', box).textContent = 'No such branch or tag';
  $('p', box).replaceChildren(`This pin has no ${kindly(ref).replace(' ', ' “')}”. It may have been deleted. `, el('a', { href: `/p/${pin}` }, 'Open the default branch'));
  document.title = 'No such branch or tag · kunai';
  nobody();
  window.addEventListener('hashchange', () => location.reload());
}

function trouble(e) {
  console.warn(e);
  const box = $('#private-pin');
  box.dataset.state = 'failed';
  setIcon($('.round', box), 'alert');
  $('h1', box).textContent = 'This pin could not be opened';
  $('p', box).textContent = `Your key is here, but the check failed: ${e.message}`;
  nobody();
}

/// Fill what the server left blank.
function blanks({ pin, n, name, old, info, latest, before, hash }) {
  document.title = `${name} · kunai`;
  $('#pin-title').textContent = name;
  $('#versions').hidden = info.latest < 2;
  $('#versions summary .mono').textContent = old ? `v${n}/${latest}` : `v${n}`;
  $('#history ol').replaceChildren(...info.versions.map((x) => {
    const why = x.by_instance ? 'Removed by the instance' : x.removed ? 'Removed by you' : x.denied ? 'Not served here' : null;
    const current = x.n === n;
    return el('li', { 'data-n': x.n, 'data-cid': x.cid }, why ? el('span', { class: 'gone', title: why }, el('b', {}, `v${x.n}`), icon('trash', 14), el('span', { class: 'vh' }, why))
      : el('a', { href: `${x.n === latest || (current && !old) ? `/p/${pin}` : `/p/${pin}/v/${x.n}`}${hash}`, 'aria-current': current ? 'true' : null }, el('b', {}, `v${x.n}`), el('time', { class: 'mono', datetime: utc(x.created), title: utc(x.created) }, day(x.created))));
  }));
  $('#newer-versions').hidden = !(before && Number(before) <= info.latest);
  $('#newer-versions').href = `/p/${pin}`;
  $('#older-versions').hidden = !info.page.next;
  if (info.page.next) $('#older-versions').href = `/p/${pin}?before=${info.versions[info.versions.length - 1].n}`;
}

/// What was worked out takes the place of its outline.
function reveal() {
  if (root.dataset.own !== 'wait') return;
  root.dataset.own = 'open';
  $('#private-pin').remove();
  settle($('.pinbar'), $('#content'));
}

async function page({ owner, index, names, view, d, href, open, old }) {
  const K = kunai.K;
  const { pin } = d;
  const repo = d.repo === 'true';
  let got = null; // { access, state, target, version }, once verified

  // --- Signed and unchanged -------------------------------------------------------

  const setVerdict = (state, words) => {
    const v = $('#verified');
    v.dataset.state = state;
    v.title = words;
    $('#verified-status').textContent = words;
    arrive($('svg', v));
  };
  const failed = (e) => {
    console.warn(e);
    setVerdict('failed', 'Check failed');
    $('#verify-problem').hidden = false;
    $('#verify-problem').replaceChildren(icon('alert', 20), `Do not trust what this page shows: ${e.message}`);
  };

  if (owner) {
    $('#new-version').hidden = repo;
    $('#new-version').href = `/#new-version=${pin}`;
  }
  try {
    got = await open(d);
    const { target: t } = got;
    // What the server showed must be what was verified.
    if (t.cid !== d.version || t.v.content !== d.content || String(t.v.n) !== d.n) {
      throw new Error('the server described a different version than the one that verifies');
    }
    if (got.version) await openPath();
    setVerdict('verified', ['Signed and unchanged', got.note].filter(Boolean).join('. '));
  } catch (e) { failed(e); }
  reveal();

  function setKind(kind) {
    $('#content').dataset.kind = kind;
    setIcon($('#kind-icon'), KIND_ICON[kind]);
  }

  // --- What the page shows ------------------------------------------------------------

  async function openPath() {
    const { version } = got;
    const path = d.path || '';
    const { result: at } = await kunai.resolvePath(version, path);
    if (!at) throw new Error('this version does not have what the link covers');
    if (!repo) { await showFile(at.entry, '', $('#content')); return; }
    if (owner) {
      const top = await kunai.resolvePath(version, '');
      $('#pin-size').textContent = size(top.result.entry.size);
      setKind('folder');
      crumbs(path, !at.entries);
      $('#files').hidden = false;
    }
    if (at.entries) await showDirectory(at.entries, path);
    else await showFile(at.entry, path, $('#at-path'));
  }

  /// The order a directory is shown in, here and by the server
  /// (`folders_first`): folders, then everything else, each by name.
  function foldersFirst(entries) {
    return [...entries.filter((e) => e.kind === 'dir'), ...entries.filter((e) => e.kind !== 'dir')];
  }

  function crumbs(path, file) {
    const segs = path.split('/').filter(Boolean);
    $('#crumbs').hidden = !segs.length;
    $('#crumbs').replaceChildren(el('a', { id: 'root-crumb', href: href('') }, d.name),
      ...segs.flatMap((s, i) => [icon('chev', 14), i + 1 === segs.length ? el('span', { 'aria-current': 'page' }, s) : el('a', { href: href(segs.slice(0, i + 1).join('/')) }, s)]),
      file ? el('span', { class: 'filemeta', id: 'file-meta' }) : '');
  }

  async function showDirectory(signed, path) {
    const entries = foldersFirst(signed);
    if (!owner) {
      const shown = $$('#listing > li').map((li) => `${li.dataset.name} ${li.dataset.cid}`);
      if (shown.join('\n') !== entries.map((e) => `${e.name} ${e.cid}`).join('\n')) throw new Error('the server listed different entries than the verified directory');
      return;
    }
    $('#at-path').replaceChildren(entries.length ? el('ul', { class: 'listing', id: 'listing', 'data-source': 'browser' }, ...entries.map((e) => row(e, path)))
      : el('p', { class: 'none' }, 'This folder is empty.'));
    const readme = entries.find((e) => (e.kind === 'file' || e.kind === 'exec') && K.is_readme(e.name) && e.size <= 1 << 20);
    if (!readme) return;
    reveal(); // it is under all else, and may come after
    const { result: f } = await kunai.readPath(got.version, join(path, readme.name));
    if (!f.text) return;
    const div = el('div', { class: 'box arrive', id: 'readme' });
    const body = el('div', {});
    body.innerHTML = trusted.createHTML((await kunai.renderer()).render(new TextDecoder().decode(f.bytes), f.lang)); // sanitized by kunai-render
    div.append(...body.childNodes);
    $('#files').after(div);
  }

  function row(e, path) {
    const dir = e.kind === 'dir';
    const inner = [icon(dir ? 'folderf' : fileIcon(e.name), 18), el('span', { class: 'name' }, e.name),
      e.kind === 'symlink' ? el('span', { class: 'tag' }, 'link') : e.kind === 'gitlink' ? el('span', { class: 'tag' }, 'submodule') : null,
      el('span', { class: 'size' }, dir || e.kind === 'gitlink' ? '' : size(e.size))];
    return el('li', { 'data-kind': e.kind, 'data-name': e.name, 'data-cid': e.cid }, e.kind === 'gitlink' ? el('span', { class: 'row' }, ...inner)
      : el('a', { class: 'row', href: href(join(path, e.name)) }, ...inner));
  }

  /// One file: in the box of a folder, or the whole page of a pin of one
  /// file. A reader has it from the server and this checks it; for the
  /// owner this shows it.
  async function showFile(e, path, at) {
    const whole = !repo;
    const name = whole ? d.name : e.name;
    const say = (words) => { const m = whole ? $('#pin-size') : $('#file-meta'); if (m) m.textContent = words; };
    if (e.kind === 'gitlink') {
      if (owner) at.replaceChildren(el('p', { class: 'none' }, 'A submodule. Its content is not part of this pin.'));
      return;
    }
    if (owner) say(size(e.size));
    const picture = fileIcon(name) === 'img';
    if (e.size > SHOW_MAX || (!owner && !picture && e.size > 1 << 20)) {
      if (owner && e.size > READ_MAX) at.replaceChildren(byCommand(name, e.size, path));
      else if (owner) at.replaceChildren(noPreview(name, e.size, async () => (await kunai.readPath(got.version, path)).result.bytes));
      return;
    }
    const progress = el('p', { class: 'none', id: 'file-progress', role: 'status' }, '…');
    let f;
    try {
      f = (await kunai.readPath(got.version, path, (n, of) => {
        progress.textContent = `${Math.floor((n / of) * 100)}%`;
        // A file of many blocks takes a while: the page is there before it.
        if (owner && of > 8 && !progress.isConnected) { at.replaceChildren(progress); reveal(); }
      })).result;
    } catch (x) {
      if (x.status !== 404 && x.status !== 410) throw x;
      progress.textContent = 'Its content was removed.';
      if (owner) at.replaceChildren(progress);
      return;
    }
    if (owner) downloads(f, name, whole);
    if (e.kind === 'symlink') {
      if (owner) at.replaceChildren(el('p', { class: 'none', id: 'symlink' }, 'A symbolic link to ', el('code', {}, new TextDecoder().decode(f.bytes))));
      return;
    }
    const type = got.target.v.tree ? K.image_type(f.name, f.bytes) : null;
    if (type && await showPicture(f, type, at, say)) return;
    if (!f.text) {
      if (owner) at.replaceChildren(noPreview(name, f.size, async () => f.bytes));
      return;
    }
    const text = new TextDecoder().decode(f.bytes);
    if (owner) {
      const [kind, html] = (await kunai.renderer()).view(name, f.lang, text);
      const div = el('div', { id: 'rendered', 'data-source': 'browser', 'data-lang': f.lang });
      div.innerHTML = trusted.createHTML(html); // sanitized by kunai-render, as on the server
      at.replaceChildren(div);
      if (whole) setKind(kind);
    }
    offerText(text);
  }

  /// Copy what was checked: the lines that are selected, or all of it.
  function offerText(text) {
    const lines = wireLines($('#rendered'));
    const b = $('#copy-text');
    b.hidden = false;
    b.addEventListener('click', () => copyBy(b, lines.text() ?? text));
  }

  function noPreview(name, bytes, read) {
    const problem = el('p', { role: 'alert' });
    return el('div', { class: 'nopreview', id: 'binary' }, el('span', { class: 'round' }, icon('doc', 24)), el('p', {}, 'No preview.'),
      el('button', { type: 'button', class: 'solid', id: 'download-big', 'aria-label': `Download, ${size(bytes)}`, title: 'Download', onclick: async (ev) => {
        const b = ev.currentTarget;
        b.disabled = true;
        try { save(await read(), name); } catch (e) { problem.textContent = `Not downloaded: ${e.message}`; }
        b.disabled = false;
      } }, icon('down', 18), size(bytes)), problem);
  }

  /// A file too large for a browser, as the server shows it at a link.
  function byCommand(name, bytes, path) {
    const address = `${location.origin}${d.base}${path ? `/files/${encodePath(path)}` : ''}`;
    const line = `kunai get ${quoted(address)} -o ${quoted(name)}`;
    return el('div', { class: 'nopreview', id: 'too-large' }, el('span', { class: 'round' }, icon('term', 24)),
      el('strong', {}, name), el('p', {}, `${size(bytes)}. Too large for a browser. In a terminal:`),
      el('div', { class: 'command' }, el('span', { class: 'mono', id: 'get-line' }, line), iconButton('copy', 'Copy the command', { id: 'copy-get' })));
  }

  /// The owner's download buttons hand over bytes this browser opened.
  function downloads(f, name, whole) {
    const words = whole ? 'Download' : 'Download this file';
    const b = iconButton('down', words, { id: whole ? 'raw-link' : 'download', onclick: () => save(f.bytes, name) }, whole ? 20 : 18);
    if (whole) $('#raw-link').replaceWith(b); else $('#crumbs').append(b);
  }

  /// A picture from the bytes just checked. No element ever points at a URL
  /// that serves a pin's bytes; an SVG in an <img> runs and loads nothing.
  async function showPicture(f, type, at, say) {
    const url = URL.createObjectURL(new Blob([f.bytes], { type }));
    const img = el('img', { alt: f.name, id: 'picture' });
    const loaded = new Promise((resolve) => { img.onload = () => resolve(true); img.onerror = () => resolve(false); });
    img.src = url;
    const good = await loaded;
    URL.revokeObjectURL(url);
    if (!good) return false;
    const box = el('div', { class: 'picture' }, img);
    const dims = type === 'image/svg+xml' && !/\swidth=/.test(new TextDecoder().decode(f.bytes.slice(0, 2048))) ? '' : `${img.naturalWidth} × ${img.naturalHeight} · `;
    say(`${dims}${size(f.size)}`);
    const source = $('#rendered', at);
    if (type !== 'image/svg+xml') { at.replaceChildren(box); return true; }
    // An SVG is a picture and a text: the source stays one press away.
    let text = source;
    if (!text) {
      text = el('div', { id: 'rendered' });
      text.innerHTML = trusted.createHTML((await kunai.renderer()).view(f.name, f.lang, new TextDecoder().decode(f.bytes))[1]); // sanitized by kunai-render
    }
    const seg = el('div', { class: 'seg view-as', role: 'group', 'aria-label': 'View' },
      el('button', { type: 'button', 'data-show': 'image', 'aria-pressed': 'true' }, 'Image'), el('button', { type: 'button', 'data-show': 'text', 'aria-pressed': 'false' }, 'Source'));
    at.replaceChildren(el('div', {}, seg, el('div', { class: 'as-image' }, box), el('div', { class: 'as-text', hidden: true }, text)));
    return true;
  }

  // --- What a page can do -------------------------------------------------------------

  wireView($('#content'));
  $('#copy-get')?.addEventListener('click', (ev) => copyBy(ev.currentTarget, $('#get-line').textContent));

  // A menu and a panel over the page: a press beside them or Escape shuts them.
  const menu = $('#versions');
  document.addEventListener('pointerdown', (ev) => { if (menu?.open && !menu.contains(ev.target)) menu.open = false; });
  document.addEventListener('keydown', (ev) => { if (ev.key === 'Escape' && menu?.open) { menu.open = false; $('summary', menu).focus(); } });

  if (!owner) {
    $('#copy-link').addEventListener('click', (ev) => copyBy(ev.currentTarget, `${location.origin}${d.link}`));
    return;
  }

  const unpin = $('#unpin');
  unpin.addEventListener('click', () => asks(unpin, 'Delete this pin and all its links', async () => { await kunai.unpin(pin); location.href = '/pins'; }, (e) => {
    $('#verify-problem').hidden = false;
    $('#verify-problem').replaceChildren(icon('alert', 20), `Not deleted: ${e.message}`);
  }));
  if (!got) return;
  linkPanel({ index, names, view, d, version: got.version, old });
  // The list of pins learns what this page found out about an own pin.
  if (got.target.cid === got.state.h.version) await learn(index, got, names, $('#content').dataset.kind).catch((e) => console.warn(e));
}

/// Put what a page found about an own pin in the list, when the list says
/// something else.
async function learn(index, got, names, shown) {
  const kind = got.target.v.tree ? 'folder' : shown;
  if (kunai.K.is_account_index(index)) return;
  const { title } = got.version.meta();
  const { v } = got.state;
  const { result } = await kunai.resolvePath(got.version, '');
  const now = { name: title || '', kind, size: result.entry.size, n: v.n, branches: names ? names.branches.length : 0, tags: names ? names.tags.length : 0 };
  await book.open();
  let was = book.row(got.access.pin());
  if (!was) { await book.all(); was = book.row(got.access.pin()); }
  if (was && Object.entries(now).every(([k, x]) => was[k] === x || (k === 'name' && x.startsWith(was[k]) && was[k]))) return;
  await book.change({ op: 'put', row: { i: index, ...now, created: v.n === 1 ? v.created : 0, updated: was && was.n === v.n ? Math.max(was.updated + 1, v.created) : v.created } });
}

// --- The owner's share links ----------------------------------------------------------------

function linkPanel({ index, names, view, d, version, old }) {
  const button = $('#share-open');
  const panel = $('#share');
  const form = $('#link-form');
  const make = $('#make-link');
  const note = $('#link-note');
  const said = $('#links-note');
  const path = d.path || '';
  const drawn = new Map();
  // A link shows what is in view: the newest version and those after it, or
  // this one alone when it is an older one or on another branch.
  const fixed = old || (!!view && view.full !== names.default);

  async function refresh() {
    try {
      const { links } = await kunai.shareLinks(index);
      drawRows($('#links'), links, drawn, { key: (l) => l.id, sign: (l) => `${l.ends && span(l.ends - kunai.now())}`, draw: row });
      said.textContent = '';
    } catch (e) { said.textContent = `The links could not be read: ${e.message}`; }
  }

  /// One link: what it shows, how long it lives still, and a way to end it.
  function row(l) {
    const what = l.label || l.path || d.name;
    const only = l.version ? `v${$$('#history li').find((x) => x.dataset.cid === l.version)?.dataset.n || '?'}` : l.follows ? kindly(l.follows) : null;
    const b = iconButton('trash', `Turn off the link ${l.short}`, { class: 'ib revoke' });
    b.addEventListener('click', () => asks(b, `Turn off the link ${l.short} for everybody`, async () => {
      await kunai.unshare(index, l.id);
      await refresh();
      button.focus();
    }, (e) => { said.textContent = `Not turned off: ${e.message}`; }));
    return el('li', { 'data-id': l.id, 'data-short': l.short }, icon(l.path ? 'doc' : 'link', 16),
      el('span', { class: 'what', title: `${what}, link ${l.short}` }, what), only ? el('span', { class: 'chip', title: 'Shows only this' }, only) : null,
      el('span', { class: 'mono ends', title: l.ends ? `Until ${utc(l.ends)}` : 'No end' }, l.ends ? span(l.ends - kunai.now()) : '∞'), b);
  }

  // Below a folder's top: all of it, or only what is in view, which comes first.
  const seg = $('#link-what');
  if (path) {
    seg.hidden = false;
    seg.replaceChildren(...[['', 'folder', d.name], [path, $('#files #listing') ? 'folder' : 'doc', path.split('/').pop()]].map(([value, i, words]) => el('button', { type: 'button', 'data-value': value, 'aria-pressed': String(value === path), title: words }, icon(i, 16), el('span', {}, words))));
    seg.addEventListener('click', (ev) => {
      const b = ev.target.closest('button');
      if (!b) return;
      for (const x of $$('button', seg)) x.setAttribute('aria-pressed', String(x === b));
      forget();
    });
  }
  const covers = () => (path ? $('[aria-pressed="true"]', seg).dataset.value : '');

  let anyway = false;
  function forget() {
    anyway = false;
    note.replaceChildren(...(fixed ? [el('p', { class: 'small' }, `Only v${d.n}`)] : []));
    make.disabled = false;
  }
  form.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    if (make.disabled) return;
    try {
      const what = covers();
      const found = version.findings(what);
      if (found.length && !anyway) {
        // Older versions count too: a link that follows the pin opens them.
        make.disabled = true;
        note.replaceChildren(secretsIn(found), el('button', { type: 'button', class: 'ghost strong', id: 'anyway', onclick: () => { anyway = true; make.disabled = false; form.requestSubmit(); } }, 'Share anyway'));
        return;
      }
      make.disabled = true;
      const l = kunai.share(version, what, { expires: endOf($('#link-ends')), fixed });
      const copied = copy(l.link); // now, while the press still counts
      await l.made;
      const good = await copied;
      forget();
      const again = iconButton(good ? 'check' : 'copy', good ? 'Copied' : 'Copy the link', { id: 'copy-made' });
      again.addEventListener('click', async () => { if (await copy(l.link)) label(again, 'Copied', 'check'); });
      note.replaceChildren(el('div', { class: 'made arrive', id: 'made-link', role: 'status' }, el('span', { class: 'mono', id: 'made-text' }, l.link), again));
      again.focus();
      await refresh();
    } catch (e) {
      forget();
      note.append(el('p', { class: 'strong', id: 'link-problem', role: 'alert' }, `No link was made: ${e.message}`));
    }
  });

  function show(open) {
    if (panel.hidden === !open) return;
    const inside = panel.contains(document.activeElement);
    panel.hidden = !open;
    button.setAttribute('aria-expanded', String(open));
    if (!open) { if (inside) button.focus(); return; }
    forget();
    panel.focus({ preventScroll: true });
    refresh();
  }
  button.addEventListener('click', () => show(panel.hidden));
  document.addEventListener('pointerdown', (ev) => { if (!ev.target.closest('#share,#share-open')) show(false); });
  document.addEventListener('keydown', (ev) => { if (ev.key === 'Escape') show(false); });
}
