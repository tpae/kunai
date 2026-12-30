// A pin's page. At a share link the server renders the pin and this checks
// it against the raw signed blocks. At a pin's own address the server's page
// is blank, and this opens the pin with its owner's key, on the device. The
// token of a link and the key are never put in a request.
//
// Longer than 1,000 lines on purpose: kunai.js says why.
import * as kunai from './kunai.js';
import { $, $$, el, icon, setIcon, say as put, arrive, settle as ready, rows as drawRows, copy, copyBy, flash, size, count, day, short, span, phone, save, fileIcon, secretsIn, TEXT_MAX, KIND_ICON, wireView, wireLines, trusted } from './ui.js';
import * as book from './book.js';
import { forkedFrom, offer } from './fork.js';
import { showStar, star } from './panel.js';
import { openSheet, openShare, openRail } from './shell.js';
import { where, hashOf, pick, refBar, showHistory, comparePage, kindly, said } from './repo.js';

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
  for (const part of ['rail', 'main']) ready(part, part === 'main' ? $('.notice', $('#main')) : null);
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
/// and shown in one step (`reveal`); the details beside it in another.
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
  const { ref, path, compare } = where(location.hash);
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
      if (names && !compare) {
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
  blanks({ pin, n, cid, v, name, old, info, latest, before, hash: hash(path), line: !!names });
  document.dispatchEvent(new Event('own-pin')); // the sidebar marks its row
  const beside = [kunai.proofs(index).then((all) => stamped(all[cid]))];
  if (names) {
    if (got.version && view) refBar({ pin, names, view, path, before: v.prev ? (await kunai.recordAt(pin, v.prev)).v.n : null });
    $('#newer-page').hidden = true;
    const line = tip || got.target;
    const shown = view || { full: names.default };
    beside.push(showHistory({ pin, access: got.access, tip: line, view: shown, names, path, n, rowOf }).catch((e) => { console.warn(e); $('#version-count').textContent = 'not read'; }));
  }
  const more = compare ? () => comparePage({ pin, access: got.access, names, sides: compare, tip: got.target, rowOf }) : null;
  await page({ owner: true, index, names, view, d: box.dataset, href: (p) => `${base}${hash(p)}` || base, open: async () => got, old, instead: names ? more : null, tip, beside });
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
  $('p', box).textContent = instance ? 'The instance removed it.' : 'It may have been unpinned by its owner, or removed under our content policy.';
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
function blanks({ pin, n, cid, v, name, old, info, latest, before, hash, line }) {
  document.title = `${name} · kunai`;
  $('#pin-title').textContent = name;
  $('#version-chip').textContent = `v${n}`;
  $('#version-chip').classList.toggle('old', old);
  const time = $('#version-label time');
  time.dateTime = utc(v.created);
  time.title = utc(v.created);
  time.textContent = day(v.created);
  for (const at of ['#mby-key', '#author']) $(at).textContent = book.seen() ? book.seen().profile?.name || 'You' : ''; // or `showWho` does it
  $('#author-sub').textContent = `v${n} · ${day(v.created)}`;
  $('#signer').textContent = pin;
  $('#fingerprint').textContent = v.content;
  $('#newer').hidden = !old;
  $('#newer').href = `/p/${pin}${hash}`;
  $('#mnav-n').textContent = `v${n}`;
  $('#version-count').textContent = String(info.latest);
  $('#address-n').textContent = n;
  for (const [at, whole] of [['#latest-address', pin], ['#permalink', cid]]) { $(at).textContent = short(whole); $(at).title = whole; }
  if (!line) $('#history ol').replaceChildren(...info.versions.map((x) => {
    const gone = x.removed || x.denied;
    const current = x.n === n;
    const inner = gone ? el('span', { class: 'ver gone' }, el('span', { class: 'dot' }), el('span', {}, el('b', {}, `v${x.n}`), el('span', { class: 'mono' }, x.by_instance ? 'removed by the instance' : x.removed ? 'removed by you' : 'not served here')))
      : el('a', { class: 'ver', href: `${x.n === latest || (current && !old) ? `/p/${pin}` : `/p/${pin}/v/${x.n}`}${hash}`, 'aria-current': current ? 'true' : null }, el('span', { class: `dot${x.n === latest || (current && !old) ? ' full' : ''}` }),
        el('span', {}, el('span', {}, el('b', {}, `v${x.n}`), el('span', { class: 'mono diff' })), el('span', { class: 'mono' }, el('time', { datetime: utc(x.created), title: utc(x.created) }, day(x.created)))));
    return el('li', { 'data-n': x.n, 'data-cid': x.cid, 'data-content': x.content_cid }, inner);
  }));
  $('#author-says time').dateTime = $('#author-says time').title = utc(v.created);
  $('#author-says time').textContent = day(v.created);
  $('#proof-command').textContent = `kunai proof ${pin} --version ${n}`;
  $('#newer-page').hidden = !(before && Number(before) <= info.latest);
  $('#newer-versions').href = `/p/${pin}`;
  $('#older-page').hidden = !info.page.next;
  if (info.page.next) $('#older-versions').href = `/p/${pin}?before=${info.versions[info.versions.length - 1].n}`;
}

/// What was worked out takes the place of its outline.
function reveal() {
  if (root.dataset.own !== 'wait') return;
  root.dataset.own = 'open';
  $('#private-pin').remove();
  ready('main', ...$$('.pinbar>:not(.acts)'), $('#scroll'), $('.mnav'));
}

/// The timestamp of the version in view, as the instance reports it.
function stamped(p) {
  const known = p && p.state !== 'none';
  $('#stamped').hidden = !known;
  $('#stamp').hidden = !!known;
  if (!known) return;
  $('#existed').replaceChildren(...(p.state === 'complete'
    ? ['Existed by ', el('time', { datetime: utc(p.time), title: utc(p.time) }, day(p.time)), el('span', { class: 'mono address' }, `block ${p.block}`)]
    : ['Timestamp pending']));
}

async function page({ owner, index, names, view, d, href, open, old, instead, tip, beside = [] }) {
  const K = kunai.K;
  const { pin } = d;
  const repo = d.repo === 'true';
  const status = $$('.verify-words');
  const steps = $('#verified-steps');
  const panel = $('#verified');
  const list = el('ul', {});
  let got = null; // { access, state, target, version }, once verified

  // --- Signed and unchanged -------------------------------------------------------

  let checking = 0;
  const setVerdict = (state, words) => {
    clearTimeout(checking);
    for (const w of status) put(w, words);
    if (state !== 'checking') arrive($('#verify-toggle .verify-words'));
    $('#verify-toggle').dataset.state = state;
    panel.dataset.state = state === 'bad' ? 'failed' : state === 'ok' ? 'verified' : 'checking';
    $('.mby').dataset.state = state;
  };
  const failed = (e) => {
    console.warn(e);
    setVerdict('bad', 'Check failed');
    for (const l of $$('.ok-line', panel)) l.hidden = true;
    $('#verify-problem').hidden = false;
    $('#verify-problem').replaceChildren(icon('alert', 18), el('span', {}, `Do not trust what this page shows: ${e.message}`));
    showVerified(true);
  };
  const showVerified = (on) => {
    panel.hidden = !on;
    $('#verify-toggle').setAttribute('aria-expanded', String(on));
    if (on) $('#scroll').scrollTop = 0;
  };
  /// The panel is at the top of the page, and its button in the details,
  /// which lie over the page on all but a wide screen.
  const goToVerified = () => {
    if (root.dataset.sheet) openSheet(null);
    else if (matchMedia('(max-width:1040px)').matches) openRail(false);
    showVerified(true);
    panel.focus({ preventScroll: true });
  };
  document.addEventListener('click', (ev) => {
    if (!ev.target.closest('[data-do="verify"]')) return;
    if (panel.hidden || root.dataset.sheet) goToVerified(); else showVerified(false);
  });
  document.addEventListener('click', (ev) => {
    const b = ev.target.closest('[data-copies]');
    if (b) copyBy(b, $(`#${b.dataset.copies}`).title);
  });

  // The clone line is there when it is asked for.
  $('#refbar')?.addEventListener('click', (ev) => {
    const b = ev.target.closest('#clone-toggle');
    if (b) b.setAttribute('aria-expanded', String($('#clone').classList.toggle('open')));
  });

  const step = (words, id) => {
    const li = el('li', { id, class: 'arrive' }, words);
    list.append(li);
    return li;
  };

  if (owner) {
    star0();
    if (!repo) {
      $('#new-version-link').hidden = false;
      $('#new-version-link').href = `/#new-version=${pin}`;
    }
  }
  // An answer that is there at once is not announced first.
  if (!owner) checking = setTimeout(() => setVerdict('checking', 'Checking…'), 150);
  try {
    got = await open(d);
    const { state: s, target: t } = got;
    // What the server showed must be what was verified.
    if (t.cid !== d.version || t.v.content !== d.content || String(t.v.n) !== d.n) {
      throw new Error('the server described a different version than the one that verifies');
    }
    step(`IPNS record signed by ${pin.slice(0, 12)}…, sequence ${s.info.sequence}`);
    step(`Head record ${s.headCid.slice(0, 16)}… signed by the same key, naming version ${got.tip.v.n} as the latest${got.tip.cid === s.h.version ? '' : ' of what is followed'}`);
    step(`Version record ${t.cid.slice(0, 16)}… (version ${t.v.n}) signed by the same key`);
    if (got.note) step(got.note);
    const walk = el('button', { type: 'button', class: 'linkish', id: 'verify-history', onclick: () => walkAll(walk, t) }, 'Check the full history');
    steps.replaceChildren(list, walk);
    if (got.version) {
      forkedFrom(got.version);
      if (!owner) offer(got, d).catch((e) => console.warn(e));
    }
    if (instead) await instead(); else await openPath();
    setVerdict('ok', 'Signed and unchanged');
  } catch (e) { failed(e); }
  reveal();

  async function walkAll(button, t) {
    button.disabled = true;
    const line = step('Walking the history…');
    try {
      const n = await kunai.walkHistory(pin, got.from || got.tip, t, (k) => { line.textContent = `Walking the history… ${k} records so far`; });
      line.textContent = `${n} version records, each signed and linked to those before; version ${t.v.n} is in this pin's history`;
      button.remove();
    } catch (e) {
      line.textContent = `History check failed: ${e.message}`;
      failed(e);
    }
  }

  function setKind(kind) {
    $('#content').dataset.kind = kind;
    setIcon($('#kind-icon'), KIND_ICON[kind]);
  }

  // --- What the page shows ------------------------------------------------------------

  async function openPath() {
    const { version, target } = got;
    const path = d.path || '';
    const { result: at, fetched } = await kunai.resolvePath(version, path);
    if (!at) throw new Error('this version does not have what the link covers');
    if (target.v.tree) {
      step(at.commit === 'path' ? `What this link covers, ${at.top.cid.slice(0, 16)}…, follows by its hashes from the signed version's root tree`
        : `Root tree ${target.v.content.slice(0, 16)}… named by the signed version; its git tree ID ${at.root_git.slice(0, 12)}… ${at.commit === 'checked' ? `gives the signed commit, with ${target.v.parents.length > 1 ? 'the versions before it as its parents' : 'the previous version as its parent'}` : 'gives the signed commit (a previous record is gone, so its parent is not checked)'}`);
      if (repo) step(`Path /${at.path}: ${count(at.dirs, 'directory', 'directories')} checked from the root down, each against the git tree ID and size its parent names (${count(fetched, 'block')} fetched)`, 'verified-path-step');
    }
    if (!repo) { await showFile(at.entry, '', $('#content')); return; }
    if (owner) {
      const top = await kunai.resolvePath(version, '');
      $('#pin-size').textContent = size(top.result.entry.size);
      setKind('folder');
      if (at.entries) {
        $('#clone-url').textContent = `${$('#clone-url').dataset.base}/${pin}`;
        $('#clone').hidden = false;
        $('#refbar').append(el('button', { type: 'button', class: 'ghost strong', id: 'clone-toggle', 'aria-expanded': 'false', 'aria-controls': 'clone' }, icon('term', 16), 'Clone'));
      }
      crumbs(path, !at.entries);
      $('#files').hidden = false;
    }
    if (at.entries) await showDirectory(at.entries, path);
    else await showFile(at.entry, path, $('#at-path'));
    if (owner) justPinned();
    lastChanged(at.entries, path).catch((e) => console.warn(e));
  }

  /// The order a directory is shown in, here and by the server
  /// (`folders_first`): folders, then everything else, each by name.
  function foldersFirst(entries) {
    return [...entries.filter((e) => e.kind === 'dir'), ...entries.filter((e) => e.kind !== 'dir')];
  }

  function crumbs(path, file) {
    const segs = path.split('/').filter(Boolean);
    $('#crumbs').replaceChildren(el('a', { id: 'root-crumb', href: segs.length ? href('') : d.base, 'aria-current': segs.length ? null : 'page' }, d.name),
      ...segs.flatMap((s, i) => [icon('chev', 14), i + 1 === segs.length ? el('span', { 'aria-current': 'page' }, s) : el('a', { href: href(segs.slice(0, i + 1).join('/')) }, s)]),
      ...(file ? [el('span', { class: 'brk' })] : []), el('span', { class: 'filemeta', id: 'file-meta', hidden: !file }));
  }

  async function showDirectory(signed, path) {
    const entries = foldersFirst(signed);
    if (!owner) {
      const shown = $$('#listing > li').map((li) => `${li.dataset.name} ${li.dataset.cid}`);
      if (shown.join('\n') !== entries.map((e) => `${e.name} ${e.cid}`).join('\n')) throw new Error('the server listed different entries than the verified directory');
      step(`The listing shows the verified directory's ${count(entries.length, 'entry', 'entries')}`);
      return;
    }
    $('#at-path').replaceChildren(entries.length ? el('ul', { class: 'listing', id: 'listing', 'data-source': 'browser' }, ...entries.map((e) => row(e, path)))
      : el('p', { class: 'none' }, 'This folder is empty.'));
    const readme = entries.find((e) => (e.kind === 'file' || e.kind === 'exec') && K.is_readme(e.name) && e.size <= 1 << 20);
    if (!readme) return;
    reveal(); // it is under all else, and may come after
    const { result: f } = await kunai.readPath(got.version, join(path, readme.name));
    if (!f.text) return;
    const div = el('div', { class: 'box arrive', id: 'readme' }, el('p', { class: 'boxname' }, icon('doc', 16), readme.name));
    const body = el('div', {});
    body.innerHTML = trusted.createHTML((await kunai.renderer()).render(new TextDecoder().decode(f.bytes), f.lang)); // sanitized by kunai-render
    div.append(...body.childNodes);
    $('#files').after(div);
  }

  function row(e, path) {
    const dir = e.kind === 'dir';
    const inner = [icon(dir ? 'folderf' : fileIcon(e.name), 18), el('span', { class: 'name' }, e.name),
      e.kind === 'symlink' ? el('span', { class: 'tag' }, 'link') : e.kind === 'gitlink' ? el('span', { class: 'tag' }, 'submodule') : null,
      el('span', { class: 'size' }, dir || e.kind === 'gitlink' ? '' : size(e.size)), el('span', { class: 'v' }), el('span', { class: 'go' }, icon('chev', 16))];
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
    if (owner && !whole) offerDelete();
    const picture = fileIcon(name) === 'img';
    if (e.size > SHOW_MAX || (!owner && !picture && e.size > 1 << 20)) {
      step(`Entry ${e.name}: ${size(e.size)}, ${e.cid.slice(0, 16)}…; \`kunai get\` checks the whole file`);
      if (owner && e.size > READ_MAX) at.replaceChildren(byCommand(name, e.size, path));
      else if (owner) at.replaceChildren(noPreview(name, e.size, async () => (await kunai.readPath(got.version, path)).result.bytes));
      return;
    }
    const progress = el('p', { class: 'none', id: 'file-progress', role: 'status' }, 'Opening…');
    let f;
    try {
      f = (await kunai.readPath(got.version, path, (n, of) => {
        progress.textContent = `Fetching and checking ${n} of ${count(of, 'block')}…`;
        // A file of many blocks takes a while: the page is there before it.
        if (owner && of > 8 && !progress.isConnected) { at.replaceChildren(progress); reveal(); }
      })).result;
    } catch (x) {
      if (x.status !== 404 && x.status !== 410) throw x;
      step('Its content was removed by its author');
      progress.textContent = 'Its content was removed.';
      if (owner) at.replaceChildren(progress);
      return;
    }
    if (got.target.v.tree) step(`File ${f.name}: ${size(f.size)}, every block and its git blob ID checked`, 'verified-file-step');
    else step(`Content ${got.target.v.content.slice(0, 16)}… matches its hash and opens with ${owner ? 'your key' : "this link's key"}`, 'verified-file-step');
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
      if (!whole) offerEdit(f);
      const [kind, html] = (await kunai.renderer()).view(name, f.lang, text);
      const div = el('div', { id: 'rendered', 'data-source': 'browser', 'data-lang': f.lang });
      div.innerHTML = trusted.createHTML(html); // sanitized by kunai-render, as on the server
      at.replaceChildren(div);
      if (whole) setKind(kind);
      const n = $$('.ln', div).length;
      if (!whole) say(`${n ? `${count(n, 'line')} · ` : ''}${size(f.size)}`);
    }
    if (whole) offerText(text);
  }

  function offerText(text) {
    const pre = el('pre', { class: 'plain', id: 'verified-text', hidden: true }, text);
    $('#content').append(pre);
    steps.append(el('button', { type: 'button', class: 'linkish', id: 'show-verified', onclick: (ev) => {
      const checked = pre.hidden;
      pre.hidden = !checked;
      $('#rendered').hidden = checked;
      ev.currentTarget.textContent = checked ? 'Show the page again' : 'Show the text that was checked';
    } }, 'Show the text that was checked'));
  }

  function noPreview(name, bytes, read) {
    return el('div', { class: 'nopreview', id: 'binary' }, el('span', { class: 'round' }, icon('doc', 24)),
      el('strong', {}, 'No preview for this file'),
      el('p', {}, 'It is stored and versioned like the rest. Download it to open it.'),
      el('button', { type: 'button', class: 'solid', id: 'download-big', onclick: async (ev) => {
        const b = ev.currentTarget;
        b.disabled = true;
        try { save(await read(), name); } catch (e) { flash($('span', b), `Not downloaded: ${e.message}`, 5000); }
        b.disabled = false;
      } }, icon('dwn', 18), el('span', {}, `Download ${size(bytes)}`)));
  }

  /// A file too large for a browser, as the server shows it at a link.
  function byCommand(name, bytes, path) {
    const address = `${location.origin}${d.base}${path ? `/files/${encodePath(path)}` : ''}`;
    const line = `kunai get ${quoted(address)} -o ${quoted(name)}`;
    return el('div', { class: 'nopreview', id: 'too-large' }, el('span', { class: 'round' }, icon('term', 24)),
      el('strong', {}, name),
      el('p', {}, `${size(bytes)}. This is too large for a browser. Fetch it in a terminal:`),
      el('div', { class: 'clone' }, el('div', {}, el('span', { class: 'mono', id: 'get-line' }, line),
        el('button', { type: 'button', id: 'copy-get', 'aria-label': 'Copy the command' }, el('span', {}, 'Copy')))));
  }
  document.addEventListener('click', async (ev) => {
    const b = ev.target.closest('#copy-get');
    if (b) flash($('span', b), (await copy($('#get-line').textContent)) ? 'Copied' : 'Copy failed');
  });

  /// The owner's download buttons hand over bytes this browser opened.
  function downloads(f, name, whole) {
    const button = (id, i) => el('button', { type: 'button', class: 'ib', id, 'aria-label': whole ? 'Download' : 'Download this file', title: whole ? 'Download' : 'Download this file', onclick: () => save(f.bytes, name) }, icon(i, 18));
    if (whole) $('#raw-link').replaceWith(button('raw-link', 'down')); else $('#crumbs').append(button('download', 'dwn'));
  }

  /// Why the file in view cannot get a new version from here, if so: it has
  /// to be on a branch, at its latest version. `to` is what was asked.
  function notHereWhy(to) {
    if (view.full.startsWith('refs/tags/')) return `A tag stays as it is. Switch to a branch to ${to}.`;
    return old || got.target.cid !== tip.cid ? `Open the latest version to ${to}.` : null;
  }
  /// What edit.js needs to know of the file in view.
  function inView() {
    return { index, names, view, d, access: got.access, target: got.target, last: got.state.h.last ?? got.state.v.n };
  }

  /// A button beside the download that loads edit.js. Where it cannot work
  /// it is there, dimmed, and says why.
  function changeButton(id, name, i, why, run) {
    const b = el('button', { type: 'button', class: 'ib', id, 'aria-disabled': why ? 'true' : null, 'aria-label': why ? `${name}. ${why}` : name, title: why || name }, icon(i, 18));
    b.addEventListener('click', async () => {
      if (why || b.disabled) return;
      b.disabled = true;
      try {
        const part = await kunai.part('edit.js');
        $('#file-pinned')?.remove();
        $('#file-delete')?.remove();
        await run(part, b);
      } catch (e) { console.warn(e); flash($('#file-meta'), 'Not opened'); }
      b.disabled = false;
    });
    return b;
  }

  /// Delete, for any file.
  function offerDelete() {
    if (!view) return;
    $('#crumbs').append(changeButton('delete-file', 'Delete', 'trash', notHereWhy('delete'), (part, b) => part.askDelete({ ...inView(), back: () => b.focus() })));
  }

  /// Edit, for a text file.
  function offerEdit(f) {
    if (!view || f.size > TEXT_MAX) return;
    const text = new TextDecoder('utf-8', { ignoreBOM: true }).decode(f.bytes);
    const ends = text.replaceAll('\r\n', '');
    const why = notHereWhy('edit')
      || (ends.includes('\r') || (ends.includes('\n') && ends !== text) ? 'This file mixes different line ends, which a browser would change. Edit it on your computer.' : null);
    const parts = () => ['#file-meta', '#edit-file', '#delete-file', '#download', '#at-path'].map((x) => $(x));
    $('#file-meta').after(changeButton('edit-file', 'Edit', 'pen', why, async (part, b) => {
      await part.editFile({ ...inView(), text, back: () => { for (const x of parts()) x.hidden = false; b.focus(); } });
      for (const x of parts()) x.hidden = true;
    }));
  }

  /// Once, on the file that was edited here a moment ago, or on the folder
  /// that one was deleted from.
  function justPinned() {
    let p = null;
    try { p = JSON.parse(sessionStorage.getItem('kunai-pinned')); sessionStorage.removeItem('kunai-pinned'); } catch (_) { /* nothing was left */ }
    if (!p || p.pin !== pin || p.path !== d.path || String(p.n) !== d.n) return;
    const line = el('div', { class: 'pinned-line arrive', id: 'file-pinned', role: 'status' }, icon('check', 18));
    $('#crumbs').after(line);
    // After the line itself, so that it is read out.
    line.append(el('span', {}, el('b', {}, `v${p.n} is pinned`), `${p.branch ? ` on ${p.branch}` : ''}${p.gone ? `, without ${p.gone}. It is still in v${p.was}.` : `. v${p.was} is kept in ${phone() ? 'Versions' : 'Details'}.`}`),
      el('button', { type: 'button', class: 'ib', 'aria-label': 'Dismiss', onclick: () => { line.remove(); ($('#edit-file') || $('#root-crumb')).focus(); } }, icon('x', 16)));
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

  /// Which version last changed each row: walk back through the versions
  /// this page lists until every row's block is accounted for. A file keeps
  /// its block while it does not change.
  async function lastChanged(entries, path) {
    if (!entries || !entries.length) return;
    const cells = new Map($$('#listing > li').map((li) => [li.dataset.name, $('.v', li)]));
    const open = new Map(entries.map((e) => [e.name, e.cid]));
    // Over the first parents: what came with a merge, changed there.
    let x = got.target;
    const settle = (names) => { for (const name of names) { put(cells.get(name), `v${x.v.n}`); arrive(cells.get(name)); open.delete(name); } };
    for (let i = 0; i < 20 && open.size; i++) {
      if (!x.v.prev) { settle([...open.keys()]); return; }
      let was;
      let prev;
      try {
        prev = await kunai.recordAt(pin, x.v.prev);
        const at = (await kunai.resolvePath(new K.Version(got.access, prev.cid, prev.bytes), path)).result;
        was = new Map(((at && at.entries) || []).map((e) => [e.name, e.cid]));
      } catch (e) {
        if (!prev || !/no such path/.test(e.message)) return; // removed, or under a key from before
        was = new Map();
      }
      settle([...open].filter(([name, cid]) => was.get(name) !== cid).map(([name]) => name));
      x = prev;
    }
  }

  // --- What a page of text can do -----------------------------------------------------

  wireView($('#content'));
  const lines = $('#rendered') ? wireLines($('#rendered'), () => labelCopy()) : null;
  const middle = $(`.mnav [data-do="${owner ? 'sheet-links' : 'copy-link'}"]`);
  const codePage = lines && (repo ? $('#files #rendered') : $('#content').dataset.kind === 'code');
  function labelCopy() {
    if (codePage) $('.upto', middle).textContent = lines.label();
  }
  if (codePage) {
    middle.dataset.do = 'copy-code';
    setIcon(middle, 'copy');
    middle.setAttribute('aria-label', 'Copy the code');
    labelCopy();
    middle.addEventListener('click', async () => { flash($('.upto', middle), (await copy(lines.text())) ? 'Copied' : 'Copy failed'); });
  }
  const clone = $('#copy-clone');
  if (clone) {
    clone.addEventListener('click', async () => {
      const good = await copy($('#clone-line').textContent.trim());
      flash($('span', clone), good ? 'Copied' : 'Copy failed');
      setIcon(clone, good ? 'check' : 'x');
      arrive($('svg', clone));
      setTimeout(() => { setIcon(clone, 'link'); arrive($('svg', clone)); }, 1400);
    });
  }

  // --- A reader's link ------------------------------------------------------------------

  const link = `${location.origin}${d.link}`;
  if (!owner) {
    for (const b of [$('#copy-link'), codePage ? null : middle]) b?.addEventListener('click', () => copyBy(b, link));
  }

  // --- The owner ------------------------------------------------------------------------

  if (owner) {
    const unpin = $('#unpin');
    unpin.addEventListener('click', () => {
      const all = ['Unpin it', 'unpin-pin', async () => { await kunai.unpin(pin); location.href = '/pins'; }];
      const many = got && (got.state.h.last ?? got.state.v.n) > 1;
      const one = [`Only v${d.n}`, 'unpin-version', async () => { await kunai.unpin(pin, d.version); location.href = `/p/${pin}`; }];
      ask(unpin, many
        ? `Every share link of this pin stops working. Or take out only v${d.n}: its record stays in the history and its content is deleted here. Copies on other IPFS nodes are not in kunai's hands; they stay encrypted.`
        : "Every share link of this pin stops working, and its content is deleted here. Copies on other IPFS nodes are not in kunai's hands; they stay encrypted.", many ? [all, one] : [all]);
    });
    const stamp = $('#stamp');
    stamp.addEventListener('click', async () => {
      stamp.disabled = true;
      $('span', stamp).textContent = 'Asking the calendars…';
      try {
        stamped(await kunai.stamp(index, d.version));
        $('#existed').tabIndex = -1;
        $('#existed').focus();
      } catch (e) {
        console.warn(e);
        $('span', stamp).textContent = `Not stamped: ${e.message}`;
      }
      stamp.disabled = false;
    });
    if (got) beside.push(linkPanel({ pin, index, names, view, d, version: got.version, old }));
  }

  // --- The phone's "More" -------------------------------------------------------------------

  const more = el('section', { class: 'sheet-only' });
  if (owner && !repo) more.append(el('a', { href: `/#new-version=${pin}` }, icon('pen', 20), 'New version'));
  const raw = $('#raw-link');
  if (raw && !raw.hidden) more.append(el('button', { type: 'button', onclick: () => raw.click() }, icon('down', 20), 'Download'));
  if (codePage && !owner) more.append(el('button', { type: 'button', id: 'sheet-copy-link', onclick: async (ev) => { flash(ev.currentTarget.lastChild, (await copy(link)) ? 'Copied' : 'Copy failed'); } }, icon('link', 20), el('span', {}, 'Copy link')));
  if (codePage && owner) more.append(el('button', { type: 'button', id: 'sheet-share', onclick: () => { openSheet('links'); } }, icon('link', 20), 'Share links'));
  more.append(el('button', { type: 'button', onclick: goToVerified }, icon('shield', 20), 'Signature'));
  $('#history').after(more);

  // --- What each version changed ---------------------------------------------------------------

  let counted = false;
  async function countChanges() {
    if (counted || repo || !got || !$('#rendered')) return;
    counted = true;
    const rows = $$('#history li').filter((li) => !$('.gone', li)).slice(0, 11);
    const texts = new Map();
    const textOf = async (li) => {
      if (!texts.has(li)) {
        const { result: f } = await kunai.readPath(await kunai.olderVersion(got.access, li.dataset.cid), '');
        if (!f.text) throw new Error('not text');
        texts.set(li, new TextDecoder().decode(f.bytes));
      }
      return texts.get(li);
    };
    for (let i = 0; i < Math.min(rows.length, 10); i++) {
      const n = Number(rows[i].dataset.n);
      const prev = rows[i + 1];
      if (n > 1 && !(prev && Number(prev.dataset.n) === n - 1)) continue;
      try {
        const diff = K.line_diff(n > 1 ? await textOf(prev) : '', await textOf(rows[i]));
        const added = diff.filter((l) => l.op === '+').length;
        const gone = diff.filter((l) => l.op === '-').length;
        const cell = $('.diff', rows[i]);
        cell.textContent = [added || !gone ? `+${added}` : '', gone ? `−${gone}` : ''].filter(Boolean).join(' ');
        arrive(cell);
      } catch (e) {
        console.warn(e); // its content is gone; the others still count
      }
    }
  }
  /// How long the instance keeps an own pin.
  let asked = !owner;
  async function sayKept() {
    if (asked) return;
    asked = true;
    try {
      const at = await kunai.removedAfter(index);
      $('#kept-until').textContent = at ? `Kept until ${day(at)}, unless somebody opens it through a link. ` : 'Kept until you unpin it. ';
      arrive($('#kept-until'));
    } catch (e) { console.warn(e); asked = false; }
  }
  const opened = () => { countChanges(); return sayKept(); };
  document.addEventListener('details-open', opened);
  if (root.dataset.rail) beside.push(opened());
  // The details in one step, so that nothing in them makes room for the rest.
  const all = owner ? Promise.allSettled(beside).then(() => ready('rail', ...$$('#details>:not(.outline)'))) : null;

  // The list of pins learns what this page found out about an own pin.
  if (owner && got && got.target.cid === got.state.h.version) {
    await learn(index, got, names, $('#content').dataset.kind).catch((e) => console.warn(e));
  }
  if (owner && !K.is_account_index(index)) {
    const b = $('#star');
    b.addEventListener('click', () => star(index, !book.isFavorite(index)).catch((e) => { b.title = e.message; }));
    document.addEventListener('book-changed', star0);
    await book.isOpen();
    if (!book.row(pin)) await book.all();
    star0();
    b.hidden = !book.row(pin); // a pin that the list does not have
  }
  if (!owner) keepLink(d, link);
  await all;

  function star0() {
    const b = $('#star');
    if (kunai.K.is_account_index(index)) b.hidden = true; else showStar(b, book.isFavorite(index));
  }
}

/// A reader keeps this link, under a name of their own. It is a secret of
/// whoever made it: it goes into the account pin, sealed, and nowhere else.
function keepLink(d, address) {
  const b = $('#save-link');
  // The plain link, without a version or a path behind it.
  const link = address.replace(/^(https?:\/\/[^/]+\/s\/[^/?#]+).*$/, '$1');
  const show = () => {
    const s = book.savedAt(link);
    const words = s ? `Saved as ${s.name}` : 'Save this link';
    if (b.title === words && b.getAttribute('aria-pressed') === String(!!s)) return;
    b.setAttribute('aria-pressed', String(!!s));
    b.setAttribute('aria-label', words);
    b.title = words;
    setIcon(b, s ? 'starf' : 'star');
  };
  const close = () => { $('#save-form')?.remove(); b.setAttribute('aria-expanded', 'false'); b.focus(); };
  b.addEventListener('click', () => {
    if ($('#save-form')) { close(); return; }
    const s = book.savedAt(link);
    const problem = el('p', { class: 'strong', role: 'alert' });
    const name = el('input', { type: 'text', id: 'save-name', maxlength: 200, autocomplete: 'off' });
    name.value = s ? s.name : d.name || 'Untitled';
    const act = (op) => async (ev) => {
      ev.preventDefault();
      try {
        await kunai.ensureSeed();
        await book.change(op());
        close();
        show();
      } catch (e) { problem.textContent = e.message; }
    };
    const form = el('form', { id: 'save-form', class: 'arrive', onsubmit: act(() => ({ op: 'save', link, name: name.value, at: kunai.now() })) },
      el('label', { for: 'save-name' }, s ? 'Saved as' : 'Save this link as'), name,
      el('div', { class: 'two' }, el('button', { type: 'submit', class: 'solid', id: 'save-it' }, 'Save'),
        s ? el('button', { type: 'button', class: 'ghost strong', onclick: act(() => ({ op: 'forget', link, at: kunai.now() })) }, 'Remove') : null,
        el('button', { type: 'button', class: 'ghost strong', onclick: close }, 'Cancel')),
      el('p', { class: 'small' }, icon('lock', 14), 'It is kept encrypted with your own list of pins. Whoever made the link can still end it.'), problem);
    form.addEventListener('keydown', (ev) => { if (ev.key === 'Escape') { ev.stopPropagation(); close(); } });
    $('#scroll').before(form);
    b.setAttribute('aria-expanded', 'true');
    name.focus();
    name.select();
  });
  document.addEventListener('book-changed', show);
  book.isOpen().then(show).catch((e) => console.warn(e));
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

/// One question at a time, where the button was.
function ask(where, words, buttons) {
  $('#ask')?.remove();
  const back = document.activeElement;
  const box = el('div', { class: 'confirm arrive', id: 'ask', role: 'group', 'aria-label': 'Are you sure?' }, el('p', { role: 'alert' }, ...[words].flat()));
  const close = () => { box.remove(); if (back && back.isConnected) back.focus(); };
  const problem = el('p', { class: 'strong', role: 'alert' });
  box.append(el('div', { class: 'two' }, ...buttons.map(([label, id, run]) => el('button', { type: 'button', id, class: 'sure', onclick: async (ev) => {
    const b = ev.currentTarget;
    b.disabled = true;
    try { await run(b); close(); } catch (e) { problem.textContent = `Not done: ${e.message}`; b.disabled = false; b.textContent = label; }
  } }, label)), el('button', { type: 'button', onclick: close }, 'Cancel')), problem);
  where.after(box);
  $('button', box).focus();
}

// --- The owner's share links ----------------------------------------------------------------

const ENDS = [['1 hour', 3600], ['1 day', 86400], ['7 days', 7 * 86400], ['Never', null]];

function linkPanel({ index, names, view, d, version, old }) {
  const form = $('#link-form');
  const add = $('#new-link');
  const note = $('#links-note');
  const path = d.path || '';
  const inView = path.split('/').pop();
  let rows = [];
  const drawn = new Map();

  async function refresh() {
    try {
      const { links, limit } = await kunai.shareLinks(index);
      rows = links;
      $('#share-count span').textContent = rows.length ? count(rows.length, 'share link') : 'No share links';
      $('#link-count').textContent = limit === null ? String(rows.length) : `${rows.length} of ${limit}`;
      drawRows($('#links'), rows, drawn, { key: (l) => l.id, sign: (l) => row(l).textContent, draw: row });
      note.textContent = '';
    } catch (e) {
      note.textContent = `The share links could not be read: ${e.message}`;
    }
  }

  function row(l) {
    const t = kunai.now();
    const what = l.path || 'The whole pin';
    const li0 = l.version ? $$('#history li').find((li) => li.dataset.cid === l.version) : null;
    const forks = l.fork ? 'may be forked' : null;
    const only = l.version ? `${li0 ? `v${li0.dataset.n}` : 'one version'} only` : l.follows ? kindly(l.follows) : null;
    const ends = l.ends ? `Ends in ${span(l.ends - t)}` : 'No end';
    const opened = l.window && !l.first_used ? `, or ${span(l.window)} after it is first opened` : '';
    const used = l.last_used ? `Last used ${t - l.last_used < 60 ? 'just now' : `${span(t - l.last_used)} ago`}` : 'Not used yet';
    const li = el('li', { 'data-id': l.id, 'data-short': l.short },
      el('div', { class: 'l' }, el('strong', { class: 'label' }, l.label || `Link ${l.short}`), el('button', { type: 'button', class: 'linkish revoke', 'aria-label': `Revoke ${l.label || `link ${l.short}`}` }, 'Revoke')),
      el('span', { class: 'covers' }, [what, only, forks].filter(Boolean).join(', ')),
      el('span', { class: 'ends', title: l.ends ? utc(l.ends) : null }, ends + opened),
      el('div', { class: 'l' }, el('span', { class: 'used' }, used), el('button', { type: 'button', class: 'linkish lockout', 'aria-label': `Lock out past readers of ${what}` }, 'Lock out past readers')));
    $('.lockout', li).addEventListener('click', () => lockOut(l, li));
    $('.revoke', li).addEventListener('click', () => ask(li.lastChild,
      'This link stops working for everybody. Whoever opened it may have kept what they read, and a key they kept still opens this part of the pin wherever its encrypted blocks are.',
      [['Revoke it', 'really-revoke', async () => {
        await kunai.unshare(index, l.id);
        await refresh();
        note.textContent = 'Revoked. That link no longer opens anything.';
        add.focus();
      }]]));
    return li;
  }

  /// Re-key what a link covers. Said before: what it does, what it costs,
  /// which links end, and what it does not undo.
  function lockOut(l, li) {
    const what = l.path || 'the whole pin';
    const all = rows.filter((x) => kunai.K.rekey_ends(x.path, l.path)).length;
    const above = rows.filter((x) => !kunai.K.rekey_ends(x.path, l.path) && kunai.K.rekey_ends(l.path, x.path) && !x.version).map((x) => `“${x.label || `Link ${x.short}`}”`);
    const cost = el('span', { id: 'lock-size' }, 'everything under it');
    ask(li.lastChild, ['From the next version on, a key somebody kept opens nothing of ', el('b', {}, what), ': up to ', cost, ` is uploaded again, and the ${all === 1 ? 'link to it ends' : `${all} links to it end`}. Versions already published stay readable with the old key.`],
      [['Lock them out', 'really-lock', async (b) => {
        const { n } = await kunai.rekey(index, l.path, (done, of) => { if (of) b.textContent = `Sealing ${done} of ${of}…`; });
        const go = above.length ? ` ${above.join(', ')} still ${above.length === 1 ? 'opens' : 'open'} it, being for a folder above.` : '';
        try { sessionStorage.setItem('kunai-note', `v${n} seals ${what} under new keys. kunai added it, a commit of its own with the same files. Links made from now on open it from v${n} on.${go}`); } catch (_) { /* only the words are lost */ }
        if (old) location.href = `/p/${d.pin}`; else location.reload();
        await new Promise(() => {});
      }]]);
    kunai.resolvePath(version, l.path).then(({ result }) => { if (result) cost.textContent = size(result.entry.size); }).catch(() => {});
  }

  const seg = (label, id, options, on) => {
    const g = el('div', { class: 'seg', role: 'group', 'aria-label': label, id }, ...options.map(([words, value], i) => el('button', { type: 'button', 'data-value': value === null ? '' : value, 'aria-pressed': String(i === on), title: words }, el('span', {}, words))));
    g.addEventListener('click', (ev) => {
      const b = ev.target.closest('button');
      if (!b) return;
      for (const x of $$('button', g)) x.setAttribute('aria-pressed', String(x === b));
      form.dispatchEvent(new Event('changed'));
    });
    return g;
  };
  /// What the link follows: the branch in view, a tag, or this very version.
  const FIXED = 'only';
  function follows() {
    const option = (value, words, on) => el('option', { value, selected: on }, words);
    const group = (label, some) => (some.length ? el('optgroup', { label }, ...some) : null);
    const main = view.full === names.default;
    const branch = !view.full.startsWith('refs/tags/');
    const s = el('select', { id: 'link-follows' },
      group(branch ? 'The branch in view' : 'The tag in view', [option(main ? '' : view.full, `${said(view.full)}${main ? ', the default branch' : ''}`, !old)]),
      group('One version', [option(FIXED, `v${d.n}, exactly as it is`, old)]),
      group('Tags', names.tags.filter((r) => r.full !== view.full).map((r) => option(r.full, r.name))));
    s.addEventListener('change', () => form.dispatchEvent(new Event('changed')));
    return [el('label', { class: 'ask', for: 'link-follows' }, 'What it follows'), s];
  }
  const chosen = (id) => $(`#${id} [aria-pressed="true"]`).dataset.value;

  function showForm(open) {
    form.hidden = !open;
    $('#share').dataset.step = open ? 'new' : 'list';
    add.hidden = open;
    add.setAttribute('aria-expanded', String(open));
    if (!open) { form.replaceChildren(); return; }
    arrive(form);
    let anyway = false;
    const make = el('button', { type: 'submit', class: 'solid', id: 'make-link' }, icon('link', 16), el('span', {}, 'Copy new link'));
    const problem = el('p', { class: 'strong', id: 'link-problem', role: 'alert' });
    form.replaceChildren(
      el('h2', { class: 'cap' }, 'New link'),
      ...(path ? [el('p', { class: 'ask' }, 'What it shows'), seg('What it shows', 'link-what', [['The whole pin', ''], [inView, path]], 1)] : []),
      ...(view ? follows() : []),
      el('p', { class: 'ask' }, 'When it ends'), seg('When it ends', 'link-ends', ENDS, 2),
      el('label', { class: 'tickline' }, el('input', { type: 'checkbox', id: 'link-window' }), el('span', {}, 'Ends 10 minutes after it is first opened')),
      el('label', { class: 'tickline' }, el('input', { type: 'checkbox', id: 'link-fork' }), el('span', {}, 'Allow a fork')),
      el('p', { class: 'small', id: 'link-fork-says' }, 'Whoever has the link may then make a pin of their own from it, which says that it is from yours. This is a permission, not a barrier: whoever can read can copy.'),
      el('label', { class: 'ask', for: 'link-label' }, 'Label, which only you can read'),
      el('input', { type: 'text', id: 'link-label', maxlength: 100, autocomplete: 'off', placeholder: 'Who is it for?' }),
      ...(old && !view ? [el('p', { class: 'small', id: 'link-old' }, `This link will show v${d.n} only. To share the latest version, go back to it first.`)] : []),
      problem,
      el('div', { class: 'two' }, make, el('button', { type: 'button', id: 'link-cancel', onclick: () => { showForm(false); add.focus(); } }, 'Cancel')));
    /// The version the link would show now, ready to be shared, and how. The
    /// one in view needs nothing more, so that the link can be copied at once.
    const target = async (covers) => {
      const follow = view ? $('#link-follows').value : '';
      if (!view || follow === FIXED) return { version, terms: { fixed: old || !!view } };
      if (follow === '') {
        if (!old) return { version, terms: {} };
        const now = await kunai.openVersion(await kunai.ownerAccess(index));
        await kunai.resolvePath(now.version, covers);
        return { version: now.version, terms: {} };
      }
      const { at, epoch, added } = await kunai.caughtUp(index, follow);
      const v = at === d.version ? version : await kunai.olderVersion(await kunai.ownerAccess(index), at);
      if (v !== version) await kunai.resolvePath(v, covers);
      return { version: v, terms: { follow, epoch }, added };
    };
    form.addEventListener('changed', () => { anyway = false; $('#share-secrets')?.remove(); $('span', make).textContent = 'Copy new link'; });
    form.onsubmit = async (ev) => {
      ev.preventDefault();
      if (make.disabled) return;
      problem.textContent = '';
      try {
        const covers = path ? chosen('link-what') : '';
        make.disabled = true;
        const to = await target(covers);
        const found = to.version.findings(covers);
        make.disabled = false;
        if (found.length && !anyway) {
          anyway = true;
          problem.before(secretsIn(found));
          $('span', make).textContent = 'Share anyway';
          return;
        }
        make.disabled = true;
        const ends = chosen('link-ends');
        const l = kunai.share(to.version, covers, {
          label: $('#link-label').value.trim(), expires: ends ? Number(ends) : null, window: $('#link-window').checked ? 600 : null, fork: $('#link-fork').checked, ...to.terms,
        });
        const copied = copy(l.link);
        await l.made;
        made(l.link, await copied);
        await refresh();
        if (to.added) note.textContent = `kunai added a commit of its own to ${kindly(to.terms.follow)}: v${to.added}, with the same files under the keys this pin has since it was re-keyed.`;
      } catch (e) {
        make.disabled = false;
        problem.textContent = `No link was made: ${e.message}`;
      }
    };
    $('button', form).focus();
  }

  function made(link, good) {
    showForm(false);
    $('#made-link')?.remove();
    const b = el('button', { type: 'button', class: 'ghost strong', id: 'copy-made' }, icon(good ? 'check' : 'copy', 16), el('span', {}, good ? 'Copied' : 'Copy'));
    b.addEventListener('click', async () => { const ok = await copy(link); $('span', b).textContent = ok ? 'Copied' : 'Copy failed'; });
    add.after(el('div', { class: 'made arrive', id: 'made-link', role: 'status' }, el('span', { class: 'linkbox', id: 'made-text' }, link), b, el('p', { class: 'small' }, 'This is the only time it is shown.')));
    b.focus();
  }

  add.addEventListener('click', () => showForm(true));
  $('#share-title').textContent = `Share ${d.name}`;
  document.addEventListener('share-open', () => { if (form.hidden && !$('#made-link')) showForm(true); });
  // A sheet starts with the links again.
  document.addEventListener('share-shut', () => showForm(false));
  let left = null;
  try { left = sessionStorage.getItem('kunai-note'); sessionStorage.removeItem('kunai-note'); } catch (_) { /* nothing was left */ }
  if (left) openShare(true, false);
  else if (!$('#share').hidden && !phone()) showForm(true); // pressed before this was here
  return refresh().then(() => { if (left) note.textContent = left; });
}
