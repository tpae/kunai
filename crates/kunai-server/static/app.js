// Page controllers. Pages are server-rendered; this adds behaviour.
import * as kunai from './kunai.js';

const $ = (s) => document.querySelector(s);
const el = (tag, attrs = {}, ...kids) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === null || v === undefined || v === false) continue;
    if (k === 'class') e.className = v; else if (k.startsWith('on')) e.addEventListener(k.slice(2), v); else e.setAttribute(k, v);
  }
  for (const k of kids) if (k !== null && k !== undefined && k !== false) e.append(k);
  return e;
};
export { $, el };

// A rolled-back head is accepted only when the reader says so.
kunai.setRollbackHandler((question) => confirm(question));

async function copy(text) {
  try { await navigator.clipboard.writeText(text); return true; } catch (_) { return false; }
}

/// The link key of the current page: `#k=` (browser only) or `?k=` (sent to
/// the server). Returned with where it came from, so links can carry it the
/// same way.
function pageKey() {
  const frag = new URLSearchParams(location.hash.slice(1)).get('k');
  if (frag) return { key: frag, via: 'fragment' };
  const q = new URLSearchParams(location.search).get('k');
  if (q) return { key: q, via: 'query' };
  return null;
}

function withKey(href, pk) {
  if (!pk) return href;
  const u = new URL(href, location.origin);
  if (pk.via === 'query') u.searchParams.set('k', pk.key); else u.hash = `k=${pk.key}`;
  return u.pathname + u.search + u.hash;
}

/// Offered once, on the second pin or the first new version, while the key
/// is on this device only. Dismissed or not, it is not shown again: /me
/// always has the button.
async function maybePasskeyPrompt(container, reason) {
  if (!kunai.passkeySupported()) return;
  const o = await kunai.ownership();
  if (o.state !== 'device') return;
  if (!(reason === 'version' || o.pins.length >= 2)) return;
  if (await kunai.kvGet('passkey-prompt-shown')) return;
  await kunai.kvSet('passkey-prompt-shown', true);
  const box = el('div', { class: 'panel', id: 'passkey-prompt' },
    el('p', {}, 'Your key is on this device only. If this browser\'s storage is cleared, you can no longer update or remove your pins. A passkey keeps an encrypted copy that only you can open.'));
  const status = el('p', { role: 'status' });
  box.append(el('div', { class: 'row' },
    el('button', { type: 'button', id: 'passkey-prompt-create', onclick: async () => {
      try { await kunai.passkeyCreate(); status.className = 'ok'; status.textContent = 'Your key is now protected by a passkey.'; } catch (e) { status.className = 'bad'; status.textContent = e.message; }
    } }, 'Protect with a passkey'),
    el('button', { type: 'button', id: 'passkey-prompt-dismiss', onclick: () => box.remove() }, 'Not now')), status);
  container.append(box);
}

// --- Editor ---------------------------------------------------------------------------

async function editorPage() {
  await kunai.ready;
  const K = kunai.K;
  const lang = $('#lang');
  for (const l of K.langs()) lang.append(el('option', { value: l }, l));
  lang.value = 'text';
  let langTouched = false;
  lang.addEventListener('change', () => { langTouched = true; });

  // CodeMirror if it loads; the plain textarea otherwise.
  const area = $('#text');
  let ed = { getText: () => area.value, setText: (t) => { area.value = t; }, focus: () => area.focus() };
  const guess = () => { if (!langTouched) lang.value = K.guess_lang(ed.getText()); };
  let onEdit = () => {};
  try {
    const { mount } = await import('./editor.js');
    ed = mount($('#editor-mount'), { hint: area.placeholder, onChange: () => { guess(); onEdit(); }, onPaste: guess });
    area.hidden = true;
  } catch (e) {
    console.warn('editor did not load, using a plain textarea', e);
    area.addEventListener('input', () => { guess(); onEdit(); });
    area.addEventListener('paste', () => setTimeout(guess, 0));
  }
  ed.focus();

  // "New version" mode: /#new-version=<pin>. Only the owner's key can do it.
  // Following such a link from the editor changes only the fragment, which
  // does not reload the page, so reload when the mode changes.
  const target = new URLSearchParams(location.hash.slice(1)).get('new-version');
  window.addEventListener('hashchange', () => {
    if (new URLSearchParams(location.hash.slice(1)).get('new-version') !== target) location.reload();
  });
  let base = null; // { pin, n, text } of the version being replaced
  if (target) {
    const banner = $('#new-version');
    banner.hidden = false;
    try {
      if ((await kunai.ownedIndex(target)) === null) throw new Error('This pin was not made with the key on this device.');
      const s = await kunai.fetchState(target);
      const o = await kunai.openOwn(target);
      base = { pin: target, n: s.v.n, text: o.text, private: s.h.private };
      ed.setText(o.text);
      $('#title').value = o.meta.title || '';
      lang.value = o.meta.lang; langTouched = true;
      $('#public').checked = !s.h.private;
      $('#public').disabled = true;
      $('#publish').textContent = 'Review changes';
      banner.replaceChildren(el('p', {}, el('strong', {}, `New version of ${o.meta.title || 'your pin'}. `),
        `This becomes version ${s.v.n + 1}. Version ${s.v.n} and earlier stay readable at their own links.`));
    } catch (e) {
      banner.replaceChildren(el('p', { class: 'bad' }, `Cannot make a new version: ${e.message}`));
      $('#publish').disabled = true;
    }
  }
  // Editing after a review asks for a new review.
  let reviewed = null;
  onEdit = () => {
    if (base && reviewed !== null && ed.getText() !== reviewed) {
      reviewed = null;
      $('#diff').hidden = true;
      $('#publish').textContent = 'Review changes';
    }
  };

  $('#publish-form').addEventListener('submit', async (ev) => {
    ev.preventDefault();
    const body = ed.getText();
    if (!body.trim()) return;
    const isPublic = $('#public').checked;
    // A new version is scanned at "Review changes"; publishing the reviewed
    // text does not ask again.
    if (isPublic && !(base && reviewed === body)) {
      const hits = K.scan_secrets(body);
      const w = $('#warnings');
      w.hidden = !hits.length;
      if (hits.length) {
        w.replaceChildren(el('p', {}, 'This public pin looks like it contains a secret:'),
          el('ul', {}, ...hits.map((h) => el('li', {}, `line ${h.line}: ${h.kind}`))));
        if (!confirm('This public pin looks like it contains a secret. Public pins are permanent and readable by anyone. Publish anyway?')) return;
      }
    }
    if (base && reviewed === null) {
      if (body === base.text) { showDiff([], 'No changes to publish.'); return; }
      showDiff(K.line_diff(base.text, body));
      reviewed = body;
      $('#publish').textContent = `Publish version ${base.n + 1}`;
      return;
    }
    $('#publish').disabled = true;
    try {
      if (base) {
        const onRetry = (n) => showStatus(`Not live yet: retrying (attempt ${n + 1})…`, 'unpublished');
        showStatus('Uploading…', 'uploading');
        const p = await kunai.publishVersion(base.pin, body, lang.value, $('#title').value, { onRetry });
        await showSealed(p, 'live');
        await maybePasskeyPrompt($('#sealed'), 'version');
      } else {
        await publishFresh(body, isPublic);
      }
    } catch (e) {
      showStatus(`Not published: ${e.message}`, 'failed');
    } finally {
      $('#publish').disabled = false;
    }
  });

  async function publishFresh(body, isPublic) {
    let prepared = null;
    const onPrepared = (p) => { prepared = p; showSealed(p, 'uploading'); copy(p.links.share); };
    const onRetry = (n) => { if (prepared) showSealed(prepared, 'unpublished', `retrying (attempt ${n + 1})`); };
    try {
      const p = await kunai.publishNew(body, lang.value, $('#title').value, !isPublic, { onPrepared, onRetry });
      await showSealed(p, 'live');
      await maybePasskeyPrompt($('#sealed'), 'pin');
    } catch (e) {
      if (!e.prepared) throw e;
      // The link is already out; offer to retry exactly this pin.
      const p = e.prepared;
      showSealed(p, 'failed', e.message);
      $('#sealed').append(el('button', { type: 'button', id: 'retry', onclick: async (ev) => {
        ev.target.disabled = true;
        try {
          await kunai.retryNew(p, { onRetry });
          await showSealed(p, 'live');
          await maybePasskeyPrompt($('#sealed'), 'pin');
        } catch (e2) { showSealed(p, 'failed', e2.message); $('#sealed').append(ev.target); ev.target.disabled = false; }
      } }, 'Retry upload'));
    }
  }

  function showDiff(lines, note) {
    const d = $('#diff');
    d.hidden = false;
    if (note) { d.replaceChildren(el('p', {}, note)); return; }
    const added = lines.filter((l) => l.op === '+').length;
    const removed = lines.filter((l) => l.op === '-').length;
    d.replaceChildren(el('p', {}, `Changes from version ${base.n}: ${added} line(s) added, ${removed} removed. Review, then publish.`),
      el('div', { class: 'diff' }, ...lines.map((l) => el('div', { class: l.op === '+' ? 'add' : l.op === '-' ? 'del' : '' }, `${l.op} ${l.text}`))));
  }

  function showStatus(msg, status) {
    const s = $('#sealed');
    s.hidden = false;
    s.replaceChildren(el('p', { id: 'publish-status', 'data-status': status, class: status === 'failed' ? 'bad' : '' }, msg));
  }

  async function showSealed(p, status, detail) {
    const s = $('#sealed');
    s.hidden = false;
    const link = p.links.share;
    const head = {
      uploading: ['Uploading… ', 'The link is copied, but it is not live until the server confirms.'],
      unpublished: ['Not live yet. ', `The upload failed; ${detail || 'retrying'}. The link will work once it succeeds.`],
      failed: ['Not published. ', `${detail || 'The upload failed'}. The link does not work yet.`],
      live: ['Sealed. ', `Version ${p.n}, ${new Date().toLocaleString()}, fingerprint ${K.fingerprint(p.version)}.`],
    }[status];
    s.replaceChildren(
      el('p', { class: status === 'live' ? '' : status === 'uploading' ? 'muted' : 'bad' }, el('strong', {}, head[0]), head[1]),
      el('p', { class: 'link', id: 'share-link', 'data-status': status }, link),
      el('div', { class: 'row' },
        el('button', { type: 'button', onclick: () => copy(link) }, 'Copy link'),
        status === 'live' ? el('a', { href: link, id: 'open-link' }, 'Open') : null),
      p.private ? el('p', { class: 'muted' }, 'Anyone with this link can read the pin. The key after ?k= reaches kunai when the link is opened; ',
        el('a', { href: p.links.browser }, 'the #k= link'), ' keeps it in the browser.') : null,
    );
  }
}

// --- Pin page --------------------------------------------------------------------------------

async function pinPage() {
  const art = $('#pin');
  if (!art) return;
  const d = art.dataset;
  const pin = d.pin;
  const pk = pageKey();
  for (const a of document.querySelectorAll('a.keep-key')) a.setAttribute('href', withKey(a.getAttribute('href'), pk));
  await kunai.ready;
  const K = kunai.K;

  const status = $('#verified-status');
  const panel = $('#verified');
  const steps = $('#verified-steps');
  const index = await kunai.ownedIndex(pin);
  let verified = null;
  try {
    verified = await kunai.verifyAndOpen(pin, d.version, pk ? pk.key : null);
    const t = verified.target;
    // What the server showed must be what was verified.
    if (t.cid !== d.version || t.v.content !== d.content || String(t.v.n) !== d.n) {
      throw new Error('the server described a different version than the one that verifies');
    }
    status.textContent = `Verified in your browser: signed by this pin's key, version ${t.v.n} of ${verified.state.v.n}`;
    status.className = 'ok';
    panel.dataset.state = 'verified';
    const list = el('ul', {}, ...verified.steps.map((x) => el('li', {}, x)));
    const walk = el('button', { type: 'button', id: 'verify-history', onclick: async () => {
      walk.disabled = true;
      const line = el('li', {}, 'Walking the history…');
      list.append(line);
      try {
        const n = await kunai.walkHistory(pin, verified.state, t, (k) => { line.textContent = `Walking the history… ${k} records so far`; });
        line.textContent = `${n} version records, each signed and linked to the one before; version ${t.v.n} is in this pin's history`;
        walk.remove();
      } catch (e) {
        line.textContent = `History check failed: ${e.message}`;
        status.textContent = `Verification failed: ${e.message}`;
        status.className = 'bad';
        panel.dataset.state = 'failed';
      }
    } }, 'Verify the full history');
    steps.replaceChildren(list, walk);
    if (d.repo === 'true') {
      // A private repository opens with the link's key or, for its owner, the key on this device.
      let key = pk ? pk.key : null;
      if (!key && d.private === 'true' && index !== null) { try { key = await kunai.currentKey(pin); } catch (e) { console.warn(e); } }
      if (d.private === 'true' && !key) list.append(el('li', {}, 'This repository is private: its #k= link opens it in this browser.'));
      else await repoView(verified, key, pk, d, list);
    }
    const latestN = verified.state.v.n;
    if (latestN > Number(d.n) && !$('#newer')) {
      art.insertBefore(el('p', { class: 'notice', id: 'newer' }, 'A newer version is available: ',
        el('a', { href: withKey(`/p/${pin}`, pk) }, `version ${latestN}`)), panel);
    }
  } catch (e) {
    status.textContent = `Verification failed: ${e.message}`;
    status.className = 'bad';
    panel.dataset.state = 'failed';
    panel.open = true;
  }

  // Content: show the verified bytes when the server could not render them
  // (private pin without ?k=). Public pins and ?k= pins were rendered by the
  // server from these same bytes; "Show verified text" displays the bytes
  // this browser checked, as plain text.
  const content = $('#content');
  let text = verified && verified.opened ? verified.opened : null;
  if (d.repo === 'true') text = null;
  if (!text && index !== null && d.private === 'true') {
    try { text = await kunai.openOwn(pin, d.version); } catch (e) { console.warn(e); }
  }
  if ($('#locked')) {
    if (text) {
      const r = await kunai.renderer();
      const div = el('div', { class: 'rendered', id: 'rendered', 'data-source': 'browser' });
      div.innerHTML = r.render(text.text, text.meta.lang); // sanitized by kunai-render (ammonia)
      content.replaceChildren(div);
      if (text.meta.title) { $('#pin-title').textContent = text.meta.title; document.title = `${text.meta.title} · kunai`; }
    } else if (pk) {
      content.replaceChildren(el('p', { class: 'bad', id: 'locked' }, 'This link\'s key does not open this pin. It may have been replaced by its author.'));
    }
  } else if (text) {
    const pre = el('pre', { class: 'plain', id: 'verified-text', hidden: true }, text.text);
    content.append(pre);
    steps.append(el('button', { type: 'button', id: 'show-verified', onclick: (ev) => {
      const r = $('#rendered');
      const showing = !pre.hidden;
      pre.hidden = showing; r.hidden = !showing;
      ev.target.textContent = showing ? 'Show the verified text' : 'Show the rendered page';
    } }, 'Show the verified text'));
  }

  // Owner actions.
  if (index !== null) {
    const own = $('#owner-actions');
    own.replaceChildren(
      d.repo === 'true' ? null : el('a', { href: `/#new-version=${pin}`, id: 'new-version-link' }, 'New version'),
      el('button', { type: 'button', id: 'unpin-version', onclick: async () => {
        if (!confirm(`Remove version ${d.n}? Its record stays in the history; its text is deleted from this instance.`)) return;
        // This page's URL is gone now; show the pin's latest version.
        try { await kunai.unpin(pin, d.version); location.href = withKey(`/p/${pin}`, pk); } catch (e) { alert(e.message); }
      } }, 'Remove this version'),
      el('button', { type: 'button', id: 'unpin-pin', onclick: async () => {
        if (!confirm('Remove the whole pin? Every link to it stops working on this instance.')) return;
        try { await kunai.unpin(pin); location.href = '/me'; } catch (e) { alert(e.message); }
      } }, 'Remove pin'));
    if (d.private === 'true') {
      own.append(el('button', { type: 'button', id: 'rotate', onclick: async (ev) => {
        if (!confirm(REPLACE_WARNING)) return;
        ev.target.disabled = true;
        try {
          const r = await kunai.revoke(pin);
          showShareLinks(pin, r.link_key, 'replaced');
        } catch (e) { alert(e.message); }
        ev.target.disabled = false;
      } }, 'Replace share link'));
      try { showShareLinks(pin, await kunai.currentKey(pin), 'current'); } catch (e) { console.warn(e); }
    }
  }

  // The owner's current links for this private pin. Built from the head
  // record on this device, so they are right even after a replace elsewhere.
  function showShareLinks(pin, key, state) {
    const l = kunai.linksFor(pin, d.version, key);
    const numbered = `${location.origin}/p/${pin}/v/${d.n}#k=${key}`;
    const row = (label, id, url) => el('li', {}, `${label}: `, el('span', { class: 'link', id }, url), ' ',
      el('button', { type: 'button', onclick: () => copy(url) }, 'Copy'));
    const box = el('section', { id: 'share-links', 'data-state': state },
      state === 'replaced'
        ? el('p', { class: 'ok' }, el('strong', {}, 'Share link replaced. '), 'Old links no longer open this pin. Send these instead.')
        : el('p', {}, 'Share links for this pin (only you see these):'),
      el('ul', {},
        row('Share link', 'share-latest', l.share),
        row('Browser-only link (the key never reaches kunai)', 'share-browser', l.browser),
        row(`This version (${d.n}), permanently`, 'share-permanent', l.permanent),
        row(`Version ${d.n} of this pin`, 'share-numbered', numbered)));
    const old = $('#share-links');
    if (old) old.replaceWith(box); else $('#owner-actions').after(box);
  }
}

// --- Repositories ------------------------------------------------------------------------

const encodePath = (p) => p.split('/').filter(Boolean).map(encodeURIComponent).join('/');
const joinPath = (a, b) => (a ? `${a}/${b}` : b);

function humanSize(n) {
  const u = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let v = n; let i = 0;
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  return i === 0 ? `${n} B` : `${v.toFixed(1)} ${u[i]}`;
}

/// Verify the shown path of a repository version from its signed root,
/// check that the server's page shows what verifies, and, for a private
/// repository, show the directory or file itself: decrypted here, from the
/// link's #k= key, which never reaches the server.
async function repoView(verified, key, pk, d, list) {
  const repo = await kunai.openRepo(verified, key);
  const path = d.path || '';
  const { result: r, fetched } = await kunai.repoResolve(repo, path);
  if (r.root !== d.tree) throw new Error('the server described a different root tree than the signed version names');
  list.append(el('li', {}, `Root tree ${r.root.slice(0, 16)}… named by the signed version; its git tree ID ${r.root_git.slice(0, 12)}… `
    + (r.commit === 'checked' ? 'gives the signed commit, with the previous version as its parent' : 'gives the signed commit (the previous record is gone, so its parent is not checked)')));
  list.append(el('li', { id: 'verified-path-step' }, `Path /${r.path}: ${r.dirs} ${r.dirs === 1 ? 'directory' : 'directories'} checked from the root down, each against the git tree ID and size its parent names (${fetched} blocks fetched)`));
  const content = $('#content');
  const locked = $('#locked');
  if (r.entries) {
    if (locked) {
      content.replaceChildren(listing(r.entries, path, d, pk));
    } else {
      const shown = [...document.querySelectorAll('#listing tbody tr')].map((tr) => tr.dataset.name);
      const names = r.entries.map((e) => e.name);
      if (shown.join('\n') !== names.join('\n')) throw new Error('the server listed different entries than the verified directory');
      list.append(el('li', {}, `The listing shows the verified directory's ${names.length} entries`));
    }
    return;
  }
  const e = r.entry;
  if (e.kind === 'gitlink') return;
  if (!locked && e.size > (1 << 20)) {
    list.append(el('li', {}, `Entry ${e.name}: ${humanSize(e.size)}, ${e.cid.slice(0, 16)}…; \`kunai get\` checks the whole file`));
    return;
  }
  const status = el('p', { class: 'muted', id: 'file-progress' });
  if (locked) content.replaceChildren(status);
  const { result: f } = await kunai.repoRead(repo, path, (n, of) => { status.textContent = `Fetching and checking ${n} of ${of} blocks…`; });
  list.append(el('li', { id: 'verified-file-step' }, `File ${f.name}: ${humanSize(f.size)}, every block and its git blob ID checked`));
  if (!locked) return;
  if (e.kind === 'symlink') {
    content.replaceChildren(el('p', { id: 'symlink' }, 'Symbolic link to ', el('code', {}, new TextDecoder().decode(f.bytes))));
  } else if (f.text) {
    const rr = await kunai.renderer();
    const div = el('div', { class: 'rendered', id: 'rendered', 'data-source': 'browser', 'data-lang': f.lang });
    div.innerHTML = rr.render(new TextDecoder().decode(f.bytes), f.lang); // sanitized by kunai-render (ammonia)
    content.replaceChildren(div);
  } else {
    const url = URL.createObjectURL(new Blob([f.bytes], { type: 'application/octet-stream' }));
    content.replaceChildren(el('div', { id: 'binary' },
      el('p', {}, `Binary file, ${humanSize(f.size)}. It is not shown here.`),
      el('p', {}, el('a', { class: 'button', id: 'download', href: url, download: f.name }, 'Download'))));
  }
}

function listing(entries, path, d, pk) {
  if (!entries.length) return el('p', { class: 'muted' }, 'This directory is empty.');
  const href = (name) => withKey(`${d.base}/files/${encodePath(joinPath(path, name))}`, pk);
  return el('table', { id: 'listing', class: 'listing', 'data-source': 'browser' },
    el('thead', {}, el('tr', {}, el('th', {}, 'Name'), el('th', {}, 'Size'))),
    el('tbody', {}, ...entries.map((e) => el('tr', { 'data-kind': e.kind, 'data-name': e.name },
      el('td', {}, e.kind === 'gitlink' ? el('span', { class: 'gitlink' }, `${e.name} (submodule)`)
        : el('a', { href: href(e.name), class: e.kind === 'dir' ? 'dir' : null }, e.kind === 'dir' ? `${e.name}/` : e.kind === 'symlink' ? `${e.name} →` : e.name)),
      el('td', { class: 'size' }, e.kind === 'dir' || e.kind === 'gitlink' ? '' : humanSize(e.size))))));
}

const REPLACE_WARNING = 'Replace this pin\'s share link?\n\n'
  + 'Every link you have shared stops working, on every instance. You will get a new link to send.\n\n'
  + 'This cannot take back what was already read: anyone who opened the old link may have kept the text, '
  + 'and anyone who also saved this pin\'s old head record can still decrypt the versions published before now. '
  + 'Versions you publish after this are out of their reach.';

// --- Your pins ---------------------------------------------------------------------------

/// Bytes in the units the server's limits use.
function human(n) {
  const units = [[2 ** 30, 'GiB'], [2 ** 20, 'MiB'], [2 ** 10, 'KiB']];
  for (const [u, name] of units) if (n >= u) return `${Math.round((n / u) * 10) / 10} ${name}`;
  return `${n} bytes`;
}

/// The account's plan and usage on this instance (signed by the account key).
async function showPlan() {
  const box = $('#plan');
  try {
    const u = await kunai.accountUsage();
    const lim = (k, size) => (u.limits[k] == null ? 'no limit' : size ? human(u.limits[k]) : String(u.limits[k]));
    const rows = [
      ['Plan', u.plan],
      ['Linked pins', String(u.usage.pins ?? 0)],
      ['Stored', `${human(u.usage.bytes ?? 0)} of ${lim('live_bytes_per_account', true)}`],
      ['Per pin', lim('live_bytes_per_pin', true)],
      ['Per version', `${lim('files_per_version', false)} files, ${lim('bytes_per_version', true)}`],
      ['Largest file', lim('file_size', true)],
    ];
    const parts = [el('h2', {}, 'Plan and usage'), el('table', {}, ...rows.map(([k, v]) => el('tr', {}, el('th', {}, k), el('td', {}, v))))];
    if (u.read_only) parts.push(el('p', { class: 'warn' }, `Over ${u.over.join(', ')}: your linked pins take no new versions until they are under the limit. Reading, unpinning and revoking still work.`));
    parts.push(el('p', { class: 'muted small' }, 'Pins are linked to your account only when you choose to (kunai claim, or publish --account); unlinked pins use the instance\'s default plan.'));
    box.replaceChildren(...parts);
  } catch (e) {
    box.replaceChildren(el('p', { class: 'muted small' }, `Plan and usage unavailable: ${e.message}`));
  }
}

async function mePage() {
  await kunai.ready;
  const status = $('#key-status');
  const say = (msg, cls = '') => { status.className = cls; status.textContent = msg; };
  async function render() {
    const o = await kunai.ownership();
    const desc = {
      none: 'You have not published anything from this device yet.',
      device: 'Your key is saved on this device only. If this browser\'s storage is cleared, you can no longer update or remove your pins.',
      secured: 'Your key is protected by a passkey. You can restore it on another device with the same passkey.',
    }[o.state];
    $('#ownership').replaceChildren(el('p', {}, desc));
    if (o.state !== 'none') showPlan();
    $('#passkey-create').hidden = o.state === 'secured' || !kunai.passkeySupported();
    $('#passkey-restore').hidden = !kunai.passkeySupported();
    const list = $('#pins');
    if (!o.pins.length) { list.replaceChildren(); return; }
    list.replaceChildren(el('table', {}, el('tr', {}, el('th', {}, 'Pin'), el('th', {}, 'Visibility'), el('th', {}, '')),
      ...o.pins.map((p) => el('tr', { 'data-pin': p.pin },
        el('td', {}, el('a', { href: `/p/${p.pin}` }, p.title || p.pin.slice(0, 16) + '…')),
        el('td', {}, p.private ? 'private' : 'public'),
        el('td', {}, el('a', { href: `/#new-version=${p.pin}` }, 'New version'))))));
  }
  $('#passkey-create').addEventListener('click', async () => {
    try { await kunai.passkeyCreate(); say('Your key is now protected by a passkey.', 'ok'); } catch (e) { say(e.message, 'bad'); }
    render();
  });
  $('#passkey-restore').addEventListener('click', async () => {
    try { const r = await kunai.passkeyRestore(); say(`Key restored. Found ${r.pins} pin(s).`, 'ok'); } catch (e) { say(e.message, 'bad'); }
    render();
  });
  $('#seed-export').addEventListener('click', async () => {
    const t = await kunai.exportSeed();
    const a = el('a', { href: URL.createObjectURL(new Blob([t + '\n'], { type: 'text/plain' })), download: 'kunai-key.txt' });
    a.click();
    say('Key file downloaded. Keep it secret: it controls every pin you made.', 'warn');
    render();
  });
  $('#seed-import').addEventListener('change', async (ev) => {
    const f = ev.target.files[0];
    if (!f) return;
    try { const r = await kunai.importSeed(await f.text()); say(`Key imported. Found ${r.pins} pin(s).`, 'ok'); } catch (e) { say(e.message, 'bad'); }
    render();
  });
  render();
}

// --- Removed latest version ------------------------------------------------------------------

/// The link to the newest remaining version keeps a private pin's key.
async function removedPage() {
  const pk = pageKey();
  for (const a of document.querySelectorAll('a.keep-key')) a.setAttribute('href', withKey(a.getAttribute('href'), pk));
}

const pages = { editor: editorPage, me: mePage, pin: pinPage, removed: removedPage };
const run = pages[document.body.dataset.page];
if (run) run().catch((e) => console.error(e));
