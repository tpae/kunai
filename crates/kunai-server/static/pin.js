// A pin's page. The server renders public pins; this checks them against the
// raw signed blocks, opens private ones with the key after the #, and gives
// the owner the actions. The key is never put in a request.
import * as kunai from './kunai.js';
import { $, $$, el, icon, copy, flash, size, count, phone, save, fileIcon, KIND_ICON, wireView, wireLines } from './ui.js';
import { openSheet } from './shell.js';

const SHOW_MAX = 25 * 1024 * 1024;

/// The key in what somebody pasted: a whole link, `#k=…`, or the key alone.
function keyIn(text) {
  const t = text.trim();
  const m = t.match(/[#?&]k=([A-Za-z0-9_-]+)/) || t.match(/^#?(?:k=)?([A-Za-z0-9_-]+)$/);
  return m ? m[1] : null;
}

/// The page's key, from after the #. A link that came with ?k= has told
/// the server its key already; from here on it is kept after the #, so no
/// further request, and no link copied from the address bar, carries it.
function pageKey() {
  const u = new URL(location.href);
  const asked = u.searchParams.get('k');
  if (asked) {
    u.searchParams.delete('k');
    u.hash = `k=${asked}`;
    history.replaceState(null, '', u.pathname + u.search + u.hash);
    return asked;
  }
  return new URLSearchParams(location.hash.slice(1)).get('k');
}

function withKey(href, key) {
  if (!key) return href;
  const u = new URL(href, location.origin);
  u.hash = `k=${key}`;
  return u.pathname + u.search + u.hash;
}

/// Links that stay on this pin keep its key.
export function carryKey(key = pageKey()) {
  for (const a of $$('a.keep-key')) {
    if (!a.dataset.href) a.dataset.href = a.getAttribute('href') || '';
    if (a.dataset.href) a.setAttribute('href', withKey(a.dataset.href, key));
  }
  return key;
}

const encodePath = (p) => p.split('/').filter(Boolean).map(encodeURIComponent).join('/');
const join = (a, b) => (a ? `${a}/${b}` : b);

export async function pinPage() {
  const d = $('#pin').dataset;
  const pin = d.pin;
  const priv = d.private === 'true';
  const repo = d.repo === 'true';
  const locked = $('#locked');
  let key = carryKey();
  window.addEventListener('hashchange', () => { if (keyIn(location.hash) !== key) location.reload(); });

  await kunai.ready;
  const K = kunai.K;
  const index = await kunai.ownedIndex(pin);
  const mine = index !== null;
  const status = $$('.verify-words');
  const steps = $('#verified-steps');
  const panel = $('#verified');
  const list = el('ul', {});
  let verified = null;
  let download = null; // what Download hands over when the server cannot
  let ownKey = null; // the current link key, for the owner

  // --- Signed and unchanged -------------------------------------------------------

  const setVerdict = (state, words) => {
    for (const w of status) w.textContent = words;
    $('#verify-toggle').dataset.state = state;
    panel.dataset.state = state === 'bad' ? 'failed' : state === 'ok' ? 'verified' : 'checking';
    const m = $('.mby');
    m.dataset.state = state;
  };
  const failed = (e) => {
    console.warn(e);
    setVerdict('bad', 'Check failed');
    for (const l of $$('.ok-line', panel)) l.hidden = true;
    $('#verify-problem').hidden = false;
    $('#verify-problem').replaceChildren(icon('alert', 18), el('span', {}, `Do not trust what this page shows: ${e.message}`));
    showVerified(true);
  };
  const showVerified = (open) => {
    panel.hidden = !open;
    $('#verify-toggle').setAttribute('aria-expanded', String(open));
    if (open && phone()) $('#scroll').scrollTop = 0;
  };
  document.addEventListener('click', (ev) => {
    if (ev.target.closest('[data-do="verify"]')) showVerified(panel.hidden);
  });

  const step = (words, id) => {
    const li = el('li', { id }, words);
    list.append(li);
    return li;
  };

  setVerdict('checking', 'Checking…');
  try {
    if (!key && priv && mine) {
      try { ownKey = await kunai.currentKey(pin); } catch (e) { console.warn(e); }
    }
    verified = await kunai.verifyAndOpen(pin, d.version, key || ownKey);
    const t = verified.target;
    // What the server showed must be what was verified.
    if (t.cid !== d.version || t.v.content !== d.content || String(t.v.n) !== d.n) {
      throw new Error('the server described a different version than the one that verifies');
    }
    for (const s of verified.steps) step(s);
    const walk = el('button', { type: 'button', class: 'linkish', id: 'verify-history', onclick: () => walkAll(walk, t) }, 'Check the full history');
    steps.replaceChildren(list, walk);
    if (repo) await openFolder();
    else if (verified.opened) await openFile(verified.opened);
    if (!priv || verified.opened || repo) setVerdict('ok', 'Signed and unchanged');
  } catch (e) {
    if (e.key) badKey(); else failed(e);
  }
  if (locked && locked.dataset.state === 'opening') {
    if (verified && verified.wrongKey) badKey(); else askForKey();
  }
  newerVersion();

  async function walkAll(button, t) {
    button.disabled = true;
    const line = step('Walking the history…');
    try {
      const n = await kunai.walkHistory(pin, verified.state, t, (k) => { line.textContent = `Walking the history… ${k} records so far`; });
      line.textContent = `${n} version records, each signed and linked to the one before; version ${t.v.n} is in this pin's history`;
      button.remove();
    } catch (e) {
      line.textContent = `History check failed: ${e.message}`;
      failed(e);
    }
  }

  function newerVersion() {
    if (!verified || verified.state.v.n <= Number(d.n) || $('#newer')) return;
    const at = repo && d.path ? `/files/${encodePath(d.path)}` : '';
    const a = el('a', { class: 'back keep-key', id: 'newer', href: `/p/${pin}${at}` }, 'Back to latest');
    $('#version-label').after(a);
    $('#version-chip').classList.add('old');
    carryKey(key);
  }

  // --- The key --------------------------------------------------------------------

  function askForKey(problem) {
    $('#opening').hidden = true;
    locked.dataset.state = 'asked';
    $('#key-problem').textContent = problem || '';
    if (problem) $('#paste-key').focus();
  }

  /// The pin's records are in order but this key does not open them: either
  /// the owner made a new one, or it was never a key of this pin.
  function badKey() {
    const g = verified ? Number(verified.state.h.generation || 0) : 0;
    if (sessionStorage.getItem('kunai-typed') === pin || g === 0) {
      askForKey('That key does not open this pin. Check that you copied all of it.');
    } else {
      $('#opening').hidden = true;
      locked.hidden = true;
      $('#turned-off').hidden = false;
    }
    sessionStorage.removeItem('kunai-typed');
  }

  const form = $('#key-form');
  if (form) {
    form.addEventListener('submit', (ev) => {
      ev.preventDefault();
      const k = keyIn($('#paste-key').value);
      if (!k) { askForKey('Paste the full link, or the part after #k=.'); return; }
      sessionStorage.setItem('kunai-typed', pin);
      const u = new URL(location.href);
      u.hash = `k=${k}`;
      history.replaceState(null, '', u);
      location.reload();
    });
  }

  function reveal() {
    if (!locked) return;
    sessionStorage.removeItem('kunai-typed');
    $('#opening').hidden = true;
    locked.dataset.state = 'open';
    locked.remove();
    $('#turned-off').remove();
    $('#view').hidden = false;
  }

  function setTitle(name) {
    $('#pin-title').textContent = name;
    document.title = `${name} · kunai`;
    d.name = name;
  }

  function setKind(kind) {
    $('#content').dataset.kind = kind;
    $('#kind-icon').replaceChildren(icon(KIND_ICON[kind], 20));
  }

  // --- One file ---------------------------------------------------------------------

  async function openFile(opened) {
    const name = opened.meta.title || 'Untitled pin';
    if (locked) {
      const r = await kunai.renderer();
      const [kind, html] = r.view(name, opened.meta.lang, opened.text);
      const div = el('div', { id: 'rendered', 'data-source': 'browser' });
      div.innerHTML = html; // sanitized by kunai-render, as on the server
      $('#content').replaceChildren(div);
      setKind(kind);
      setTitle(name);
      reveal();
    } else {
      const pre = el('pre', { class: 'plain', id: 'verified-text', hidden: true }, opened.text);
      $('#content').append(pre);
      steps.append(el('button', { type: 'button', class: 'linkish', id: 'show-verified', onclick: (ev) => {
        const checked = pre.hidden;
        pre.hidden = !checked;
        $('#rendered').hidden = checked;
        ev.currentTarget.textContent = checked ? 'Show the page again' : 'Show the text that was checked';
      } }, 'Show the text that was checked'));
    }
    const bytes = new TextEncoder().encode(opened.text);
    $('#pin-size').textContent = size(bytes.length);
    if (priv) download = { name: opened.meta.title || 'pin.txt', bytes };
  }

  // --- A folder ---------------------------------------------------------------------

  async function openFolder() {
    const k = key || ownKey;
    if (priv && !k) return;
    const r = await kunai.openRepo(verified, k);
    if (priv) {
      try { setTitle(r.title() || 'Untitled folder'); } catch (_) { throw Object.assign(new Error('wrong key'), { key: true }); }
      $('#root-crumb').textContent = d.name;
      $('#clone-url')?.append(`#k=${k}`);
    }
    const path = d.path || '';
    const { result: at, fetched } = await kunai.repoResolve(r, path);
    if (at.root !== d.tree) throw new Error('the server described a different root tree than the signed version names');
    step(`Root tree ${at.root.slice(0, 16)}… named by the signed version; its git tree ID ${at.root_git.slice(0, 12)}… `
      + (at.commit === 'checked' ? 'gives the signed commit, with the previous version as its parent' : 'gives the signed commit (the previous record is gone, so its parent is not checked)'));
    step(`Path /${at.path}: ${count(at.dirs, 'directory', 'directories')} checked from the root down, each against the git tree ID and size its parent names (${count(fetched, 'block')} fetched)`, 'verified-path-step');
    if (priv) {
      const { result: root } = await kunai.repoResolve(r, '');
      $('#pin-size').textContent = size(root.entries.reduce((n, e) => n + e.size, 0));
    }
    if (at.entries) await showDirectory(r, at.entries, path);
    else await showEntry(r, at.entry, path);
    if (locked) reveal();
    lastChanged(at.entries, path, k).catch((e) => console.warn(e));
  }

  /// The order a directory is shown in, here and by the server
  /// (`folders_first`): folders, then everything else, each by name.
  function foldersFirst(entries) {
    return [...entries.filter((e) => e.kind === 'dir'), ...entries.filter((e) => e.kind !== 'dir')];
  }

  async function showDirectory(r, signed, path) {
    const entries = foldersFirst(signed);
    if (!priv) {
      const shown = $$('#listing > li').map((li) => `${li.dataset.name} ${li.dataset.cid}`);
      if (shown.join('\n') !== entries.map((e) => `${e.name} ${e.cid}`).join('\n')) throw new Error('the server listed different entries than the verified directory');
      step(`The listing shows the verified directory's ${count(entries.length, 'entry', 'entries')}`);
      return;
    }
    $('#at-path').replaceChildren(entries.length ? el('ul', { class: 'listing', id: 'listing', 'data-source': 'browser' }, ...entries.map((e) => row(e, path)))
      : el('p', { class: 'none' }, 'This folder is empty.'));
    const readme = entries.find((e) => (e.kind === 'file' || e.kind === 'exec') && K.is_readme(e.name) && e.size <= 1 << 20);
    if (!readme) return;
    const { result: f } = await kunai.repoRead(r, join(path, readme.name));
    if (!f.text) return;
    const div = el('div', { class: 'box', id: 'readme' }, el('p', { class: 'boxname' }, icon('doc', 16), readme.name));
    const body = el('div', {});
    body.innerHTML = (await kunai.renderer()).render(new TextDecoder().decode(f.bytes), f.lang); // sanitized by kunai-render
    div.append(...body.childNodes);
    $('#files').after(div);
  }

  function row(e, path) {
    const dir = e.kind === 'dir';
    const inner = [icon(dir ? 'folderf' : fileIcon(e.name), 18), el('span', { class: 'name' }, e.name),
      e.kind === 'symlink' ? el('span', { class: 'tag' }, 'link') : e.kind === 'gitlink' ? el('span', { class: 'tag' }, 'submodule') : null,
      el('span', { class: 'size' }, dir || e.kind === 'gitlink' ? '' : size(e.size)), el('span', { class: 'v' }), el('span', { class: 'go' }, icon('chev', 16))];
    return el('li', { 'data-kind': e.kind, 'data-name': e.name, 'data-cid': e.cid }, e.kind === 'gitlink' ? el('span', { class: 'row' }, ...inner)
      : el('a', { class: 'row', href: withKey(`${d.base}/files/${encodePath(join(path, e.name))}`, key) }, ...inner));
  }

  async function showEntry(r, e, path) {
    const at = $('#at-path');
    if (e.kind === 'gitlink') {
      if (priv) at.replaceChildren(el('p', { class: 'none' }, 'A submodule. Its content is not part of this pin.'));
      return;
    }
    const picture = fileIcon(e.name) === 'img';
    if (e.size > SHOW_MAX || (!priv && !picture && e.size > 1 << 20)) {
      step(`Entry ${e.name}: ${size(e.size)}, ${e.cid.slice(0, 16)}…; \`kunai get\` checks the whole file`);
      if (priv) at.replaceChildren(noPreview(e.name, e.size, () => readAll(r, path)));
      return;
    }
    const progress = el('p', { class: 'none', id: 'file-progress', role: 'status' }, 'Opening…');
    if (priv) at.replaceChildren(progress);
    const { result: f } = await kunai.repoRead(r, path, (n, of) => { progress.textContent = `Fetching and checking ${n} of ${count(of, 'block')}…`; });
    step(`File ${f.name}: ${size(f.size)}, every block and its git blob ID checked`, 'verified-file-step');
    if (priv) fileButton(f);
    if (e.kind === 'symlink') {
      if (priv) at.replaceChildren(el('p', { class: 'none', id: 'symlink' }, 'A symbolic link to ', el('code', {}, new TextDecoder().decode(f.bytes))));
      return;
    }
    const type = K.image_type(f.name, f.bytes);
    if (type) {
      const shown = await showPicture(f, type, at);
      if (shown) return;
    }
    if (!priv) return;
    if (!f.text) {
      at.replaceChildren(noPreview(f.name, f.size, async () => f.bytes));
      return;
    }
    const text = new TextDecoder().decode(f.bytes);
    const div = el('div', { id: 'rendered', 'data-source': 'browser', 'data-lang': f.lang });
    div.innerHTML = (await kunai.renderer()).view(f.name, f.lang, text)[1]; // sanitized by kunai-render
    at.replaceChildren(div);
    const n = $$('.ln', div).length;
    $('#file-meta').textContent = `${n ? `${count(n, 'line')} · ` : ''}${size(f.size)}`;
  }

  const readAll = async (r, path) => (await kunai.repoRead(r, path)).result.bytes;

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

  /// The button beside the path, for a file only this browser can open.
  function fileButton(f) {
    $('#file-meta').textContent = size(f.size);
    if ($('#download')) return;
    $('#file-meta').after(el('button', { type: 'button', class: 'ib', id: 'download', 'aria-label': 'Download this file', title: 'Download this file', onclick: () => save(f.bytes, f.name) }, icon('dwn', 18)));
  }

  /// A picture from the bytes just checked. No element ever points at a URL
  /// that serves a pin's bytes; an SVG in an <img> runs and loads nothing.
  async function showPicture(f, type, at) {
    const url = URL.createObjectURL(new Blob([f.bytes], { type }));
    const img = el('img', { alt: f.name, id: 'picture' });
    const loaded = new Promise((resolve) => { img.onload = () => resolve(true); img.onerror = () => resolve(false); });
    img.src = url;
    const good = await loaded;
    URL.revokeObjectURL(url);
    if (!good) return false;
    const box = el('div', { class: 'picture' }, img);
    const dims = type === 'image/svg+xml' && !/\swidth=/.test(new TextDecoder().decode(f.bytes.slice(0, 2048))) ? '' : `${img.naturalWidth} × ${img.naturalHeight} · `;
    $('#file-meta').textContent = `${dims}${size(f.size)}`;
    const source = $('#rendered', at);
    if (type !== 'image/svg+xml') { at.replaceChildren(box); return true; }
    // An SVG is a picture and a text: the source stays one press away.
    let text = source;
    if (!text) {
      text = el('div', { id: 'rendered' });
      text.innerHTML = (await kunai.renderer()).view(f.name, f.lang, new TextDecoder().decode(f.bytes))[1]; // sanitized by kunai-render
    }
    const seg = el('div', { class: 'seg view-as', role: 'group', 'aria-label': 'View' },
      el('button', { type: 'button', 'data-show': 'image', 'aria-pressed': 'true' }, 'Image'), el('button', { type: 'button', 'data-show': 'text', 'aria-pressed': 'false' }, 'Source'));
    at.replaceChildren(el('div', {}, seg, el('div', { class: 'as-image' }, box), el('div', { class: 'as-text', hidden: true }, text)));
    return true;
  }

  /// Which version last changed each row: walk back through the versions
  /// this page lists until every row's block is accounted for.
  async function lastChanged(entries, path, k) {
    if (!entries || !entries.length) return;
    const cells = new Map($$('#listing > li').map((li) => [li.dataset.name, $('.v', li)]));
    let open = new Map(entries.map((e) => [e.name, e.cid]));
    const older = $$('#history li').filter((li) => Number(li.dataset.n) < Number(d.n)).slice(0, 20);
    let n = Number(d.n);
    const settle = (names) => { for (const x of names) { cells.get(x).textContent = `v${n}`; open.delete(x); } };
    for (const li of older) {
      if (!open.size) return;
      if (Number(li.dataset.n) !== n - 1 || $('.gone', li)) return;
      let was;
      try {
        const cid = li.dataset.cid;
        const bytes = await kunai.getBlock(cid);
        const prev = new K.Repo(pin, k || undefined, verified.state.headCid, verified.state.head, cid, bytes);
        was = new Map(((await kunai.repoResolve(prev, path)).result.entries || []).map((e) => [e.name, e.cid]));
      } catch (e) {
        if (!/no such path/.test(e.message)) return;
        was = new Map();
      }
      settle([...open].filter(([name, cid]) => was.get(name) !== cid).map(([name]) => name));
      n--;
    }
    if (n === 1) settle([...open.keys()]);
  }

  // --- What a page of text can do -----------------------------------------------------

  wireView($('#content'));
  const lines = $('#rendered') ? wireLines($('#rendered'), () => labelCopy()) : null;
  const middle = $('.mnav [data-do="copy-link"]');
  const codePage = lines && (repo ? $('#files #rendered') : $('#content').dataset.kind === 'code');
  function labelCopy() {
    if (!codePage) return;
    $('.upto', middle).textContent = lines.label();
  }
  if (codePage) {
    middle.replaceChild(icon('copy', 22), $('svg', middle));
    middle.setAttribute('aria-label', 'Copy the code');
    labelCopy();
  }

  // --- The link -----------------------------------------------------------------------

  const linkKey = () => ownKey || key;
  const link = () => kunai.linksFor(pin, d.version, linkKey()).share;
  const entry = mine ? await kunai.localPin(pin) : null;
  let off = !!(entry && entry.off && verified && Number(verified.state.h.generation) === entry.off);
  if (mine && priv && !ownKey) { try { ownKey = await kunai.currentKey(pin); } catch (e) { console.warn(e); } }

  function showLink() {
    const k = linkKey();
    $('#link-b').textContent = priv && k && !off ? `#k=${k}` : '';
    $('#link-box').dataset.state = off ? 'off' : 'on';
    const note = $('#link-note');
    note.hidden = !off && !(priv && !k);
    note.textContent = off ? 'This link is turned off. Only you can open the pin. Make a new key to share it again.' : 'This link is missing its key.';
    $('#turn-off').hidden = off;
    for (const b of [$('#copy-link'), codePage ? null : middle]) if (b) b.disabled = off;
  }
  showLink();

  const doCopy = async (button) => {
    const good = await copy(link());
    const words = $('span', button);
    if (words && words.textContent !== '') flash(words, good ? 'Copied' : 'Copy failed');
    else { button.setAttribute('aria-label', good ? 'Copied' : 'Copy failed'); button.replaceChild(icon(good ? 'check' : 'x', 22), $('svg', button)); setTimeout(() => { button.setAttribute('aria-label', 'Copy link'); button.replaceChild(icon('link', 22), $('svg', button)); }, 1400); }
  };
  $('#copy-link').addEventListener('click', (ev) => doCopy(ev.currentTarget));
  middle.addEventListener('click', async () => {
    if (!codePage) { doCopy(middle); return; }
    flash($('.upto', middle), (await copy(lines.text())) ? 'Copied' : 'Copy failed');
  });
  const clone = $('#copy-clone');
  if (clone) {
    clone.addEventListener('click', async () => {
      const good = await copy($('#clone-line').textContent.trim());
      flash($('span', clone), good ? 'Copied' : 'Copy failed');
      const svg = $('svg', clone);
      const mark = icon(good ? 'check' : 'x', 18);
      svg.replaceWith(mark);
      setTimeout(() => mark.replaceWith(svg), 1400);
    });
  }

  if (download) {
    const old = $('#raw-link');
    old.replaceWith(el('button', { type: 'button', class: 'ib', id: 'raw-link', 'aria-label': 'Download', title: 'Download', onclick: () => save(download.bytes, download.name) }, icon('down', 18)));
  }

  // --- The owner ------------------------------------------------------------------------

  /// One question at a time, where the button was.
  function ask(where, words, buttons) {
    $('#ask')?.remove();
    const back = document.activeElement;
    const box = el('div', { class: 'confirm', id: 'ask', role: 'group', 'aria-label': 'Are you sure?' }, el('p', { role: 'alert' }, words));
    const close = () => { box.remove(); if (back) back.focus(); };
    const problem = el('p', { class: 'strong', role: 'alert' });
    box.append(el('div', { class: 'two' }, ...buttons.map(([label, id, run]) => el('button', { type: 'button', id, class: 'sure', onclick: async (ev) => {
      const b = ev.currentTarget;
      b.disabled = true;
      try { await run(); close(); } catch (e) { problem.textContent = `Not done: ${e.message}`; b.disabled = false; }
    } }, label)), el('button', { type: 'button', onclick: close }, 'Cancel')), problem);
    where.after(box);
    $('button', box).focus();
  }

  if (mine) {
    $('#author').textContent = 'You';
    if (!repo) $('#new-version-link').hidden = false;
    const unpin = $('#unpin');
    unpin.hidden = false;
    unpin.addEventListener('click', () => {
      const all = ['Unpin it', 'unpin-pin', async () => { await kunai.unpin(pin); location.href = '/pins'; }];
      const many = verified && verified.state.v.n > 1;
      const one = [`Only v${d.n}`, 'unpin-version', async () => { await kunai.unpin(pin, d.version); location.href = withKey(`/p/${pin}`, key); }];
      ask(unpin, many
        ? `Every link to this pin stops working here. Or take out only v${d.n}: its record stays in the history and its content is deleted here. Copies on other IPFS nodes are not in kunai's hands.`
        : "Every link to this pin stops working here, and its content is deleted here. Copies on other IPFS nodes are not in kunai's hands.", many ? [all, one] : [all]);
    });
    if (priv) {
      const actions = $('#link-actions');
      actions.hidden = false;
      const renew = async (turn) => {
        const r = turn ? await kunai.turnOff(pin) : await kunai.revoke(pin);
        ownKey = r.link_key;
        off = turn;
        showLink();
        const note = $('#link-note');
        if (!turn) {
          note.hidden = false;
          note.textContent = 'New link. The old one no longer opens this pin.';
        }
        // The page's own key, if it had one, is spent.
        if (key) {
          key = off ? null : ownKey;
          history.replaceState(null, '', location.pathname + location.search + (key ? `#k=${key}` : ''));
          carryKey(key);
        }
      };
      const kept = 'Whoever opened it before may have kept what they read, and a saved copy of the old head record still opens the versions pinned before now.';
      $('#new-key').addEventListener('click', () => ask(actions, `Every link you have shared stops working, and you get a new one to send. ${kept}`, [['Make a new key', 'really-new-key', () => renew(false)]]));
      $('#turn-off').addEventListener('click', () => ask(actions, `Nobody but you can open this pin until you make a new key. ${kept}`, [['Turn off', 'really-turn-off', () => renew(true)]]));
    }
  }

  // --- The phone's "More" -------------------------------------------------------------------

  const more = el('section', { class: 'sheet-only' });
  if (mine && !repo) more.append(el('a', { href: `/#new-version=${pin}` }, icon('pen', 20), 'New version'));
  const raw = $('#raw-link');
  if (raw && !raw.hidden) more.append(el('button', { type: 'button', onclick: () => raw.click() }, icon('down', 20), 'Download'));
  if (codePage) more.append(el('button', { type: 'button', id: 'sheet-copy-link', onclick: async (ev) => { flash(ev.currentTarget.lastChild, (await copy(link())) ? 'Copied' : 'Copy failed'); } }, icon('link', 20), el('span', {}, 'Copy link')));
  more.append(el('button', { type: 'button', onclick: () => { openSheet(null); showVerified(true); } }, icon('shield', 20), 'Signature'));
  $('#link-panel').before(more);

  // --- What each version changed ---------------------------------------------------------------

  let counted = false;
  async function countChanges() {
    if (counted || repo || !verified || (priv && !linkKey() && !mine)) return;
    counted = true;
    const rows = $$('#history li').filter((li) => !$('.gone', li)).slice(0, 11);
    const texts = new Map();
    const textOf = async (li) => {
      if (!texts.has(li)) texts.set(li, (await kunai.openVersion(verified.state, li.dataset.cid, linkKey(), index)).text);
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
        $('.diff', rows[i]).textContent = [added || !gone ? `+${added}` : '', gone ? `−${gone}` : ''].filter(Boolean).join(' ');
      } catch (e) {
        console.warn(e); // its content is gone; the others still count
      }
    }
  }
  document.addEventListener('details-open', () => countChanges());
  if (document.documentElement.dataset.rail) countChanges();

  // The list of pins learns what this page found out about an own pin.
  if (mine && verified && Number(d.n) === verified.state.v.n && d.name && (!priv || download || repo)) {
    const kind = repo ? 'folder' : $('#content').dataset.kind;
    const v = verified.state.v;
    if (!entry || entry.n !== v.n || entry.kind !== kind || !entry.title) {
      await kunai.rememberPin({ pin, index, private: priv, title: /^Untitled (pin|folder)$/.test(d.name) ? null : d.name, kind, n: v.n, updated: v.created });
      document.dispatchEvent(new Event('pins-changed'));
    }
  }
}
