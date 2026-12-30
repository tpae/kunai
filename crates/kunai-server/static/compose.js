// The home page: something in, one press, a link out. Keys, sealing and signing
// happen in this browser; the server gets sealed blocks.
import * as kunai from './kunai.js';
import { $, el, icon, setIcon, name as label, iconButton, arrive, copy, copyBy, count, day, bytesOf, endOf, TEXT_MAX, alertBox, secretWords, tooLongWords, wireView, KIND_ICON, trusted } from './ui.js';

const EXT = {
  markdown: 'md', text: 'txt', rust: 'rs', python: 'py', javascript: 'js', typescript: 'ts', go: 'go', json: 'json', yaml: 'yaml', toml: 'toml',
  shell: 'sh', html: 'html', css: 'css', sql: 'sql', diff: 'diff', c: 'c', cpp: 'cpp', java: 'java', ruby: 'rb',
};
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
  const ends = $('#ends');
  const eye = $('#show-preview');
  const adds = [$('#pick-files'), $('#pick-folder')];
  let named = false; // the person chose the name
  let base = null; // the version a new one replaces: { pin, n, text }
  let folder = null; // the folder chooser, while there is one
  let retry = null; // a pin whose upload failed
  let busy = false;
  let reading = false; // files on their way into the page
  let blocked = false; // whether nothing could be pinned before that
  let dismissed = ''; // the text whose warning was read
  let expires = null; // seconds the link lives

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
    if (on && $('#landed').hidden) say('work', 'A moment', 'This instance asks your device for a little computing first.');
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
    const same = note.dataset.said === title;
    note.dataset.said = title;
    note.replaceChildren(alertBox(title, words, buttons));
    if (!same) arrive(note.firstChild);
    if (status) note.dataset.status = status; else delete note.dataset.status;
  }
  const quiet = (id) => {
    if (id && note.dataset.note !== id) return;
    note.hidden = true;
    delete note.dataset.note;
    delete note.dataset.said;
    delete note.dataset.status;
    note.replaceChildren();
  };
  const button = (label, run, id) => el('button', { type: 'button', class: 'ghost strong', id, onclick: run }, label);
  const plans = () => el('a', { class: 'ghost strong', href: '/plans' }, 'Plans');
  /// What the one button does now; `busy` while it cannot be pressed.
  function go(words, i = 'link', busy = false) {
    label(publish, words, i);
    publish.classList.toggle('busy', busy);
  }
  const idle = () => (base ? go(`Publish version ${base.n + 1}`, 'check') : go('Get a link'));

  // --- Dropped files -------------------------------------------------------------------

  // Files are taken anywhere on the page, however early they come. When none
  // can be taken the browser is told so: left alone, it would open the file in
  // place of the page, and the draft with it.
  const takes = () => !target && !busy && !reading && $('#landed').hidden;
  const dropping = (on) => document.body.classList.toggle('dropping', on);
  const hasFiles = (ev) => [...ev.dataTransfer.types].includes('Files');
  document.addEventListener('dragover', (ev) => {
    if (!hasFiles(ev)) return;
    ev.preventDefault();
    ev.dataTransfer.dropEffect = takes() ? 'copy' : 'none';
    dropping(takes());
  });
  document.addEventListener('dragleave', (ev) => { if (!ev.relatedTarget) dropping(false); });
  document.addEventListener('drop', async (ev) => {
    dropping(false);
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
  /// was there before comes back if nothing comes of it.
  async function bring(name, folders, find) {
    const box = $('#folder');
    const was = { nodes: [...box.childNodes], hidden: box.hidden, text: text.hidden, preview: $('#preview').hidden };
    const sofar = el('span', { class: 'sofar' });
    const panel = el('div', { class: 'reading', id: 'reading' }, el('span', { class: 'spin' }), el('p', { role: 'status' }, el('span', { class: 'vh' }, 'Reading '), name || ''), sofar,
      iconButton('x', 'Cancel', { id: 'stop-reading', onclick: () => { over = true; back(); if (!text.hidden) text.focus(); } }));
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
        say('unread', 'There are no files in there', '');
        return;
      }
      sofar.textContent = count(list.length, 'file');
      if (panel.isConnected) await new Promise((go) => { setTimeout(go, 0); });
      await take(list, () => over, back);
    } catch (e) {
      if (over) return;
      back();
      await kunai.ready;
      say('unread', 'That could not be read', `${(e.message || 'The browser could not open it').replace(/\.$/, '')}. Try the button for files instead.`);
    } finally {
      clearTimeout(soon);
    }
  }
  /// Nothing is pinned, and nothing else brought in, while files are read.
  function setReading(on) {
    reading = on;
    $('#publish-form').setAttribute('aria-busy', String(on));
    for (const x of [...adds, eye]) x.disabled = on;
    $('#remove-folder').hidden = on || !folder;
    if (on) { blocked = publish.disabled; publish.disabled = true; } else publish.disabled = blocked;
  }
  await kunai.ready;
  const K = kunai.K;

  // --- What kind of thing this is -----------------------------------------------

  // Text too long to be pinned as text only needs a label: its start is enough.
  const sample = () => (text.value.length > TEXT_MAX ? text.value.slice(0, 1 << 16) : text.value);
  const lang = () => K.lang_for(name.value.trim(), sample());
  function describe() {
    if (folder) return;
    if (!named && !base) {
      const g = text.value.trim() ? K.guess_lang(sample()) : 'markdown';
      name.value = `untitled.${EXT[g === 'text' ? 'markdown' : g] || 'txt'}`;
    }
    setIcon($('#name-icon'), KIND_ICON[K.kind_of(name.value.trim(), lang())]);
  }

  /// `n` bytes of text are more than a text pin holds.
  function tooLong(n, content) {
    const long = tooLongWords(n);
    say('limit', long.title, long.words, long.plan ? [plans()] : base ? [] : [button('Send it as a file', () => asFile(content), 'as-file')]);
  }

  function check() {
    if (folder || busy || reading) return;
    const n = bytesOf(text.value);
    publish.disabled = n > TEXT_MAX;
    if (publish.disabled) { tooLong(n, text.value); return; }
    quiet('limit');
    const hits = dismissed === text.value ? [] : K.scan_secrets(text.value);
    publish.disabled = hits.length > 0;
    if (hits.length) {
      say('secret', ...secretWords(hits), [button(base ? 'Publish anyway' : 'Share anyway', () => {
        dismissed = text.value;
        $('#publish-form').requestSubmit();
      }, 'anyway')]);
    } else quiet('secret');
  }

  let later = 0;
  function edited() {
    describe();
    if (retry) { retry = null; quiet('failed'); idle(); }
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

  // --- Preview ----------------------------------------------------------------------------

  async function preview(on) {
    eye.setAttribute('aria-pressed', String(on));
    text.hidden = on;
    $('#preview').hidden = !on;
    if (!on) { text.focus(); return; }
    const box = $('#preview');
    const r = await kunai.renderer();
    box.innerHTML = trusted.createHTML(r.view(name.value.trim(), lang(), text.value)[1]); // sanitized by kunai-render
    wireView(box);
  }
  eye.addEventListener('click', () => preview(!text.hidden));

  // --- Files and folders ---------------------------------------------------------------------

  $('#pick-files').addEventListener('click', () => $('#files').click());
  $('#pick-folder').addEventListener('click', () => $('#dir').click());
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
      go,
      idle,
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
    setIcon($('#name-icon'), 'folder');
    for (const x of [text, $('#preview'), eye, ...adds]) x.hidden = true;
    $('#remove-folder').hidden = false;
    $('#folder').hidden = false;
  }

  function leaveFolder() {
    folder = null;
    $('#folder').hidden = true;
    $('#folder').replaceChildren();
    $('#remove-folder').hidden = true;
    for (const x of [text, eye, ...adds]) x.hidden = false;
    named = false;
    quiet();
    idle();
    preview(false);
    describe();
    check();
  }
  $('#remove-folder').addEventListener('click', leaveFolder);

  // --- Up it goes ---------------------------------------------------------------------------

  function setBusy(on) {
    busy = on;
    if (on) expires = endOf(ends);
    for (const x of [text, name]) x.readOnly = on;
    for (const x of [...adds, ends, eye]) x.disabled = on;
    $('#remove-folder').hidden = on || !folder;
  }

  const onRetry = (n) => say('failed', 'Not up yet', `The upload failed. Trying again (${n})…`, [], 'unpublished');

  $('#publish-form').addEventListener('submit', async (ev) => {
    ev.preventDefault();
    if (reading) return;
    if (folder) { await folder.submit(name.value.trim()); return; }
    if (busy) return;
    if (!text.value.trim()) { text.focus(); return; }
    clearTimeout(later);
    check(); // a secret found only now is shown before anything is sent
    if (publish.disabled) return;
    if (base && text.value === base.text && name.value.trim() === base.name) {
      say('same', 'Nothing has changed', '');
      return;
    }
    setBusy(true);
    go('Working', 'link', true);
    publish.disabled = true;
    try {
      const p = retry ? await kunai.retryNew(retry, { onRetry })
        : base ? await kunai.publishVersion(base.pin, text.value, lang(), name.value.trim(), { onRetry })
          : await kunai.publishNew(text.value, lang(), name.value.trim(), { onRetry });
      await landed(p);
    } catch (e) {
      retry = e.prepared || retry;
      say('failed', 'Not uploaded', `${e.message}.`, [], 'failed');
      publish.disabled = false;
      setBusy(false);
      go('Try again');
    }
  });
  document.addEventListener('keydown', (ev) => {
    if (ev.key === 'Enter' && (ev.ctrlKey || ev.metaKey) && $('#landed').hidden) { ev.preventDefault(); $('#publish-form').requestSubmit(); }
  });
  // --- The link -------------------------------------------------------------------------------

  /// The pin is up. Now its link, unless this was a new version: every link
  /// there is shows it already.
  async function landed(p) {
    const o = await kunai.ownership();
    document.dispatchEvent(new Event('pins-changed'));
    quiet();
    if (base) { location.href = `/p/${p.pin}`; return; }
    const slot = el('div', { class: 'slot' });
    $('#landed').replaceChildren(el('div', { class: 'landing', 'data-pin': p.pin, 'data-version': p.version }, icon('mk', 72),
      p.title ? el('p', { class: 'mono landed-name' }, p.title) : null, slot,
      p.unclaimed || o.state === 'device' ? keepIt(p, o.state === 'device') : null));
    $('#publish-form').hidden = true;
    $('#landed').hidden = false;
    setBusy(false);
    await linkFor(p, slot);
  }

  /// Make the link, copy it and show it. When only this fails, only this is
  /// done again: the pin is up. Called right after the upload, since browsers
  /// let a page copy for a few seconds after a press and no longer.
  async function linkFor(p, slot) {
    const open = el('a', { class: 'ib', id: 'open-pin', href: `/p/${p.pin}`, 'aria-label': 'Open the pin', title: 'Open the pin' }, icon('go', 20));
    slot.replaceChildren(el('span', { class: 'spin', role: 'status', 'aria-label': 'Making the link' }));
    let link;
    try {
      const { version } = await kunai.openVersion(await kunai.ownerAccess(p.index), p.version);
      const l = kunai.share(version, '', { expires });
      await l.made;
      link = l.link;
    } catch (e) {
      const again = el('button', { type: 'button', class: 'ghost strong', id: 'retry-link', onclick: () => linkFor(p, slot) }, icon('link', 18), 'Try again');
      slot.replaceChildren(el('p', { id: 'share-problem', role: 'alert' }, `It is uploaded, but there is no link yet: ${e.message}`), el('div', { class: 'line' }, again, open));
      again.focus();
      return;
    }
    const good = await copy(link);
    const again = iconButton('copy', 'Copy the link', { id: 'copy-landed', class: 'go' }, 22);
    const words = el('span', {}, good ? 'Copied' : '');
    again.addEventListener('click', async () => { words.textContent = await copyBy(again, link) ? 'Copied' : 'Copy failed'; });
    slot.replaceChildren(el('div', { class: 'landed-link arrive' }, el('a', { id: 'share-link', class: 'mono', href: link, 'data-status': 'live' }, link.replace(/^https?:\/\//, '')), again, open),
      el('p', { class: 'small', id: 'share-words', role: 'status' }, words, el('span', { title: 'The link ends then' }, icon('hist', 14), el('span', { class: 'vh' }, 'The link ends: '), expires ? day(kunai.now() + expires) : '∞')));
    again.focus();
  }

  /// One quiet line, for a pin that is not safe yet. `only`: this browser
  /// holds the only key. `p.unclaimed`: the pin is in no account, and the
  /// instance removes it on that day unless somebody opens it.
  function keepIt(p, only) {
    const until = p.unclaimed && `Kept until ${day(p.unclaimed.removed_after)}.`;
    const words = el('p', { id: 'keep-words', role: 'status' }, [until, only ? 'Only this browser can change it.' : null].filter(Boolean).join(' '));
    const problem = el('p', { class: 'strong', role: 'alert' });
    const ways = el('div', { id: 'keep-ways', hidden: true });
    const act = (id, i, text, run) => el('button', { type: 'button', class: 'ghost strong', id, onclick: async (ev) => {
      const b = ev.currentTarget;
      b.disabled = true;
      problem.textContent = '';
      try { await run(); } catch (e) { problem.textContent = `${e.message}.`; }
      b.disabled = false;
    } }, icon(i, 16), text);
    /// The pin goes into the account, so that the instance keeps it too.
    const claimed = async (said) => {
      words.textContent = said;
      if (!p.unclaimed) return;
      try { await kunai.claim(p.index); } catch (e) {
        words.textContent = `${said} ${until}`.trim();
        ways.replaceChildren(claim());
        ways.hidden = false;
        throw e;
      }
      words.textContent = `${said} The pin is in your account.`.trim();
      ways.remove();
    };
    const claim = () => act('claim-pin', 'key', 'Add it to my account', () => claimed(''));
    const box = el('div', { class: 'keepit', id: 'keep-it' }, words);
    if (!only) { ways.append(claim()); ways.hidden = false; box.append(ways, problem); return box; }

    const kept = async (said) => {
      open.remove();
      ways.hidden = true;
      document.dispatchEvent(new Event('pins-changed'));
      await claimed(said);
    };
    ways.append(kunai.passkeySupported() ? act('keep-passkey', 'key', 'Passkey', async () => {
      const bad = await (await kunai.part('account.js')).addPasskey();
      if (bad) problem.textContent = bad; else await kept('Kept with your passkey.');
    }) : '', act('keep-file', 'down', 'Key file', async () => {
      await (await kunai.part('account.js')).saveKeyFile();
      await kept('Your key is in the file. Keep it secret.');
    }));
    const open = iconButton('key', 'Keep the key to your pins', { id: 'keep-open', 'aria-expanded': 'false', 'aria-controls': 'keep-ways', onclick: () => {
      ways.hidden = !ways.hidden;
      open.setAttribute('aria-expanded', String(!ways.hidden));
      if (!ways.hidden) { arrive(ways); $('button', ways).focus(); }
    } });
    box.append(open, ways, problem);
    return box;
  }

  // --- Ready ---------------------------------------------------------------------------------------------

  if (target) {
    publish.disabled = true;
    try {
      if ((await kunai.ownedIndex(target)) === null) throw new Error('This pin was not made with the key in this browser.');
      const o = await kunai.openOwn(target);
      base = { pin: target, n: o.n, text: o.text };
      text.value = o.text;
      name.value = o.meta.title || '';
      named = true;
      base.name = name.value;
      $('#compose-title').textContent = document.title = `New version of ${o.meta.title || 'a pin'} · kunai`;
      $('#to-v').textContent = `v${o.n + 1}`;
      $('#to-v').hidden = false;
      idle();
      publish.disabled = false;
      describe();
      check();
      document.documentElement.dataset.change = '';
      arrive(text);
      text.focus();
      text.setSelectionRange(0, 0);
    } catch (e) {
      document.documentElement.dataset.change = '';
      say('no-version', 'No new version can be made here', e.message);
      text.disabled = true;
      return;
    }
  } else {
    describe();
  }
}
