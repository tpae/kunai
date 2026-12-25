// A new pin, a new version of one, and the moment after. Keys, sealing and
// signing happen in this browser; the server gets sealed blocks.
import * as kunai from './kunai.js';
import { $, $$, el, icon, copy, size, human, count, day, limits, planName, wireView, secretsIn, KIND_ICON, trusted } from './ui.js';
import { addPasskey, saveKeyFile } from './account.js';

const EXT = {
  markdown: 'md', text: 'txt', rust: 'rs', python: 'py', javascript: 'js', typescript: 'ts', go: 'go', json: 'json', yaml: 'yaml', toml: 'toml',
  shell: 'sh', html: 'html', css: 'css', sql: 'sql', diff: 'diff', c: 'c', cpp: 'cpp', java: 'java', ruby: 'rb',
};
const TYPE = {
  markdown: 'Markdown', text: 'Text', javascript: 'JavaScript', typescript: 'TypeScript', json: 'JSON', yaml: 'YAML', toml: 'TOML',
  html: 'HTML', css: 'CSS', sql: 'SQL', cpp: 'C++',
};
const typeName = (lang) => TYPE[lang] || lang[0].toUpperCase() + lang.slice(1);

/// A single text holds one block.
const TEXT_MAX = 1024 * 1024 - 64;
const bytesOf = (text) => new TextEncoder().encode(text).length;

/// Files and folders the browser is asked about at once.
const READS = 64;

/// What was dropped: `name` for one folder, `folders` if there is any, and
/// `files(on)`, which finds every file with its path and calls `on` with how
/// many so far; it stops when `on` returns false. Call this while the drop is
/// being handled, before any wait (loading a module is one): the browser
/// empties the list right after.
function dropped(transfer) {
  const roots = [...transfer.items].map((i) => (i.webkitGetAsEntry ? i.webkitGetAsEntry() : null)).filter(Boolean);
  const plain = roots.length ? [] : [...transfer.files].map((file) => ({ path: file.name, file }));
  const folders = roots.filter((e) => e.isDirectory);
  let free = READS;
  const queue = [];
  const ask = async (f) => {
    if (free) free--; else await new Promise((go) => { queue.push(go); });
    try { return await new Promise(f); } finally { if (queue.length) queue.shift()(); else free++; }
  };
  return {
    name: folders.length === 1 && roots.length === 1 ? folders[0].name : null,
    folders: folders.length > 0,
    async files(on) {
      let n = 0;
      let stop = false;
      const walk = async (e, at) => {
        if (stop) return [];
        const path = at ? `${at}/${e.name}` : e.name;
        if (e.isFile) {
          const file = await ask((yes, no) => { e.file(yes, (why) => no(new Error(`${path}: ${why.message}`))); });
          n++;
          if (!stop && !on(n)) stop = true;
          return [{ path, file }];
        }
        const reader = e.createReader();
        const inside = [];
        while (!stop) {
          const some = await ask((yes, no) => { reader.readEntries(yes, no); });
          if (!some.length) break;
          for (const x of some) {
            const w = walk(x, path);
            w.catch(() => {}); // it is waited for below
            inside.push(w);
          }
        }
        return (await Promise.all(inside)).flat();
      };
      return plain.concat((await Promise.all(roots.map((e) => walk(e, '')))).flat());
    },
  };
}

export async function editorPage() {
  const text = $('#text');
  const name = $('#fname');
  const publish = $('#publish');
  const pane = $('#main');
  let named = false; // the person chose the name
  let base = null; // the version a new one replaces: { pin, n, text }
  let folder = null; // the folder chooser, while there is one
  let retry = null; // a pin whose upload failed
  let busy = false;
  let reading = false; // files on their way into the page
  let blocked = false; // whether nothing could be pinned before that
  const add = $('#add-files');
  let hits = [];
  let dismissed = '';
  let diff = []; // a new version against the one it replaces

  const target = new URLSearchParams(location.hash.slice(1)).get('new-version');
  window.addEventListener('hashchange', () => {
    if (new URLSearchParams(location.hash.slice(1)).get('new-version') !== target) location.reload();
  });
  document.addEventListener('new-pin', () => {
    if (target) { location.href = '/'; return; }
    if (!$('#landed').hidden) { location.reload(); return; }
    text.focus();
  });
  // Nothing leaves the page by the form itself, however early Enter comes.
  document.addEventListener('kunai-work', ({ detail: on }) => {
    // The account pin's work, after the pin has landed, holds nobody up.
    if (on && $('#landed').hidden) say('work', 'A moment of work first', 'This instance asks your device for a little computing before it takes a pin without an account.');
    else quiet('work');
  });

  $('#publish-form').addEventListener('submit', (ev) => ev.preventDefault());
  if (!target) text.focus();

  // --- Notes ---------------------------------------------------------------------------

  const note = $('#note');
  /// The strip above the buttons: what to know before pinning.
  function say(id, title, words, buttons = [], status) {
    note.hidden = false;
    note.dataset.note = id;
    note.replaceChildren(el('div', { class: 'alert', role: 'alert' }, icon('alert', 20),
      el('span', { class: 'said' }, el('strong', {}, title), ...[words].flat().map((w) => (typeof w === 'string' ? el('span', {}, w) : w))), ...buttons));
    if (status) note.dataset.status = status; else delete note.dataset.status;
  }
  const quiet = (id) => {
    if (id && note.dataset.note !== id) return;
    note.hidden = true;
    delete note.dataset.note;
    delete note.dataset.status;
    note.replaceChildren();
  };
  const button = (label, run, id) => el('button', { type: 'button', class: 'ghost strong', id, onclick: run }, label);
  const plans = () => el('a', { class: 'ghost strong', href: '/plans' }, 'See plans');

  // --- Dropped files -------------------------------------------------------------------

  // Files are taken anywhere on the pane, however early they come. Beside it
  // and when none can be taken the browser is told so: left alone, it would
  // open the file in place of the page, and the draft with it.
  const takes = (ev) => !target && !busy && !reading && $('#landed').hidden && pane.contains(ev.target);
  const hasFiles = (ev) => [...ev.dataTransfer.types].includes('Files');
  document.addEventListener('dragover', (ev) => {
    if (!hasFiles(ev)) return;
    ev.preventDefault();
    ev.dataTransfer.dropEffect = takes(ev) ? 'copy' : 'none';
    pane.classList.toggle('dropping', takes(ev));
  });
  document.addEventListener('dragleave', (ev) => { if (!pane.contains(ev.relatedTarget)) pane.classList.remove('dropping'); });
  document.addEventListener('drop', async (ev) => {
    pane.classList.remove('dropping');
    if (!hasFiles(ev)) return;
    ev.preventDefault();
    if (!takes(ev)) return;
    const d = dropped(ev.dataTransfer); // now: the list is empty after a wait
    await bring(d.name, d.folders, async (on) => {
      const list = await d.files(on);
      await kunai.ready;
      return list;
    });
  });

  /// Get files into the page, showing at once that it is at work and how far
  /// it is. `find(on)` gives the files and tells `on` how many so far. What
  /// was there before comes back if nothing comes of it.
  async function bring(name, folders, find) {
    const box = $('#folder');
    const was = { nodes: [...box.childNodes], hidden: box.hidden, text: text.hidden, preview: $('#preview').hidden };
    const words = el('span', {}, name ? `Reading ${name}…` : 'Reading your files…');
    const sofar = el('span', { class: 'sofar' });
    const panel = el('div', { class: 'reading', id: 'reading' }, el('span', { class: 'spin' }), el('p', { role: 'status' }, words), sofar,
      button('Cancel', () => { over = true; back(); if (!text.hidden) text.focus(); }, 'stop-reading'));
    let over = false;
    const back = () => {
      clearTimeout(soon);
      if (panel.isConnected) {
        box.replaceChildren(...was.nodes);
        box.hidden = was.hidden;
        text.hidden = was.text;
        $('#preview').hidden = was.preview;
      }
      setReading(false);
      kunai.ready.then(check); // what it had to say about the text
    };
    const show = () => {
      box.replaceChildren(panel);
      box.hidden = false;
      text.hidden = true;
      $('#preview').hidden = true;
    };
    setReading(true);
    quiet();
    // A few files are there before anybody could read this.
    const soon = setTimeout(show, folders ? 0 : 150);
    let drawn = 0;
    try {
      const list = await find((n) => {
        if (performance.now() - drawn > 100) { drawn = performance.now(); sofar.textContent = count(n, 'file'); }
        return !over;
      });
      if (over) return;
      if (!list.length) {
        back();
        await kunai.ready;
        say('unread', 'There is nothing to pin in there', 'The folder has no files in it.');
        return;
      }
      sofar.textContent = count(list.length, 'file');
      if (panel.isConnected) await new Promise((go) => { setTimeout(go, 0); });
      await take(list, () => over, back);
    } catch (e) {
      if (over) return;
      back();
      await kunai.ready;
      say('unread', 'That could not be read', `${(e.message || 'The browser could not open it').replace(/\.$/, '')}. Try "Add files" instead.`);
    } finally {
      clearTimeout(soon);
    }
  }
  /// Nothing is pinned, and nothing else brought in, while files are read.
  function setReading(on) {
    reading = on;
    $('#compose').setAttribute('aria-busy', String(on));
    add.disabled = on;
    for (const x of $$('#write-preview button')) x.disabled = on;
    if ($('#remove-folder')) $('#remove-folder').hidden = on;
    if (on) { blocked = publish.disabled; publish.disabled = true; } else publish.disabled = blocked;
  }
  await kunai.ready;
  const K = kunai.K;

  // --- Labels, what kind of thing this is -----------------------------------------------

  // Text too long to be pinned as text only needs a label: its start is enough.
  const sample = () => (text.value.length > TEXT_MAX ? text.value.slice(0, 1 << 16) : text.value);
  const lang = () => K.lang_for(name.value.trim(), sample());
  const pinLabel = () => (base ? `Pin v${base.n + 1}` : hits.length && dismissed !== text.value ? 'Pin anyway' : 'Pin it');
  function label(words) { $('span', publish).textContent = words; }

  function describe() {
    if (folder) return;
    if (!named && !base) {
      const g = text.value.trim() ? K.guess_lang(sample()) : 'markdown';
      name.value = `untitled.${EXT[g === 'text' ? 'markdown' : g] || 'txt'}`;
    }
    const l = lang();
    $('#type-label').textContent = typeName(l);
    $('#name-icon').replaceChildren(icon(KIND_ICON[K.kind_of(name.value.trim(), l)], 18));
  }

  /// `n` bytes of text are more than a text pin holds.
  function tooLong(n, content) {
    const file = limits().file_size;
    if (file && n > file) {
      say('limit', `This is over the ${planName().toLowerCase()} limit`, `This pin is ${size(n)} and the ${planName().toLowerCase()} plan holds ${human(file)} in one file. Remove something, or get more room.`, [plans()]);
    } else {
      say('limit', 'This is too long for one text', `It is ${size(n)}, and a text holds ${human(1 << 20)}. Pin it as a file instead, or remove something.`,
        base ? [] : [button('Pin it as a file', () => asFile(content), 'as-file')]);
    }
  }

  function check() {
    if (folder || busy || reading) return;
    const n = bytesOf(text.value);
    if (n > TEXT_MAX) {
      hits = [];
      tooLong(n, text.value);
      publish.disabled = true;
      label(pinLabel());
      return;
    }
    publish.disabled = false;
    quiet('limit');
    hits = K.scan_secrets(text.value);
    if (hits.length && dismissed !== text.value) {
      const first = hits[0];
      say('secret', hits.length === 1 ? `Line ${first.line} looks like a secret key` : `${hits.length} lines look like secret keys`,
        [`${hits.length === 1 ? `It looks like: ${first.kind}.` : `${hits.slice(0, 5).map((h) => `Line ${h.line}: ${h.kind}`).join('. ')}.`} Take it out before you pin: every version is kept until you unpin it, and whoever reads it may keep a copy.`],
        [button('Dismiss', () => { dismissed = text.value; quiet('secret'); label(pinLabel()); text.focus(); }, 'dismiss')]);
    } else quiet('secret');
    label(pinLabel());
    if (base) showDraftDiff();
  }

  let later = 0;
  function edited() {
    describe();
    if (retry) { retry = null; quiet('failed'); }
    clearTimeout(later);
    later = setTimeout(check, text.value.length > 200000 ? 600 : 150);
  }
  text.addEventListener('input', edited);
  // A browser stops for many seconds to lay out tens of megabytes of text,
  // so a paste that cannot be pinned as text never enters the editor.
  text.addEventListener('paste', (ev) => {
    const content = ev.clipboardData.getData('text/plain');
    if (content.length <= TEXT_MAX) return;
    ev.preventDefault();
    tooLong(bytesOf(content), content);
  });
  name.addEventListener('input', () => {
    named = name.value.trim() !== '';
    describe();
  });

  // --- Write and preview ------------------------------------------------------------------

  async function preview(on) {
    $('#write').setAttribute('aria-pressed', String(!on));
    $('#show-preview').setAttribute('aria-pressed', String(on));
    text.hidden = on;
    $('#preview').hidden = !on;
    if (!on) { text.focus(); return; }
    const box = $('#preview');
    const r = await kunai.renderer();
    box.innerHTML = trusted.createHTML(r.view(name.value.trim(), lang(), text.value)[1]); // sanitized by kunai-render
    wireView(box);
  }
  $('#write').addEventListener('click', () => preview(false));
  $('#show-preview').addEventListener('click', () => preview(true));

  // --- Files and folders ---------------------------------------------------------------------

  const menu = $('#add-menu');
  function openMenu(open, focus = true) {
    menu.hidden = !open;
    add.setAttribute('aria-expanded', String(open));
    if (focus) (open ? $('button', menu) : add).focus();
  }
  add.addEventListener('click', () => openMenu(menu.hidden));
  menu.addEventListener('keydown', (ev) => {
    const items = $$('button', menu);
    const i = items.indexOf(document.activeElement);
    if (ev.key === 'Escape') { ev.stopPropagation(); openMenu(false); }
    if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') { ev.preventDefault(); items[(i + (ev.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length].focus(); }
  });
  document.addEventListener('click', (ev) => { if (!menu.hidden && !ev.target.closest('#add-menu,#add-files')) openMenu(false, false); });
  $('#pick-files').addEventListener('click', () => { openMenu(false); $('#files').click(); });
  $('#pick-folder').addEventListener('click', () => { openMenu(false); $('#dir').click(); });
  const picked = async (input) => {
    const list = [...input.files].map((file) => ({ path: file.webkitRelativePath || file.name, file }));
    input.value = '';
    if (list.length) await bring(list[0].path.includes('/') ? list[0].path.split('/')[0] : null, list.length > 200, async () => list);
  };
  $('#files').addEventListener('change', (ev) => picked(ev.target));
  $('#dir').addEventListener('change', (ev) => picked(ev.target));

  /// What was picked or dropped: one short text goes into the editor, all
  /// else into the chooser. `stopped()` says whether it is still wanted,
  /// and `back()` puts the editor back as it was.
  async function take(list, stopped, back) {
    if (list.length === 1 && !list[0].path.includes('/') && list[0].file.size <= TEXT_MAX) {
      const bytes = new Uint8Array(await list[0].file.arrayBuffer());
      let t = null;
      try { t = bytes.includes(0) ? null : new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes); } catch (_) { /* not text */ }
      if (stopped()) return;
      if (t !== null) {
        back();
        if (folder) leaveFolder();
        text.value = t;
        name.value = list[0].path;
        named = true;
        edited();
        text.focus();
        return;
      }
    }
    await choose(list, stopped);
  }

  function asFile(content) {
    const n = name.value.trim() || 'untitled.txt';
    return choose([{ path: n, file: new File([content], n) }]);
  }

  async function choose(list, stopped = () => false) {
    const { chooser } = await kunai.part('folder.js');
    quiet();
    const made = await chooser(list, {
      say,
      quiet,
      button,
      plans,
      label,
      publish,
      landed,
      setBusy,
      leave: leaveFolder,
    });
    if (stopped()) return;
    folder = made;
    setReading(false);
    folder.draw();
    name.value = folder.name;
    $('#name-icon').replaceChildren(icon('folder', 18));
    $('#type-label').textContent = folder.type;
    $('label[for="fname"]').textContent = 'Name';
    for (const x of [text, $('#preview'), $('#write-preview'), add, $('#terminal-tip')]) x.hidden = true;
    if (!$('#remove-folder')) add.after(el('button', { type: 'button', class: 'ib', id: 'remove-folder', 'aria-label': 'Remove this folder', title: 'Remove this folder', onclick: leaveFolder }, icon('x', 18)));
    $('#folder').hidden = false;
    pane.classList.add('foldering');
  }

  function leaveFolder() {
    folder = null;
    $('#folder').hidden = true;
    $('#folder').replaceChildren();
    $('#remove-folder')?.remove();
    $('label[for="fname"]').textContent = 'File name';
    for (const x of [text, $('#write-preview'), add, $('#terminal-tip')]) x.hidden = false;
    pane.classList.remove('foldering');
    named = false;
    quiet();
    preview(false);
    describe();
    check();
  }

  // --- A new version ---------------------------------------------------------------------------

  function showDraftDiff() {
    diff = text.value === base.text ? [] : K.line_diff(base.text, text.value);
    const added = diff.filter((l) => l.op === '+').length;
    const gone = diff.filter((l) => l.op === '-').length;
    const b = $('#draft-diff');
    b.textContent = added || gone ? `+${added} −${gone}` : 'No changes yet';
    b.setAttribute('aria-label', added || gone ? `${added} added, ${gone} removed. Show the changes` : 'No changes yet');
    if (!$('#diff').hidden) drawDiff();
  }

  /// The changes with three lines around each, like every diff.
  function drawDiff() {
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
    $('#diff').replaceChildren(rows.length ? el('div', { class: 'diffs' }, ...rows.slice(0, 4000)) : el('p', { class: 'none' }, 'No changes yet.'));
  }
  $('#draft-diff').addEventListener('click', (ev) => {
    const d = $('#diff');
    d.hidden = !d.hidden;
    ev.currentTarget.setAttribute('aria-expanded', String(!d.hidden));
    if (!d.hidden) drawDiff();
  });

  // --- Pinning ------------------------------------------------------------------------------------

  function setBusy(on, words) {
    busy = on;
    for (const x of [text, name]) x.readOnly = on;
    if (!base) for (const x of [add]) x.disabled = on;
    if ($('#remove-folder')) $('#remove-folder').hidden = on;
    if (words) label(words);
  }

  const onRetry = (n) => say('failed', 'Not up yet', `The upload failed. Trying again (${n})…`, [], 'unpublished');

  $('#publish-form').addEventListener('submit', async (ev) => {
    ev.preventDefault();
    if (reading) return;
    if (folder) { await folder.submit(name.value.trim()); return; }
    if (busy || reading || publish.disabled) return;
    if (!text.value.trim()) { text.focus(); return; }
    // A secret found only now is shown before anything is sent.
    const warned = note.dataset.note === 'secret';
    clearTimeout(later);
    check();
    if (publish.disabled || (!warned && note.dataset.note === 'secret')) return;
    if (base && text.value === base.text && name.value.trim() === base.name) {
      say('same', 'Nothing has changed', `This is the same as v${base.n}.`);
      return;
    }
    setBusy(true, 'Pinning…');
    publish.disabled = true;
    try {
      const p = retry ? await kunai.retryNew(retry, { onRetry })
        : base ? await kunai.publishVersion(base.pin, text.value, lang(), name.value.trim(), { onRetry })
          : await kunai.publishNew(text.value, lang(), name.value.trim(), { onRetry });
      await landed(p);
    } catch (e) {
      retry = e.prepared || retry;
      say('failed', 'Not pinned', `${e.message}.`, [], 'failed');
      publish.disabled = false;
      setBusy(false, 'Try again');
    }
  });
  document.addEventListener('keydown', (ev) => {
    if (ev.key === 'Enter' && (ev.ctrlKey || ev.metaKey) && $('#landed').hidden) { ev.preventDefault(); $('#publish-form').requestSubmit(); }
  });
  $('#compose-close').addEventListener('click', () => {
    if (base) location.href = `/p/${base.pin}`;
    else if (!$('#landed').hidden || (document.referrer && new URL(document.referrer).origin !== location.origin) || history.length < 2) location.href = '/pins';
    else history.back();
  });

  // --- Just pinned ------------------------------------------------------------------------------------

  async function landed(p) {
    const o = await kunai.ownership();
    document.dispatchEvent(new Event('pins-changed'));
    quiet();
    const title = base ? `Pinned as v${p.n}. Links you have shared show it now.` : 'Pinned. Only you can open it.';
    const h = el('h1', { tabindex: '-1' }, title);
    const mark = icon('mk', 92);
    mark.classList.add('mark');
    $('#landed').replaceChildren(el('div', { class: 'landing', 'data-pin': p.pin, 'data-version': p.version }, mark, h,
      el('p', { class: 'landed-name' }, p.title || ''),
      shareIt(p),
      el('div', { class: 'then' }, el('a', { class: 'again', href: '/' }, icon('plus', 20), el('span', {}, 'New pin')),
        el('a', { id: 'open-pin', href: `/p/${p.pin}` }, el('span', {}, 'Open the pin'), icon('go', 16))),
      p.unclaimed ? stayIt(p) : null,
      o.state === 'device' ? keepIt() : null));
    $('#compose').hidden = true;
    $('#compose-versions').hidden = true;
    $('#landed').hidden = false;
    setBusy(false);
    h.focus();
  }

  /// The one main button. No link exists until it is pressed. The version is
  /// opened beforehand, so that the link is there, and copied, at the press.
  function shareIt(p) {
    let version = null;
    let anyway = false;
    const opening = kunai.ownerAccess(p.index).then((a) => kunai.openVersion(a, p.version)).then((x) => { version = x.version; });
    opening.catch(() => {}); // said at the press
    const words = el('span', {}, 'Copy share link');
    const b = el('button', { type: 'button', class: 'big', id: 'copy-share' }, icon('link', 20), words);
    const under = el('p', { class: 'small', id: 'share-words', role: 'status' }, 'Makes a link that ends in 7 days. Whoever has it can read this pin until then.');
    const box = el('div', { class: 'share-it', id: 'share-it' }, b, under);
    b.addEventListener('click', async () => {
      b.disabled = true;
      try {
        if (!version) await opening;
        const found = version.findings('');
        if (found.length && !anyway) {
          anyway = true;
          box.prepend(secretsIn(found));
          words.textContent = 'Share anyway';
          b.disabled = false;
          return;
        }
        const l = kunai.share(version, '', { expires: 7 * 86400 });
        const copied = copy(l.link);
        await l.made;
        madeLink(box, l.link, await copied);
      } catch (e) {
        under.textContent = `No link was made: ${e.message}`;
        b.disabled = false;
      }
    });
    return box;
  }

  function madeLink(box, link, good) {
    const again = el('button', { type: 'button', id: 'copy-landed' }, icon(good ? 'check' : 'copy', 16), el('span', {}, good ? 'Copied' : 'Copy'));
    again.addEventListener('click', async () => {
      const done = await copy(link);
      $('span', again).textContent = done ? 'Copied' : 'Copy failed';
      again.replaceChild(icon(done ? 'check' : 'copy', 16), $('svg', again));
    });
    box.replaceChildren(el('div', { class: 'landed-link' }, icon('link', 18), el('a', { id: 'share-link', href: link, 'data-status': 'live' }, link.replace(/^https?:\/\//, '')), again),
      el('p', { class: 'small', id: 'share-words', role: 'status' }, `${good ? 'Copied. ' : ''}It ends in 7 days, or when you revoke it on the pin's page. This is the only time it is shown.`));
    $('.landing h1').textContent = 'Pinned, and your link is ready';
    again.focus();
  }

  /// The instance removes a pin without an account that nobody opens.
  function stayIt(p) {
    const words = el('span', { role: 'status' }, el('strong', {}, `Here until ${day(p.unclaimed.removed_after)}`),
      el('span', {}, 'This pin is in no account. The instance removes it then, unless somebody opens it through a link. In your account it stays.'));
    const b = el('button', { type: 'button', class: 'ghost strong', id: 'claim-pin' }, icon('check', 16), 'Add it to my account');
    b.addEventListener('click', async () => {
      b.disabled = true;
      try {
        await kunai.claim(p.index);
        words.replaceChildren(el('strong', {}, 'It stays'), el('span', {}, 'This pin is in your account on this instance.'));
        b.remove();
      } catch (e) { words.lastChild.textContent = `${e.message}.`; b.disabled = false; }
    });
    return el('div', { class: 'keepit', id: 'until' }, words, b);
  }

  /// Until there is a passkey or a key file, this browser holds the only key.
  function keepIt() {
    const can = kunai.passkeySupported();
    const paper = el('div', { class: 'phrasebox', id: 'phrase-box', hidden: true });
    const words = el('span', { role: 'status' }, el('strong', {}, 'Keep this pin yours'),
      el('span', {}, `Right now only this browser can edit it. ${can ? 'Add a passkey to reach it from your other devices, or write down a recovery phrase.' : 'Save your key as a file, or write down a recovery phrase, to reach it from elsewhere.'}`));
    const b = el('button', { type: 'button', class: 'ghost strong', id: can ? 'keep-passkey' : 'keep-file' }, icon('key', 16), can ? 'Add a passkey' : 'Save the key file');
    b.addEventListener('click', async () => {
      b.disabled = true;
      const bad = can ? await addPasskey() : await saveKeyFile();
      b.disabled = false;
      if (bad) { words.lastChild.textContent = bad; return; }
      words.replaceChildren(el('strong', {}, 'This pin is yours'), el('span', {}, can ? 'Your key is kept with your passkey. Sign in with it on any device.' : 'Your key is in the file. Keep it secret.'));
      b.remove();
    });
    // The phrase is the same key on paper, with or without a passkey.
    const p = el('button', { type: 'button', class: 'ghost strong', id: 'keep-phrase' }, icon('pen', 16), 'Recovery phrase');
    p.addEventListener('click', async () => {
      const { phraseIn } = await kunai.part('phrase.js');
      p.hidden = true;
      await phraseIn(paper, (kept) => {
        p.hidden = kept;
        if (!kept) { p.focus(); return; }
        words.replaceChildren(el('strong', {}, 'This pin is yours'), el('span', {}, 'Your key is on paper. With those 24 words you can sign in on any device.'));
        document.dispatchEvent(new Event('pins-changed'));
      });
    });
    return el('div', { class: 'keepit', id: 'keep-it' }, words, b, p, paper);
  }

  // --- Ready ---------------------------------------------------------------------------------------------

  if (target) {
    document.body.classList.add('is-edit');
    publish.disabled = true;
    try {
      if ((await kunai.ownedIndex(target)) === null) throw new Error('This pin was not made with the key in this browser.');
      const o = await kunai.openOwn(target);
      base = { pin: target, n: o.n, text: o.text };
      text.value = o.text;
      name.value = o.meta.title || '';
      named = true;
      base.name = name.value;
      $('#compose-title').textContent = o.meta.title || 'Untitled pin';
      document.title = `New version of ${o.meta.title || 'a pin'} · kunai`;
      $('#from-v').textContent = `v${o.n}`;
      $('#to-v').textContent = `v${o.n + 1}`;
      $('#compose-versions').hidden = false;
      // One text stays one text.
      for (const x of [add, $('#terminal-tip')]) x.hidden = true;
      publish.disabled = false;
      describe();
      check();
      text.focus();
      text.setSelectionRange(0, 0);
    } catch (e) {
      say('no-version', 'No new version can be made here', e.message);
      text.disabled = true;
      return;
    }
  } else {
    describe();
  }
}
