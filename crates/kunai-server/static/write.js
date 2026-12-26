// A new pin and a new version of one: an empty page and the line. Keys,
// sealing and signing happen in this browser; the server gets sealed blocks.
import * as kunai from './kunai.js';
import { $, el, size, human, count, limits, planName, wireView, trusted, diffRows, plusMinus } from './ui.js';
import { rest, update, open, close, opened, ask, note, tell } from './line.js';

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

/// `# Trip notes` is `trip-notes.md`: the first line that says something.
const NAME_MAX = 60;
function nameOf(text) {
  const line = text.split('\n', 200).find((l) => /[\p{L}\p{N}]/u.test(l)) || '';
  const words = line.replace(/^[\s#]+/, '').toLowerCase().replace(/['’]/g, '').split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  let name = '';
  for (const w of words) { if (name && name.length + w.length >= NAME_MAX) break; name += (name ? '-' : '') + w; }
  return `${[...name].slice(0, NAME_MAX).join('') || 'untitled'}.md`;
}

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
  const sheet = $('#sheet');
  let name = 'untitled.md';
  let named = false; // the person chose the name
  let renaming = false;
  let base = null; // the version a new one replaces: { pin, n, text, name }
  let folder = null; // the folder chooser, while there is one
  let retry = null; // a pin whose upload failed
  let busy = null; // what the line says while it pins
  let reading = null; // files on their way into the page: { text, sub, stop }
  let view = 'write'; // or 'preview', or 'diff'
  let broken = false; // no new version can be made here
  let tooMuch = false;
  let hits = [];
  let dismissed = '';
  let landing = false;

  const target = new URLSearchParams(location.hash.slice(1)).get('new-version');
  addEventListener('hashchange', () => {
    if (new URLSearchParams(location.hash.slice(1)).get('new-version') !== target) location.reload();
  });
  document.addEventListener('new-pin', () => { if (target) location.href = '/'; else text.focus(); });
  document.addEventListener('kunai-work', ({ detail: on }) => {
    // The account pin's work, after the pin has landed, holds nobody up.
    if (on && !landing) say('work', 'A moment of work first', 'This instance asks your device for a little computing before it takes a pin without an account.', { acts: [], focus: null }); else quiet('work');
  });
  sheet.hidden = true;
  if (!target) text.focus();

  // --- The line -------------------------------------------------------------------------

  const sample = () => (text.value.length > TEXT_MAX ? text.value.slice(0, 1 << 16) : text.value);
  const lang = () => kunai.K.lang_for(name.trim(), sample());

  function line() {
    if (landing) return;
    if (reading) {
      rest({ name: 'reading', icon: 'folder', text: reading.text, sub: reading.sub, acts: [{ id: 'stop-reading', label: 'Cancel', run: reading.stop }], esc: reading.stop });
      return;
    }
    if (folder && !renaming) { folder.draw(); return; }
    const empty = !text.value.trim();
    const pin = { id: 'publish', label: busy || (base ? `Pin v${base.n + 1}` : 'Pin'), main: true, disabled: !!busy || empty || tooMuch || broken, run: submit };
    if (renaming) {
      rest({ name: 'rename', icon: 'pen', input: { id: 'fname', label: 'File name', value: name, max: 200, holder: 'name.md', typed: (v) => { name = v.trim() || name; named = v.trim() !== ''; }, enter: () => rename(false) }, acts: [{ id: 'name-done', label: 'Done', main: true, run: () => rename(false) }], esc: () => rename(false), escName: 'Done' });
      return;
    }
    const secret = hits.length && dismissed !== secrets() ? `Line ${hits[0].line} looks like a secret key` : null;
    if (base) {
      const change = plusMinus(base.diff || []);
      rest({ name: 'version', icon: 'pen', pre: [`v${base.n} → v${base.n + 1}`, el('span', { class: 'less' }, change ? `  ${change}` : '')], text: name, tap: () => rename(true), tapName: `File name: ${name}. Change it`, sub: secret || (change ? '' : 'No changes yet'),
        acts: [{ id: 'draft-diff', label: view === 'diff' ? 'Edit' : 'Changes', disabled: view === 'write' && !change, run: () => look(view === 'diff' ? 'write' : 'diff') }, pin], esc: leave });
      return;
    }
    rest({ name: 'new', icon: 'doc', text: name, tap: () => rename(true), tapName: `File name: ${name}. Change it`, sub: secret || 'only you, until you share',
      acts: [{ id: 'add-files', label: 'Add files', disabled: !!busy, run: addFiles }, pin], esc: leave });
  }

  function rename(on) {
    renaming = on;
    if (!on && folder) { $('#sheet-title').textContent = name; folder.draw(); $('#line-text').focus(); return; }
    line();
    if (on) { $('#fname').focus(); $('#fname').setSelectionRange(0, name.lastIndexOf('.') > 0 ? name.lastIndexOf('.') : name.length); return; }
    describe();
    if (text.offsetParent) text.focus(); else $('#line-text').focus();
  }

  /// The words above the line: how this looks to a reader, and what it is.
  function about() {
    if (folder || reading || broken || !text.value.trim()) { note(); return; }
    note(el('button', { type: 'button', id: 'show-preview', 'aria-pressed': String(view === 'preview'), onclick: () => look(view === 'preview' ? 'write' : 'preview') }, view === 'preview' ? 'Write' : 'Preview'), '  ·  ', el('span', { id: 'type-label' }, typeName(lang())));
  }

  async function look(to) {
    view = to;
    text.hidden = to !== 'write';
    sheet.hidden = to === 'write';
    $('#preview').hidden = to !== 'preview';
    $('#diff').hidden = to !== 'diff';
    $('#sheet-title').hidden = true;
    $('#sheet-crumb').hidden = to !== 'diff';
    line();
    about();
    if (to === 'write') { text.focus(); return; }
    if (to === 'diff') {
      $('#sheet-crumb').textContent = `what v${base.n + 1} changes`;
      $('#diff').replaceChildren(diffRows(base.diff) || el('p', { class: 'none' }, 'No changes yet.'));
      return;
    }
    const r = await kunai.renderer();
    const box = el('div', { id: 'rendered' });
    box.innerHTML = trusted.createHTML(r.view(name.trim(), lang(), text.value)[1]); // sanitized by kunai-render
    $('#preview').replaceChildren(box);
    wireView(box);
  }

  // --- Notices -------------------------------------------------------------------------------

  /// A panel with what to know before pinning. `acts` are the buttons that
  /// answer it; without `focus` the person goes on writing.
  function say(id, title, words, { acts = [{ id: 'notice-ok', label: 'All right', main: true, run: () => close() }], focus } = {}) {
    if (focus === null) {
      open(id, { label: title, focus: null, role: 'dialog', body: el('div', { class: 'pad said-by', role: 'alert' }, el('p', { class: 'strong' }, title), ...[words].flat().map((w) => (typeof w === 'string' ? el('p', {}, w) : w))), state: { icon: 'alert', text: title, acts } });
    } else ask(id, { label: title, words: [words].flat(), title, acts });
  }
  const quiet = (id) => { if (id ? opened() === id : NOTICES.includes(opened())) close(!!id && $('#dock').contains(document.activeElement)); };
  const plans = () => ({ id: 'see-plans', label: 'See plans', main: true, href: '/plans', run: () => { location.href = '/plans'; } });

  /// Leave the page. What was written is not kept, so that is asked first.
  function leave() {
    const away = () => {
      if (base) location.href = `/p/${base.pin}`;
      else if ((document.referrer && new URL(document.referrer).origin !== location.origin) || history.length < 2) location.href = '/pins';
      else history.back();
    };
    if (busy) return;
    if (!text.value.trim() || (base && text.value === base.text) || broken) { away(); return; }
    ask('leave', { label: 'Leave without pinning?', icon: 'pen', words: ['What you wrote is not pinned, and nothing of it is kept.'], acts: [{ id: 'leave-it', label: 'Leave it', run: away }, { id: 'keep-writing', label: 'Keep writing', main: true, run: () => { close(false); text.focus(); } }] });
  }

  // --- Dropped files -------------------------------------------------------------------

  // Files are taken anywhere on the page, however early they come. When none
  // can be taken the browser is told so: left alone, it would open the file
  // in place of the page, and the draft with it.
  const takes = () => !target && !busy && !reading && !landing && !folder?.busy();
  const hasFiles = (ev) => [...ev.dataTransfer.types].includes('Files');
  const over = (on) => document.documentElement.classList.toggle('dropping', on);
  document.addEventListener('dragover', (ev) => {
    if (!hasFiles(ev)) return;
    ev.preventDefault();
    ev.dataTransfer.dropEffect = takes() ? 'copy' : 'none';
    over(takes());
  });
  document.addEventListener('dragleave', (ev) => { if (!ev.relatedTarget) over(false); });
  document.addEventListener('drop', async (ev) => {
    over(false);
    if (!hasFiles(ev)) return;
    ev.preventDefault();
    if (!takes()) return;
    const d = dropped(ev.dataTransfer); // now: the list is empty after a wait
    await bring(d.name, d.folders, async (on) => {
      const list = await d.files(on);
      await kunai.ready;
      return list;
    });
  });

  /// Get files into the page, showing at once that it is at work and how far
  /// it is. `find(on)` gives the files and tells `on` how many so far. What
  /// was there before stays if nothing comes of it.
  async function bring(from, folders, find) {
    let over_ = false;
    const back = () => { clearTimeout(soon); reading = null; text.readOnly = false; line(); about(); };
    const show = () => { if (reading) line(); };
    close(false);
    reading = { text: from ? `Reading ${from}…` : 'Reading your files…', sub: '', stop: () => { over_ = true; back(); kunai.ready.then(check); if (text.offsetParent) text.focus(); } };
    text.readOnly = true;
    note();
    // A few files are there before anybody could read this.
    const soon = setTimeout(show, folders ? 0 : 150);
    let drawn = 0;
    try {
      const list = await find((n) => {
        if (performance.now() - drawn > 100 && reading) { drawn = performance.now(); reading.sub = count(n, 'file'); show(); }
        return !over_;
      });
      if (over_) return;
      if (!list.length) {
        back();
        await kunai.ready;
        say('unread', 'There is nothing to pin in there', 'The folder has no files in it.');
        return;
      }
      await take(list, () => over_, back);
    } catch (e) {
      if (over_) return;
      back();
      await kunai.ready;
      say('unread', 'That could not be read', `${(e.message || 'The browser could not open it').replace(/\.$/, '')}. Try "Add files" instead.`);
    } finally {
      clearTimeout(soon);
    }
  }

  await kunai.ready;
  const K = kunai.K;

  // --- What kind of thing this is ------------------------------------------------------------

  function describe() {
    if (folder) return;
    if (!named && !base) {
      const g = text.value.trim() ? K.guess_lang(sample()) : 'markdown';
      name = g === 'markdown' || g === 'text' ? nameOf(sample()) : `untitled.${EXT[g] || 'txt'}`;
    }
    text.classList.toggle('code', !['markdown', 'text'].includes(lang()));
    line();
    about();
  }

  /// `n` bytes of text are more than a text pin holds.
  function tooLong(n, content, focus) {
    const file = limits().file_size;
    if (file && n > file) {
      say('limit', `This is over the ${planName().toLowerCase()} limit`, `This pin is ${size(n)} and the ${planName().toLowerCase()} plan holds ${human(file)} in one file. Remove something, or get more room.`, { acts: [plans()], focus });
    } else {
      say('limit', 'This is too long for one text', `It is ${size(n)}, and a text holds ${human(1 << 20)}. Pin it as a file instead, or remove something.`,
        { acts: base ? [] : [{ id: 'as-file', label: 'Pin it as a file', main: true, run: () => { close(false); asFile(content); } }], focus });
    }
  }

  /// The lines that look like secrets: what "anyway" was said about.
  const secrets = () => { const l = text.value.split('\n'); return hits.map((h) => `${h.kind} ${l[h.line - 1]}`).join('\n'); };

  function check() {
    if (folder || busy || reading || landing) return;
    const n = bytesOf(text.value);
    tooMuch = n > TEXT_MAX;
    if (base) base.diff = text.value === base.text ? [] : K.line_diff(base.text, text.value);
    if (tooMuch) {
      hits = [];
      line();
      tooLong(n, text.value, null);
      return;
    }
    quiet('limit');
    hits = K.scan_secrets(text.value);
    line();
    if (hits.length && dismissed !== secrets()) warn(); else quiet('secret');
  }
  function warn() {
    const first = hits[0];
    const words = `${hits.length === 1 ? `It looks like: ${first.kind}.` : `${hits.slice(0, 5).map((h) => `Line ${h.line}: ${h.kind}`).join('. ')}.`} Take it out before you pin: every version is kept until you unpin it, and whoever reads it may keep a copy.`;
    const acts = [{ id: 'dismiss', label: 'Dismiss', run: () => { dismissed = secrets(); close(false); line(); text.focus(); } }, { id: 'publish', label: 'Pin anyway', main: true, disabled: !!busy, run: () => { dismissed = secrets(); close(false); submit(); } }];
    if (opened() === 'secret' && $('#panel').dataset.words === words) return;
    say('secret', hits.length === 1 ? `Line ${first.line} looks like a secret key` : `${hits.length} lines look like secret keys`, words, { acts, focus: null });
    $('#panel').dataset.words = words;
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
  // so a paste that cannot be pinned as text never enters the page.
  text.addEventListener('paste', (ev) => {
    const content = ev.clipboardData.getData('text/plain');
    if (content.length <= TEXT_MAX) return;
    ev.preventDefault();
    tooLong(bytesOf(content), content);
  });

  // --- Files and folders ---------------------------------------------------------------------

  function addFiles() {
    open('add', { label: 'Add files', body: $('#add-menu'), state: { icon: 'folder', text: 'Add files', sub: 'or drop them anywhere', acts: [] } });
  }
  $('#pick-files').addEventListener('click', () => { close(false); $('#files').click(); });
  $('#pick-folder').addEventListener('click', () => { close(false); $('#dir').click(); });
  const picked = async (input) => {
    const list = [...input.files].map((file) => ({ path: file.webkitRelativePath || file.name, file }));
    input.value = '';
    if (list.length) await bring(list[0].path.includes('/') ? list[0].path.split('/')[0] : null, list.length > 200, async () => list);
  };
  $('#files').addEventListener('change', (ev) => picked(ev.target));
  $('#dir').addEventListener('change', (ev) => picked(ev.target));

  /// What was picked or dropped: one short text goes on the page, all else
  /// into the chooser. `stopped()` says whether it is still wanted, and
  /// `back()` puts the page back as it was.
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
        name = list[0].path;
        named = true;
        await look('write');
        edited();
        return;
      }
    }
    await choose(list, stopped);
  }

  function asFile(content) {
    const n = name.trim() || 'untitled.txt';
    return choose([{ path: n, file: new File([content], n) }]);
  }

  async function choose(list, stopped = () => false) {
    const { chooser } = await kunai.part('pick.js');
    const made = await chooser(list, { say, quiet, plans, landed, leave: leaveFolder, name: () => name, rename: () => rename(true), crumb: (words) => { $('#sheet-crumb').textContent = words; } });
    if (stopped()) return;
    quiet();
    reading = null;
    text.readOnly = false;
    folder = made;
    name = folder.name;
    text.hidden = true;
    sheet.hidden = false;
    for (const x of ['#preview', '#diff']) $(x).hidden = true;
    for (const x of ['#sheet-crumb', '#sheet-title', '#folder']) $(x).hidden = false;
    $('#sheet-title').textContent = name;
    note();
    folder.draw();
    $('#publish')?.focus();
  }

  function leaveFolder() {
    folder = null;
    $('#folder').hidden = true;
    $('#folder').replaceChildren();
    named = false;
    quiet();
    look('write');
    describe();
    check();
  }

  // --- Pinning ------------------------------------------------------------------------------------

  const onRetry = (n) => update({ sub: `The upload failed. Trying again (${n})…` });

  async function submit() {
    if (busy || reading || landing || broken) return;
    if (!text.value.trim()) { text.focus(); return; }
    // A secret found only now is shown before anything is sent.
    clearTimeout(later);
    check();
    if (tooMuch || (hits.length && dismissed !== secrets())) return;
    if (base && text.value === base.text && name.trim() === base.name) {
      say('same', 'Nothing has changed', `This is the same as v${base.n}.`);
      return;
    }
    busy = 'Pinning…';
    text.readOnly = true;
    line();
    try {
      const p = retry ? await kunai.retryNew(retry, { onRetry })
        : base ? await kunai.publishVersion(base.pin, text.value, lang(), name.trim(), { onRetry })
          : await kunai.publishNew(text.value, lang(), name.trim(), { onRetry });
      await landed(p);
    } catch (e) {
      retry = e.prepared || retry;
      busy = null;
      text.readOnly = false;
      line();
      say('failed', 'Not pinned', `${e.message}.`, { acts: [{ id: 'publish', label: 'Try again', main: true, run: () => { close(false); submit(); } }] });
    }
  }
  document.addEventListener('keydown', (ev) => {
    if (ev.key !== 'Enter' || !(ev.ctrlKey || ev.metaKey)) return;
    const b = $('#publish');
    if (b && !b.disabled && b.classList.contains('main')) { ev.preventDefault(); b.click(); }
  });

  /// It is pinned: the page is the pin now, and its line says so.
  async function landed(p) {
    landing = true;
    quiet();
    note();
    try { sessionStorage.setItem('kunai-pinned', JSON.stringify({ pin: p.pin, n: p.n, unclaimed: p.unclaimed || null })); } catch (_) { /* only the words are lost */ }
    rest({ name: 'landed', icon: 'check', text: 'Pinned. Opening it…' });
    tell('Pinned');
    location.href = `/p/${p.pin}`;
  }

  // --- Ready ---------------------------------------------------------------------------------------------

  if (target) {
    text.disabled = true;
    broken = true;
    try {
      if ((await kunai.ownedIndex(target)) === null) throw new Error('This pin was not made with the key in this browser.');
      const o = await kunai.openOwn(target);
      name = o.meta.title || '';
      named = true;
      base = { pin: target, n: o.n, text: o.text, name };
      text.value = o.text;
      $('#compose-title').textContent = `New version of ${o.meta.title || 'Untitled pin'}`;
      document.title = `New version of ${o.meta.title || 'a pin'} · kunai`;
      broken = false;
      text.disabled = false;
      describe();
      check();
      text.focus();
      text.setSelectionRange(0, 0);
      text.scrollTop = 0;
    } catch (e) {
      rest({ name: 'broken', icon: 'alert', text: 'No new version can be made here', acts: [{ id: 'to-pins', label: 'Your pins', main: true, href: '/pins' }], slash: true });
      say('no-version', 'No new version can be made here', e.message);
    }
  } else {
    if (text.value) edited(); else describe();
  }
}

/// The panels that say something about what is written, and nothing else.
const NOTICES = ['limit', 'secret', 'failed', 'same', 'unread', 'work', 'no-version'];
