// A pin's page. At a share link the server renders the pin and this checks
// it against the raw signed blocks. At a pin's own address the server's page
// is blank, and this opens the pin with its owner's key, on the device. The
// token of a link and the key are never put in a request. Another version, or
// another folder of an own pin, is opened in place.
import * as kunai from './kunai.js';
import { $, $$, el, icon, copy, size, count, day, short, save, flash, fileIcon, wireView, wireLines, trusted, plusMinus } from './ui.js';
import * as book from './book.js';
import { rest, resting, update, open as openPanel, close, opened, ask, setVerbs, tell, note } from './line.js';
import { star } from './rows.js';
import { where, hashOf, pick, branchPanel, compareWith, compareHash, showHistory, comparePage, kindly, said } from './refs.js';
import { sharePanel, savePanel, clonePanel, waiting } from './share.js';
import { mergeLate } from './late.js';

const SHOW_MAX = 25 * 1024 * 1024;
/// A file above this is not read in the browser at all: its page has the
/// command that fetches it.
const READ_MAX = 100 * 1024 * 1024;
const TEXT_MAX = 1 << 20;
/// How many versions are down the edge.
const TICKS = 7;
const root = document.documentElement;
const quoted = (t) => `'${t.replaceAll("'", "'\\''")}'`;
const encodePath = (p) => p.split('/').filter(Boolean).map(encodeURIComponent).join('/');
const join = (a, b) => (a ? `${a}/${b}` : b);
const utc = (ts) => `${new Date(ts * 1000).toISOString().slice(0, 16).replace('T', ' ')} UTC`;

/// What is open: the pin, the version, the path, and what was found there.
let c = null;
/// Each time something else is opened this goes up, and what was under way
/// for the one before stops.
let turn = 0;
class Stale extends Error {}

/// Run `work(still)`, the way from an address to what the page shows.
async function go(work) {
  const mine = ++turn;
  const still = () => { if (mine !== turn) throw new Stale(); };
  delete root.dataset.ready;
  try { await work(still); } catch (e) { if (!(e instanceof Stale)) throw e; }
  if (mine === turn) root.dataset.ready = 'true';
}

// --- A share link ------------------------------------------------------------------------------

/// `/s/<token>` and below.
export async function pinPage() {
  await kunai.ready;
  const token = location.pathname.split('/')[2];
  const served = { ...$('#pin').dataset };
  const link = served.link;
  let [access, state] = [];
  wire();
  const seed = await kunai.getSeed();

  /// Version `n`, drawn here unless it is the one the server drew.
  const show = (n, cid, created, drawn) => go(async (still) => {
    const base = n === Number(served.latest) || served.fixed === 'true' ? link : `${link}/v/${n}`;
    const d = drawn ? { ...served, version: cid, n: String(n), created, base } : served;
    c = { owner: false, d, pin: d.pin, n, cid, created: Number(created), name: d.name, path: d.path, repo: d.repo === 'true', latest: Number(d.latest), fixed: d.fixed === 'true', old: d.fixed !== 'true' && n !== Number(d.latest), drawn, still, author: d.author, raw: drawn ? null : d.raw,
      href: (p) => `${base}/files/${encodePath(p)}`, top: base, newest: link };
    await page(async () => {
      if (!access) {
        access = await kunai.sharedAccess(token);
        if (access.pin() !== d.pin) throw new Error('the server described a different pin than the one this link opens');
      }
      const only = access.only();
      if (only && only !== cid) throw new Error('the server shows another version than the one this link is for');
      const got = await kunai.openVersion(access, cid, state);
      state = got.state;
      if (!only && got.tip.v.n > Number(d.latest)) got.note = `The newest version, v${got.tip.v.n}, is not shown here: the server says that its author removed it`;
      if (drawn) d.content = got.target.v.content;
      return { access, ...got };
    });
  });
  const wanted = () => Number(location.pathname.match(/\/v\/(\d+)$/)?.[1] || served.latest);
  const step = () => {
    const n = wanted();
    if (n === c.n) return;
    const li = $(`#history li[data-n="${n}"]`);
    if (!li) location.reload(); else show(n, li.dataset.cid, li.dataset.created, true).catch(console.error);
  };
  addEventListener('popstate', step);
  stepping((a) => { history.pushState(null, '', a.getAttribute('href')); step(); }, () => served.path === '' && !new URLSearchParams(location.search).get('before'));
  await show(Number(served.n), served.version, served.created, false);
  if (new URLSearchParams(location.search).get('before')) versionsPanel();
  if (seed) document.addEventListener('book-changed', () => { if (!root.dataset.editing && c.line === 'rest') restLine(); });
}

/// A press on a version, at the edge or in the panel, opens it in place.
function stepping(run, can = () => true) {
  document.addEventListener('click', (ev) => {
    const a = ev.target.closest('#ticks a, #history a.ver, #newer');
    if (!a || ev.ctrlKey || ev.metaKey || ev.shiftKey || ev.altKey || ev.button || !can()) return;
    ev.preventDefault();
    const back = a.closest('#ticks') ? a.dataset.n : null;
    close(false);
    run(a);
    if (back) requestAnimationFrame(() => $(`#ticks a[data-n="${back}"]`)?.focus());
  });
}

// --- An own pin -----------------------------------------------------------------------------------

/// `/p/<pin>`, `/p/<pin>/v/<n>` and `/v/<cid>`, in the browser of whoever
/// owns the pin. The path in a folder is after the #, so that no file name
/// is ever sent. For anybody else the page stays as the server sent it.
export async function ownPage() {
  await kunai.ready;
  const K = kunai.K;
  const at = location.pathname.split('/').filter(Boolean);
  let pin = at[1];
  let only = null; // the version that a `/v/<cid>` address is of
  if (!(await kunai.getSeed())) return;
  if (at[0] === 'v') {
    try { const v = K.verify_version('', at[1], await kunai.getBlock(at[1])); [pin, only] = [v.pin, { n: v.n, cid: at[1] }]; } catch (_) { return; }
  }
  let index;
  try { index = await kunai.ownedIndex(pin); } catch (_) { return; } // not a pin's address
  if (index === null) return;
  wire();
  const load = () => go((still) => ownAt({ pin, index, only: location.pathname.startsWith('/v/') ? only : null, still }));
  const again = () => load().catch(console.error);
  let shown = location.href;
  // The browser says both for one step back; the address says if it was done.
  const moved = () => {
    if (root.dataset.editing) { if (location.href !== shown) c.leave(shown); return; }
    if (location.href === shown) return;
    shown = location.href;
    close(false);
    again().then(() => { scrollTo(0, 0); });
  };
  addEventListener('hashchange', moved);
  addEventListener('popstate', moved);
  stepping((a) => { history.pushState(null, '', a.getAttribute('href')); shown = location.href; again(); });
  ownPage.reload = async (href) => { if (href) history.pushState(null, '', href); shown = location.href; await load(); };
  await load();
}

/// The history of the branch in view stays drawn while one goes about in it.
let drawnHistory = null;

async function ownAt({ pin, index, only, still }) {
  const K = kunai.K;
  const before = new URLSearchParams(location.search).get('before');
  const asked = location.pathname.match(/\/v\/(\d+)$/);
  let n = asked ? Number(asked[1]) : only?.n || null;
  let cid = only?.cid || null;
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
      state = await kunai.fetchState(pin);
      names = state.v.tree ? await kunai.namesOf(index, state) : null;
      if (names && !compare) {
        view = pick(names, ref);
        if (!view) { still(); noName(pin, ref); return; }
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
    still();
    if (e.status === 404 || e.status === 410 || e.status === 451) notHere(e.status, e.instance || e.status === 451); else trouble(e);
    if (e.status === 410) await unlist(index).catch((x) => console.warn(x));
    return;
  }

  const newest = info.versions.find((v) => !v.removed);
  // A version by number is older than the branch in view, unless it is its tip.
  const byNumber = !!asked || !!only;
  const latest = view ? tip.v.n : before || byNumber ? Math.max(n, info.latest) : n;
  const old = view ? byNumber && n !== tip.v.n : n < latest && !(newest && newest.n === n && !before);
  const base = old ? `/p/${pin}/v/${n}` : `/p/${pin}`;
  let got;
  try {
    const access = await kunai.ownerAccess(index);
    got = { access, ...(await kunai.openVersion(access, cid, state)) };
  } catch (e) { still(); trouble(e); return; }
  still();

  const meta = got.version.meta();
  const v = got.target.v;
  const name = meta.title || (v.tree ? 'Untitled folder' : 'Untitled pin');
  const d = { pin, version: cid, content: v.content, n: String(n), latest: String(old ? latest : n), link: `/p/${pin}`, base, path, ref: view?.full || '', name, lang: meta.lang || '', repo: String(!!v.tree) };
  Object.assign($('#pin').dataset, d);
  const hash = (p) => (view ? hashOf(view.full, names.default, p) : p ? `#/${encodePath(p)}` : '');
  c = { owner: true, index, names, view, d, pin, n, cid, created: v.created, name, path, repo: v.tree, latest, old, drawn: true, still, rowOf, info, before: null, compare: names ? compare : null,
    href: (p) => `${base}${hash(p)}`, top: `${base}${hash('')}`, newest: `/p/${pin}${hash(path)}`, reload: ownPage.reload };
  document.title = `${name} · kunai`;
  $('#signer').textContent = pin;
  $('#fingerprint').textContent = v.content;
  $('#verify-command').textContent = `kunai verify ${pin}`;
  $('#private-pin')?.remove();
  $('#view').hidden = false;
  if (view) c.before = v.prev ? (await kunai.recordAt(pin, v.prev)).v.n : null;
  if (names) {
    const key = `${view?.full} ${(tip || got.target).cid}`;
    if (drawnHistory !== key) {
      $('#newer-page').hidden = true;
      await showHistory({ pin, access: got.access, tip: tip || got.target, view: view || { full: names.default }, names, hash: () => (c?.names ? hashOf(c.view.full, c.names.default, c.path) : ''), n, rowOf, drawn: ticks }).then(() => { drawnHistory = key; }).catch((e) => { console.warn(e); $('#older-page').replaceChildren(`Not read: ${e.message}`); $('#older-page').hidden = false; });
    } else {
      // The rows stay, and lead to the path that is open now.
      for (const a of $$('#history a.ver')) a.setAttribute('href', a.getAttribute('href').replace(/#.*$/, '') + hashOf(c.view.full, names.default, path));
    }
  } else ownHistory({ pin, n, old, latest, before, info });
  still();
  await page(async () => got);
  if (before && !names) versionsPanel();
}

/// A page of the versions of a pin of one file, as the server lists them.
function ownHistory({ pin, n, old, latest, before, info }) {
  $('#history ol').replaceChildren(...info.versions.map((x) => {
    const current = x.n === n;
    const gone = x.removed || x.denied;
    const inner = [el('span', { class: 'n' }, `v${x.n}`), el('span', { class: 'subject' }),
      gone ? el('span', { class: 'gone' }, x.by_instance ? 'removed by the instance' : x.removed ? 'removed by you' : 'not served here') : el('span', { class: 'diff' }),
      gone ? null : el('time', { datetime: utc(x.created), title: utc(x.created) }, day(x.created))];
    return el('li', { 'data-n': x.n, 'data-cid': x.cid, 'data-content': x.content_cid, 'data-created': x.created }, gone ? el('span', { class: 'ver gone' }, ...inner)
      : el('a', { class: 'ver', href: x.n === latest || (current && !old) ? `/p/${pin}` : `/p/${pin}/v/${x.n}`, 'aria-current': current ? 'true' : null }, ...inner));
  }));
  $('#newer-page').hidden = !(before && Number(before) <= info.latest);
  $('#newer-versions').href = `/p/${pin}`;
  $('#older-page').hidden = !info.page.next;
  if (info.page.next) $('#older-versions').href = `/p/${pin}?before=${info.versions[info.versions.length - 1].n}`;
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

/// The page says that there is nothing to show, and why.
function notice(id, title, words, line) {
  const box = el('div', { id }, el('p', { class: 'crumbs' }, el('span', {}, location.host)), el('h1', { class: 'title mid', id: 'title' }, title), el('p', { class: 'lead', id: 'lead' }, ...[words].flat()));
  ($('#private-pin') || $('#view')).replaceWith(box);
  $('#ticks').hidden = true;
  document.title = `${title} · kunai`;
  c = null;
  setVerbs(() => []);
  rest({ icon: line, text: title, acts: [{ id: 'to-pins', label: 'Your pins', main: true, href: '/pins' }], slash: true });
  return box;
}

function notHere(status, instance) {
  notice('unavailable', 'This pin is not available', instance ? 'The instance removed it.' : 'It may have been unpinned by its owner, or removed under our content policy.', 'link').dataset.status = status;
}

/// The address names a branch or tag that this pin does not have.
function noName(pin, ref) {
  notice('no-name', 'No such branch or tag', [`This pin has no ${kindly(ref).replace(' ', ' “')}”. It may have been deleted. `, el('a', { href: `/p/${pin}` }, 'Open the default branch')], 'branch');
  addEventListener('hashchange', () => location.reload());
}

function trouble(e) {
  console.warn(e);
  notice('private-pin', 'This pin could not be opened', `Your key is here, but the check failed: ${e.message}`, 'alert').dataset.state = 'failed';
}

// --- One pin, one version, one path --------------------------------------------------------------------

/// What the panel "Signature" says, and the button that opens it.
function verdict(state, words) {
  c.verdict = { state, words };
  $('#verified').dataset.state = state === 'bad' ? 'failed' : state === 'ok' ? 'verified' : 'checking';
  if (opened() === 'signature') update({ text: words, icon: state === 'bad' ? 'alert' : 'shield' }, 'signature');
}

function failed(e) {
  if (e instanceof Stale) throw e;
  console.warn(e);
  verdict('bad', 'Check failed');
  for (const l of $$('.ok-line', $('#verified'))) l.hidden = true;
  $('#verify-problem').hidden = false;
  $('#verify-problem').replaceChildren(icon('alert', 18), el('span', {}, `Do not trust what this page shows: ${e.message}`));
  restLine();
  signaturePanel();
}

const steps = () => $('#verified-steps ul');
function step(words, id) {
  const li = el('li', { id }, words);
  steps().append(li);
  return li;
}

async function page(opening) {
  const { d, still } = c;
  const inside = c.path !== '';
  verdict('checking', 'Checking…');
  c.line = 'rest';
  c.file = null;
  if (c.drawn) {
    // The words above the text come first; the text follows when it is checked.
    for (const l of $$('.ok-line', $('#verified'))) l.hidden = false;
    $('#verify-problem').hidden = true;
    $('#fingerprint').textContent = d.content || '';
  }
  $('#verified-steps').replaceChildren(el('ul', {}));
  if (inside || c.compare) root.dataset.inside = 'true'; else delete root.dataset.inside;
  note();
  crumbs();
  ticks();
  restLine();
  let got;
  try {
    got = await opening();
    still();
    c.got = got;
    c.version = got.version;
    $('#fingerprint').textContent = got.target.v.content;
    const { state: s, target: t } = got;
    // What the server showed must be what was verified.
    if (t.cid !== d.version || t.v.content !== d.content || String(t.v.n) !== d.n) throw new Error('the server described a different version than the one that verifies');
    step(`IPNS record signed by ${c.pin.slice(0, 12)}…, sequence ${s.info.sequence}`);
    step(`Head record ${s.headCid.slice(0, 16)}… signed by the same key, naming version ${got.tip.v.n} as the latest${got.tip.cid === s.h.version ? '' : ' of what is followed'}`);
    step(`Version record ${t.cid.slice(0, 16)}… (version ${t.v.n}) signed by the same key`);
    if (got.note) step(got.note);
    const walk = el('button', { type: 'button', class: 'under', id: 'verify-history', onclick: () => walkAll(walk, got) }, 'Check the full history');
    $('#verified-steps').append(walk);
    if (c.compare) await compareHere(); else await openPath();
    verdict('ok', 'Signed and unchanged');
  } catch (e) { failed(e); return; }
  if (c.line === 'rest') restLine();
  pinned();
  if (c.old && !c.repo && c.doc) await late().catch((e) => console.warn(e)); // removed since: the older one stands alone
  still();
  if (!c.owner) return;
  // The list of pins learns what this page found out about an own pin.
  if (got.target.cid === got.state.h.version && !c.compare) await learn(got).catch((e) => console.warn(e));
  if (!kunai.K.is_account_index(c.index)) { await book.isOpen(); if (!book.row(c.pin)) await book.all(); }
  if (waiting()) share();
}

async function walkAll(button, got) {
  button.disabled = true;
  const line = step('Walking the history…');
  try {
    const n = await kunai.walkHistory(c.pin, got.from || got.tip, got.target, (k) => { line.textContent = `Walking the history… ${k} records so far`; });
    line.textContent = `${n} version records, each signed and linked to those before; version ${got.target.v.n} is in this pin's history`;
    button.remove();
  } catch (e) {
    line.textContent = `History check failed: ${e.message}`;
    failed(e);
  }
}

/// Where one is: the pin, its version and its day, or the way down to a file.
function crumbs() {
  const segs = c.path.split('/').filter(Boolean);
  const kids = [];
  if (c.compare) kids.push(el('a', { id: 'root-crumb', href: `/p/${c.pin}` }, c.name));
  else if (segs.length) {
    kids.push(el('a', { id: 'root-crumb', href: c.top }, c.name), branch(), ...segs.slice(0, -1).map((s, i) => el('a', { href: c.href(segs.slice(0, i + 1).join('/')) }, s)));
  } else {
    kids.push(el('span', { id: 'root-crumb' }, c.name), el('button', { type: 'button', id: 'version-chip', 'aria-label': `Version ${c.n}. Show all versions`, onclick: versionsPanel }, `v${c.n}`),
      el('time', { datetime: utc(c.created), title: utc(c.created) }, day(c.created)), branch(), c.d.official === 'true' ? el('span', {}, el('span', { class: 'official-badge', title: "Named by this instance's operator" }, 'Official')) : null);
  }
  $('#crumbs').replaceChildren(...kids.filter(Boolean));
  if (!c.drawn) return;
  $('#pin-title').textContent = c.compare ? 'What changed' : segs.length ? segs[segs.length - 1] : c.name;
  $('#pin-title').classList.toggle('mid', segs.length > 0 || !!c.compare);
}

function branch() {
  return c.view ? el('button', { type: 'button', id: 'ref-button', 'aria-label': `${kindly(c.view.full)}. Switch branch or tag`, onclick: () => branchPanel(c) }, said(c.view.full), c.view.full.startsWith('refs/tags/') ? ' (tag)' : null) : null;
}

/// The newest versions down the edge, and the one that is open.
export function ticks() {
  const rows = $$('#history li').filter((li) => $('a', li));
  for (const li of rows) if (Number(li.dataset.n) === c.n) $('a', li).setAttribute('aria-current', 'true'); else $('a', li).removeAttribute('aria-current');
  let some = rows.slice(0, TICKS);
  const here = rows.find((li) => Number(li.dataset.n) === c.n);
  if (here && !some.includes(here)) some = [...some.slice(0, TICKS - 1), here];
  const all = rows.length > TICKS || !$('#older-page').hidden;
  $('#ticks').replaceChildren(...some.map((li) => el('a', { href: $('a', li).getAttribute('href'), 'data-n': li.dataset.n, 'aria-current': li === here ? 'true' : null, 'aria-label': `Version ${li.dataset.n}` }, `v${li.dataset.n}`)),
    ...(all ? [el('button', { type: 'button', 'data-all': true, 'aria-label': 'All versions', onclick: versionsPanel }, '⋯')] : []));
  $('#ticks').hidden = !some.length;
}

// --- What the page shows ------------------------------------------------------------------------------------

async function openPath() {
  const { got, path, still, owner, repo } = c;
  const { version, target } = got;
  const { result: at, fetched } = await kunai.resolvePath(version, path);
  still();
  if (!at) throw new Error('this version does not have what the link covers');
  if (target.v.tree) {
    step(at.commit === 'path' ? `What this link covers, ${at.top.cid.slice(0, 16)}…, follows by its hashes from the signed version's root tree`
      : `Root tree ${target.v.content.slice(0, 16)}… named by the signed version; its git tree ID ${at.root_git.slice(0, 12)}… ${at.commit === 'checked' ? `gives the signed commit, with ${target.v.parents.length > 1 ? 'the versions before it as its parents' : 'the previous version as its parent'}` : 'gives the signed commit (a previous record is gone, so its parent is not checked)'}`);
    if (repo) step(`Path /${at.path}: ${count(at.dirs, 'directory', 'directories')} checked from the root down, each against the git tree ID and size its parent names (${count(fetched, 'block')} fetched)`, 'verified-path-step');
  }
  c.kind = at.entries ? 'dir' : 'file';
  c.entries = at.entries;
  // What is drawn here is drawn beside the page, and put on it whole.
  const box = c.drawn ? el('section', { id: 'content' }) : $('#content');
  if (at.entries) await showDirectory(at.entries, box); else await showFile(at.entry, box);
  still();
  if (c.drawn) {
    $('#content').replaceWith(box);
    const doc = $('#rendered > .doc', box);
    $('#pin-title').hidden = doc?.firstElementChild?.tagName === 'H1';
    if (!path) $('#pin-title').classList.toggle('mid', !['text', 'folder'].includes(box.dataset.kind));
  }
  c.doc = !path && !repo ? $('#rendered > .doc') : null;
  wireView(box);
  c.lines = $('#rendered', box) ? wireLines($('#rendered', box), () => (c.lines?.any() ? linesLine() : restLine())) : null;
  if (repo) lastChanged().catch((e) => console.warn(e));
  if (owner && at.entries && !path) c.size = at.entry.size;
}

/// The order a directory is shown in, here and by the server
/// (`folders_first`): folders, then everything else, each by name.
function foldersFirst(entries) {
  return [...entries.filter((e) => e.kind === 'dir'), ...entries.filter((e) => e.kind !== 'dir')];
}

async function showDirectory(signed, box) {
  const entries = foldersFirst(signed);
  if (!c.drawn) {
    const shown = $$('#listing > li').map((li) => `${li.dataset.name} ${li.dataset.cid}`);
    if (shown.join('\n') !== entries.map((e) => `${e.name} ${e.cid}`).join('\n')) throw new Error('the server listed different entries than the verified directory');
    step(`The listing shows the verified directory's ${count(entries.length, 'entry', 'entries')}`);
    return;
  }
  box.dataset.kind = 'folder';
  box.append(entries.length ? el('ul', { class: 'listing', id: 'listing', 'data-source': 'browser' }, ...entries.map(row)) : el('p', { class: 'none' }, 'This folder is empty.'));
  const readme = entries.find((e) => (e.kind === 'file' || e.kind === 'exec') && kunai.K.is_readme(e.name) && e.size <= TEXT_MAX);
  if (!readme) return;
  const { result: f } = await kunai.readPath(c.version, join(c.path, readme.name));
  if (!f.text) return;
  const body = el('div', {});
  body.innerHTML = trusted.createHTML((await kunai.renderer()).render(new TextDecoder().decode(f.bytes), f.lang)); // sanitized by kunai-render
  box.append(el('div', { id: 'readme' }, el('h2', { class: 'cap' }, readme.name), ...body.childNodes));
}

function row(e) {
  const dir = e.kind === 'dir';
  const inner = [el('span', { class: 'name' }, `${e.name}${dir ? '/' : ''}`),
    e.kind === 'symlink' ? el('span', { class: 'tag' }, 'link') : e.kind === 'gitlink' ? el('span', { class: 'tag' }, 'submodule') : null,
    el('span', { class: 'size' }, dir || e.kind === 'gitlink' ? '' : size(e.size)), el('span', { class: 'v' })];
  return el('li', { 'data-kind': e.kind, 'data-name': e.name, 'data-cid': e.cid }, e.kind === 'gitlink' ? el('span', { class: 'r' }, ...inner)
    : el('a', { class: 'r', href: c.href(join(c.path, e.name)) }, ...inner));
}

/// One file: of a folder, or a pin of one file. A reader has it from the
/// server and this checks it; what is opened in place this shows as well.
async function showFile(e, box) {
  const { drawn, repo, path, version } = c;
  const whole = !repo;
  const name = whole ? c.name : e.name;
  const file = { name, size: e.size, kind: e.kind, text: false };
  c.file = file;
  if (e.kind === 'gitlink') {
    file.size = null;
    if (drawn) box.append(el('p', { class: 'none' }, 'A submodule. Its content is not part of this pin.'));
    return;
  }
  const picture = fileIcon(name) === 'img';
  if (e.size > SHOW_MAX || (!drawn && !picture && e.size > TEXT_MAX)) {
    step(`Entry ${e.name}: ${size(e.size)}, ${e.cid.slice(0, 16)}…; \`kunai get\` checks the whole file`);
    if (!drawn) return;
    if (e.size > READ_MAX) box.append(byCommand(name, e.size)); else { box.append(noPreview()); file.read = async () => (await kunai.readPath(version, path)).result.bytes; }
    return;
  }
  let f;
  try {
    f = (await kunai.readPath(version, path, (n, of) => { if (of > 4) update({ sub: `Fetching and checking ${n} of ${count(of, 'block')}…` }); })).result;
  } catch (x) {
    if (x.status !== 404 && x.status !== 410) throw x;
    step('Its content was removed by its author');
    if (drawn) box.append(el('p', { class: 'none' }, 'Its content was removed.'));
    return;
  }
  c.still();
  if (c.got.target.v.tree) step(`File ${f.name}: ${size(f.size)}, every block and its git blob ID checked`, 'verified-file-step');
  else step(`Content ${c.got.target.v.content.slice(0, 16)}… matches its hash and opens with ${c.owner ? 'your key' : "this link's key"}`, 'verified-file-step');
  file.read = async () => f.bytes;
  file.exec = e.kind === 'exec';
  file.lang = f.lang;
  if (e.kind === 'symlink') {
    if (drawn) box.append(el('p', { class: 'none', id: 'symlink' }, 'A symbolic link to ', el('code', {}, new TextDecoder().decode(f.bytes))));
    return;
  }
  const type = c.got.target.v.tree ? kunai.K.image_type(f.name, f.bytes) : null;
  if (type && await showPicture(f, type, box, file)) return;
  if (!f.text) {
    if (drawn) box.append(noPreview());
    return;
  }
  file.text = true;
  file.words = new TextDecoder().decode(f.bytes);
  if (c.owner && repo) file.editable = (await kunai.part('edit.js')).draftOf(f.bytes) !== null;
  if (drawn) {
    const [kind, html] = (await kunai.renderer()).view(name, whole ? c.d.lang || f.lang : f.lang, file.words);
    const div = el('div', { id: 'rendered', 'data-source': 'browser', 'data-lang': f.lang });
    div.innerHTML = trusted.createHTML(html); // sanitized by kunai-render, as on the server
    box.append(div);
    box.dataset.kind = kind;
  }
  file.lines = $$('.ln', box).length || file.words.split('\n').length - (file.words.endsWith('\n') ? 1 : 0);
  if (whole) offerText(file.words);
}

function offerText(text) {
  const pre = el('pre', { class: 'plain', id: 'verified-text', hidden: true }, text);
  $('#verified-steps').append(el('button', { type: 'button', class: 'under', id: 'show-verified', onclick: (ev) => {
    const checked = pre.hidden;
    if (!pre.isConnected) $('#content').append(pre);
    pre.hidden = !checked;
    $('#rendered').hidden = checked;
    ev.currentTarget.textContent = checked ? 'Show the page again' : 'Show the text that was checked';
  } }, 'Show the text that was checked'));
}

const noPreview = () => el('p', { class: 'none', id: 'binary' }, 'No preview for this file. It is stored and versioned like the rest: download it to open it.');

/// A file too large for a browser, as the server shows it at a link.
function byCommand(name, bytes) {
  const address = `${location.origin}${c.d.base}${c.path ? `/files/${encodePath(c.path)}` : ''}`;
  return el('div', { class: 'none', id: 'too-large' }, el('p', {}, `${size(bytes)}. This is too large for a browser. Fetch it in a terminal:`),
    el('code', { class: 'command', id: 'get-line' }, `kunai get ${quoted(address)} -o ${quoted(name)}`));
}

/// A picture from the bytes just checked. No element ever points at a URL
/// that serves a pin's bytes; an SVG in an <img> runs and loads nothing.
async function showPicture(f, type, box, file) {
  const url = URL.createObjectURL(new Blob([f.bytes], { type }));
  const img = el('img', { alt: f.name, id: 'picture' });
  const loaded = new Promise((resolve) => { img.onload = () => resolve(true); img.onerror = () => resolve(false); });
  img.src = url;
  const good = await loaded;
  URL.revokeObjectURL(url);
  if (!good) return false;
  const shown = el('div', { class: 'picture' }, img);
  if (type !== 'image/svg+xml' || /\swidth=/.test(new TextDecoder().decode(f.bytes.slice(0, 2048)))) file.dims = `${img.naturalWidth} × ${img.naturalHeight}`;
  if (type !== 'image/svg+xml') { box.replaceChildren(shown); return true; }
  // An SVG is a picture and a text: the source stays one press away.
  file.text = true;
  if (c.owner) file.editable = (await kunai.part('edit.js')).draftOf(f.bytes) !== null;
  file.words = new TextDecoder().decode(f.bytes);
  let text = $('#rendered', box);
  if (!text) {
    text = el('div', { id: 'rendered' });
    text.innerHTML = trusted.createHTML((await kunai.renderer()).view(f.name, f.lang, file.words)[1]); // sanitized by kunai-render
  }
  const seg = el('div', { class: 'seg view-as', role: 'group', 'aria-label': 'View' },
    el('button', { type: 'button', 'data-show': 'image', 'aria-pressed': 'true' }, 'Image'), el('button', { type: 'button', 'data-show': 'text', 'aria-pressed': 'false' }, 'Source'));
  box.replaceChildren(el('div', {}, seg, el('div', { class: 'as-image' }, shown), el('div', { class: 'as-text', hidden: true }, text)));
  return true;
}

/// Which version last changed each row: walk back through the versions
/// until every row's block is accounted for. A file keeps its block while it
/// does not change.
async function lastChanged() {
  const { entries, path, got, pin, still } = c;
  if (!entries?.length) return;
  const cells = new Map($$('#listing > li').map((li) => [li.dataset.name, $('.v', li)]));
  const open = new Map(entries.map((e) => [e.name, e.cid]));
  // Over the first parents: what came with a merge, changed there.
  let x = got.target;
  const settle = (names) => { for (const name of names) { cells.get(name).textContent = `v${x.v.n}`; open.delete(name); } };
  for (let i = 0; i < 20 && open.size; i++) {
    if (!x.v.prev) { settle([...open.keys()]); return; }
    let was;
    let prev;
    try {
      prev = await kunai.recordAt(pin, x.v.prev);
      const at = (await kunai.resolvePath(new kunai.K.Version(got.access, prev.cid, prev.bytes), path)).result;
      was = new Map(((at && at.entries) || []).map((e) => [e.name, e.cid]));
    } catch (e) {
      if (!prev || !/no such path/.test(e.message)) return; // removed, or under a key from before
      was = new Map();
    }
    try { still(); } catch (_) { return; }
    settle([...open].filter(([name, cid]) => was.get(name) !== cid).map(([name]) => name));
    x = prev;
  }
}

/// An older version of a text: what the newest has and this one had not
/// is drawn in its place, in grey, with the version it is in.
async function late() {
  const { got, still, latest } = c;
  const newest = await kunai.olderVersion(got.access, got.tip.cid);
  const { result: f } = await kunai.readPath(newest, '');
  const { title, lang } = newest.meta();
  if (!f.text) return;
  const [kind, html] = (await kunai.renderer()).view(title || '', lang || f.lang, new TextDecoder().decode(f.bytes));
  still();
  if (kind !== 'text') return;
  const other = el('div', {});
  other.innerHTML = trusted.createHTML(html); // sanitized by kunai-render
  if (other.firstElementChild?.classList.contains('doc')) mergeLate($('#rendered > .doc'), other.firstElementChild, got.tip.v.n || latest);
}

async function compareHere() {
  const box = el('section', { id: 'content', 'data-kind': 'folder' });
  $('#pin-title').hidden = false;
  $('#content').replaceWith(box);
  c.line = 'compare';
  const [a, b] = c.compare;
  rest({ icon: 'branch', text: 'What changed', acts: [{ id: 'compare-swap', label: 'Swap', run: () => { location.hash = compareHash(b, a); } }, { id: 'compare-done', label: 'Back to the files', main: true, run: () => { location.href = `/p/${c.pin}${hashOf(b.ref, c.names.default, '') || '#'}`; } }], slash: true });
  await comparePage({ box, pin: c.pin, access: c.got.access, names: c.names, sides: c.compare, tip: c.got.target, rowOf: c.rowOf });
}

// --- The line --------------------------------------------------------------------------------------------------

async function download() {
  const f = c.file;
  if (c.raw) { el('a', { href: c.raw, download: '' }).click(); return; }
  if (!f?.read) return;
  const words = resting().sub;
  update({ sub: 'Fetching…' });
  try { save(await f.read(), f.name); update({ sub: words }); } catch (e) { update({ sub: `Not downloaded: ${e.message}` }); }
}
/// For a file too large for a browser: what to type in a terminal instead.
const command = () => ($('#get-line') ? { id: 'copy-get', label: 'Copy command', run: async () => { const good = await copy($('#get-line').textContent); flash($('#copy-get'), good ? 'Copied' : 'Copy failed'); tell(good ? 'Copied' : 'Copy failed'); } } : null);
const downloadable = () => !!(c.raw || c.file?.read);

/// What the line shows of what is open.
export function restLine() {
  if (!c || root.dataset.editing) return;
  const { file, owner, path, n, repo } = c;
  c.line = 'rest';
  const bad = c.verdict.state === 'bad' ? { id: 'signed', label: 'Check failed', run: signaturePanel } : null;
  const share_ = { id: 'share-link', label: 'Share', main: true, run: share };
  const down = { id: 'download', label: 'Download', run: download };
  if (c.old) {
    rest({ name: 'old', icon: 'hist', text: `v${n}  ·  ${day(c.created)}${c.diff?.[n] ? `  ·  ${c.diff[n]}` : ''}`, acts: [bad, { id: 'newer', label: `Back to v${c.latest}`, main: true, href: c.newest, run: () => { history.pushState(null, '', c.newest); dispatchEvent(new PopStateEvent('popstate')); } }], slash: true });
    if (!repo && !c.diff?.[n]) countChange(n).catch(() => {});
    return;
  }
  if (path && c.kind !== 'dir') {
    const about = file ? [file.dims, file.lines && file.text && !file.dims ? count(file.lines, 'line') : null, file.size === null ? null : size(file.size)].filter(Boolean).join(' · ') : '';
    rest({ name: 'file', icon: fileIcon(path) === 'img' ? 'img' : 'doc', text: path, sub: about, slash: true, acts: [bad, command(), canEdit() ? { id: 'edit-file', label: 'Edit', run: edit } : null, downloadable() ? down : null] });
    return;
  }
  const preview = !repo && file && !file.text;
  if (path) {
    rest({ name: 'folder', icon: 'folder', text: path, sub: c.entries ? count(c.entries.length, 'item') : '', slash: true, acts: owner ? [bad, share_] : readerActs() });
    return;
  }
  const by = owner ? 'you' : `by ${c.author || short(c.pin)}`;
  rest({ name: owner ? 'own' : 'shared', icon: 'mk', text: c.name, sub: `v${n}  ·  ${by}`, slash: true,
    acts: owner ? [bad, repo ? { id: 'clone', label: 'Clone', run: clone } : null, command(), preview && downloadable() ? down : null, share_] : [command(), preview && downloadable() ? down : null, ...readerActs()] });
}

function readerActs() {
  const saved = book.savedAt(plainLink());
  return [{ id: 'signed', label: { checking: 'Checking…', ok: 'Signed', bad: 'Check failed' }[c.verdict.state], run: signaturePanel }, { id: 'save-link', label: saved ? 'Saved' : 'Save', main: true, name: saved ? `Saved as ${saved.name}` : null, run: keepLink }];
}

/// Lines were chosen by their numbers: the line copies them.
function linesLine() {
  c.line = 'lines';
  rest({ name: 'lines', icon: 'code', text: `Lines ${c.lines.label().replaceAll('L', '')}`, acts: [{ id: 'copy-code', label: 'Copy', main: true, run: copyLines }], esc: () => c.lines.clear(), escName: 'Choose no lines' });
}
async function copyLines() {
  const good = await copy(c.lines.text());
  update({ acts: [{ id: 'copy-code', label: good ? 'Copied' : 'Copy failed', main: true, run: copyLines }] });
  tell(good ? 'Copied' : 'Copy failed');
}

/// What was just pinned on another page, which came here.
let fresh = null;
try { fresh = JSON.parse(sessionStorage.getItem('kunai-pinned')); sessionStorage.removeItem('kunai-pinned'); } catch (_) { /* nothing was */ }

function pinned() {
  if (!fresh || !c.owner || fresh.pin !== c.pin || c.old) return;
  const p = fresh;
  fresh = null;
  c.line = 'pinned';
  if (p.path) {
    const words = `v${p.n} is pinned${c.names.branches.length > 1 ? ` on ${p.branch}` : ''}`;
    rest({ ...resting(), name: 'pinned', icon: 'check', text: words, sub: `v${p.was} is kept` });
    tell(words);
    return;
  }
  if (p.n > 1) {
    rest({ name: 'pinned', icon: 'check', text: `v${p.n} is pinned`, sub: `v${p.n - 1} is kept. Links you have shared show v${p.n} now`, acts: [{ id: 'share-link', label: 'Share', main: true, run: share }], slash: true });
    tell(`v${p.n} is pinned.`);
    return;
  }
  const words = `Pinned as ${c.name}. Only you can open it.`;
  rest({ name: 'pinned', icon: 'check', text: words, acts: [{ id: 'copy-share', label: 'Copy share link', main: true, run: quickLink }], slash: true });
  tell(words);
  kunai.ownership().then((o) => {
    if (c.line !== 'pinned') return;
    const until = p.unclaimed?.removed_after;
    const mine = o.state !== 'device';
    if (until && mine) {
      const b = el('button', { type: 'button', id: 'claim-pin', onclick: async () => { b.disabled = true; try { await kunai.claim(c.index); note('This pin is in your account on this instance. It stays.'); } catch (e) { note(`${e.message}.`); } } }, 'Add it to your account');
      note(`Kept until ${day(until)}, unless somebody opens it. `, b, ' to keep it.');
    } else if (!mine) {
      if (until) try { sessionStorage.setItem('kunai-keep', JSON.stringify([...JSON.parse(sessionStorage.getItem('kunai-keep') || '[]').filter((k) => k.index !== c.index), { index: c.index, name: c.name, until }])); } catch (_) { /* it is found from the page of the account */ }
      note(until ? `Kept until ${day(until)}. ` : 'Only this browser can edit it. ', el('a', { id: 'keep-it', href: '/me' }, 'Add a passkey to keep it.'));
    }
  }).catch((e) => console.warn(e));
}

/// The one main button after a first pin: a link that ends in 7 days, made
/// and copied at the press.
async function quickLink() {
  const again = (label = 'Copy share link', disabled = false) => update({ acts: [{ id: 'copy-share', label, main: true, disabled, run: quickLink }] });
  const found = c.version.findings('');
  if (found.length) { share(true); return; }
  again(undefined, true);
  try {
    const l = kunai.share(c.version, '', { expires: 7 * 86400 });
    const copied = copy(l.link);
    await l.made;
    const good = await copied;
    const words = `${good ? 'Link copied. ' : ''}It ends in 7 days.`;
    if (!good) {
      note(el('span', { id: 'share-link-text' }, l.link));
      rest({ ...resting(), text: words, acts: [{ id: 'copy-landed', label: 'Copy', main: true, run: async () => update({ text: (await copy(l.link)) ? `Link copied. ${words}` : 'Copy it from above the line.' }) }] });
    } else rest({ ...resting(), text: words, acts: [{ id: 'copy-landed', label: 'Copied', run: async () => { await copy(l.link); tell('Copied'); } }] });
    $('#line').dataset.link = l.short;
    tell(words);
  } catch (e) {
    again();
    update({ text: `No link was made: ${e.message}` });
  }
}

// --- Panels ---------------------------------------------------------------------------------------------------------

const share = (atOnce) => { if (c.version) sharePanel(c, atOnce === true).catch(console.error); };
const plainLink = () => `${location.origin}${c.d.link}`;
const keepLink = () => savePanel({ name: c.name, link: plainLink(), done: restLine });
const clone = () => clonePanel({ name: c.name, owner: c.owner, url: `${document.body.dataset.clone}${c.owner ? `/${c.pin}` : c.d.link}` });

export function signaturePanel() {
  const box = $('#verified');
  openPanel('signature', { label: 'Signature', body: box, focus: $('#panel'), state: { icon: c.verdict.state === 'bad' ? 'alert' : 'shield', text: c.verdict.words, sub: `v${c.n}  ·  ${short($('#fingerprint').textContent)}`, acts: [] } });
}

export function versionsPanel() {
  openPanel('versions', { label: 'Versions', body: $('#history'), focus: $('#history [aria-current]') || undefined, state: { icon: 'hist', text: 'Versions', sub: c.name, acts: [] } });
  countChanges().catch(console.warn);
}

function unpin() {
  const many = (c.got.state.h.last ?? c.got.state.v.n) > 1;
  const act = (id, label, main, run) => ({ id, label, main, run: async () => {
    update({ acts: [{ id, label: 'Unpinning…', main, disabled: true }] }, 'unpin');
    try { await run(); } catch (e) { $('#ask-problem').textContent = `Not done: ${e.message}`; update({ acts }, 'unpin'); }
  } });
  const acts = [many ? act('unpin-version', `Only v${c.n}`, false, async () => { await kunai.unpin(c.pin, c.cid); location.href = `/p/${c.pin}`; }) : null,
    act('unpin-pin', 'Unpin it', true, async () => { await kunai.unpin(c.pin); location.href = '/pins'; })].filter(Boolean);
  const copies = "Copies on other IPFS nodes are not in kunai's hands; they stay encrypted.";
  ask('unpin', { label: 'Unpin', text: `Unpin ${c.name}?`, icon: 'alert', acts,
    words: [many ? `Every share link of this pin stops working. Or take out only v${c.n}: its record stays in the history and its content is deleted here. ${copies}` : `Every share link of this pin stops working, and its content is deleted here. ${copies}`] });
}

async function favorite() {
  const on = !book.isFavorite(c.index);
  try { await star(c.index, on); tell(on ? 'In your favorites' : 'Out of your favorites'); update({ sub: on ? '★ In your favorites' : 'Out of your favorites' }); setTimeout(() => { if (c.line === 'rest') restLine(); }, 2500); } catch (e) { update({ sub: e.message }); }
}

function canEdit() {
  const { file, view, old, owner, path } = c;
  // Where the newest of a branch was removed, what is shown is not its tip.
  return owner && path && view?.at === c.cid && !old && !view.full.startsWith('refs/tags/') && file?.editable && c.verdict.state === 'ok';
}
async function edit() {
  const { editFile } = await kunai.part('edit.js');
  await editFile(c, { landed: (p) => { fresh = p; drawnHistory = null; }, done: restLine, go: (href) => c.reload(href).catch(console.error) });
}

function wire() {
  setVerbs(() => {
    if (!c?.got) return [];
    const { owner, repo, file, view } = c;
    const known = owner && !kunai.K.is_account_index(c.index) && book.row(c.pin);
    return [
      owner ? ['S', 'Share', share, 'verb-share'] : ['L', 'Copy link', async () => { const good = await copy(plainLink()); tell(good ? 'Copied' : 'Copy failed'); update({ sub: good ? 'Link copied' : 'Copy failed' }); }, 'copy-link'],
      ['V', 'Versions', versionsPanel, 'verb-versions'],
      repo && (owner || c.d.whole === 'true') ? ['C', 'Clone', clone, 'verb-clone'] : null,
      ['T', 'Check signature', signaturePanel, 'verb-signature'],
      repo && owner && view ? ['B', 'Compare', () => { location.hash = compareWith(c); }, 'compare-link'] : null,
      owner && !repo ? ['E', 'New version', () => { location.href = `/#new-version=${c.pin}`; }, 'new-version-link'] : null,
      known ? ['F', book.isFavorite(c.index) ? 'Not a favorite' : 'Favorite', favorite, 'star'] : null,
      downloadable() ? ['D', 'Download', download, 'raw-link'] : null,
      file?.words !== undefined && c.lines ? ['Y', 'Copy the code', async () => { const good = await copy(file.words); tell(good ? 'Copied' : 'Copy failed'); update({ sub: good ? 'Copied' : 'Copy failed' }); }, 'copy-all'] : null,
      owner ? ['X', 'Unpin', unpin, 'unpin'] : null,
    ].filter(Boolean);
  });
}

// --- What each version changed ---------------------------------------------------------------------------------------------

const texts = new Map();
async function textOf(cid) {
  if (!texts.has(cid)) {
    const { result: f } = await kunai.readPath(await kunai.olderVersion(c.got.access, cid), '');
    if (!f.text) throw new Error('not text');
    texts.set(cid, new TextDecoder().decode(f.bytes));
  }
  return texts.get(cid);
}

/// The lines that version `n` added and removed, for its row and the line.
async function countChange(n) {
  if (c.repo || !c.got || !c.file?.text) return;
  const rows = $$('#history li');
  const li = rows.find((x) => Number(x.dataset.n) === n);
  const prev = rows.find((x) => Number(x.dataset.n) === n - 1 && $('a', x));
  if (!li || !$('.diff', li) || $('.diff', li).textContent || (n > 1 && !prev)) return;
  const words = plusMinus(kunai.K.line_diff(n > 1 ? await textOf(prev.dataset.cid) : '', await textOf(li.dataset.cid))) || '+0';
  $('.diff', li).textContent = words;
  if (c.old && c.n === n) { (c.diff ||= {})[n] = words; if (c.line === 'rest') restLine(); }
}

async function countChanges() {
  for (const li of $$('#history li').filter((x) => $('a', x)).slice(0, 10)) {
    try { await countChange(Number(li.dataset.n)); } catch (e) { console.warn(e); } // its content is gone; the others still count
  }
}

/// Put what a page found about an own pin in the list, when the list says
/// something else.
async function learn(got) {
  const { index, names, pin } = c;
  const kind = got.target.v.tree ? 'folder' : $('#content').dataset.kind;
  if (kunai.K.is_account_index(index)) return;
  const { title } = got.version.meta();
  const { v } = got.state;
  const { result } = await kunai.resolvePath(got.version, '');
  const now = { name: title || '', kind, size: result.entry.size, n: v.n, branches: names ? names.branches.length : 0, tags: names ? names.tags.length : 0 };
  await book.open();
  let was = book.row(pin);
  if (!was) { await book.all(); was = book.row(pin); }
  if (was && Object.entries(now).every(([k, x]) => was[k] === x || (k === 'name' && x.startsWith(was[k]) && was[k]))) return;
  await book.change({ op: 'put', row: { i: index, ...now, created: v.n === 1 ? v.created : 0, updated: was && was.n === v.n ? Math.max(was.updated + 1, v.created) : v.created } });
}
