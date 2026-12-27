// One file of a folder pin, changed in place. A text file is edited: a plain
// text field where the code was, what changed, and one commit when it is
// pinned. Any file is deleted, after one question, by a commit without it.
// pin.js loads this when somebody presses Edit or Delete.
import * as kunai from './kunai.js';
import * as book from './book.js';
import { $, el, icon, copy, short, bytesOf, TEXT_MAX, alertBox, secretWords, tooLongWords, drawDiff, tally } from './ui.js';
import { said, hashOf } from './repo.js';

/// Whether the history that `at`, a record, ends came from git, or from
/// `kunai publish` and this page. What kunai adds after a re-key says neither.
async function fromGit(pin, access, names, at) {
  if (names.branches.length > 1 || names.tags.length) return true;
  try {
    for (let x = at; ; x = await kunai.recordAt(pin, x.v.prev)) {
      const { made } = new kunai.K.Version(access, x.cid, x.bytes).meta();
      if (made !== 'automatic') return made === 'git';
    }
  } catch (_) { return false; } // the one before it is gone
}

/// Who the commit names: the profile's name, or the short key.
async function author() {
  await book.isOpen().catch(() => {});
  return book.seen()?.profile?.name || short(kunai.K.account_id(await kunai.getSeed()));
}

const button = (label, run, id) => el('button', { type: 'button', class: 'ghost strong', id, onclick: run }, label);
const latest = (d) => el('a', { class: 'ghost strong', id: 'open-latest', target: '_blank', href: `/p/${d.pin}${location.hash}` }, 'Open the latest');
/// What the branch did while it was changed here, by the error that says so.
const movedOn = (branch, e) => `${branch ? `The branch ${branch}` : 'This pin'} ${e.n ? `is at v${e.n} now` : 'has changed'}.`;

/// Say on the next page that it is there, and open it.
function show(d, hash, news) {
  try { sessionStorage.setItem('kunai-pinned', JSON.stringify({ pin: d.pin, was: Number(d.n), ...news })); } catch (_) { /* only the words are lost */ }
  const to = `/p/${d.pin}${hash}`;
  if (location.pathname + location.hash === to) location.reload(); else location.href = to;
}

/// Ask whether the file in view should go, under its path. `back` is called
/// when it stays.
export async function askDelete({ index, names, view, d, access, target, last, version, back }) {
  const { path } = d;
  const branch = (await fromGit(d.pin, access, names, target)) ? said(view.full) : null;
  const next = `v${last + 1}`;
  const name = path.split('/').pop();
  const words = el('span', {}, `Delete and pin ${next}`);
  const go = el('button', { type: 'button', class: 'pin', id: 'really-delete' }, icon('mk', 20), words);
  const note = el('div', { id: 'delete-note', role: 'alert', hidden: true });
  const say = (title, text, buttons) => { note.hidden = false; note.replaceChildren(alertBox(title, text, buttons)); };
  const close = () => { box.remove(); back(); };
  const cancel = button('Cancel', close, 'keep-file-here');
  const box = el('div', { id: 'file-delete', role: 'alertdialog', 'aria-label': 'Delete this file', 'aria-describedby': 'delete-words' },
    el('div', { class: 'askrow' }, icon('trash', 18),
      el('span', { class: 'words', id: 'delete-words' }, el('b', {}, `Delete ${name}?`), ` This pins ${next}`, branch ? el('span', { class: 'narrow' }, ` on ${branch}`) : null, ` without it. It stays in v${d.n}.`),
      branch ? el('span', { class: 'onbranch mono', title: 'The branch this version goes on' }, icon('branch', 15), el('span', { class: 'name' }, branch)) : null, cancel, go), note);
  box.addEventListener('keydown', (ev) => { if (ev.key === 'Escape' && !cancel.disabled) { ev.stopPropagation(); close(); } });
  go.addEventListener('click', async () => {
    for (const b of [go, cancel]) b.disabled = true;
    note.hidden = true;
    words.textContent = 'Deleting…';
    try {
      // The folder it was in, or the first above it that still has something.
      const v = new kunai.K.Version(access, target.cid, target.bytes);
      let up = path.split('/').slice(0, -1);
      while (up.length && (await kunai.resolvePath(v, up.join('/'))).result.entries.length < 2) up = up.slice(0, -1);
      up = up.join('/');
      const p = await kunai.editFile({ index, full: view.full, base: d.version, path, author: await author(), message: '', git: !!branch });
      show(d, hashOf(view.full, names.default, up), { path: up, n: p.n, branch, gone: name });
    } catch (e) {
      cancel.disabled = false;
      words.textContent = `Delete and pin ${next}`;
      if (e.moved) say('There is a newer version', `${movedOn(branch, e)} Nothing was deleted.`, [latest(d)]);
      else { go.disabled = false; say('Not deleted', `${e.message}.`); }
      cancel.focus();
    }
  });
  $('#crumbs').after(box);
  cancel.focus();
}

/// Turn the file view into an editor. `text` is the file as it is, and
/// `back` puts the view back.
export async function editFile({ index, names, view, d, access, target, last, text, back }) {
  const { K } = kunai;
  const { path } = d;
  const root = document.documentElement;
  // A text field knows one kind of line end: the file keeps its own.
  const crlf = text.includes('\r\n');
  const base = crlf ? text.replaceAll('\r\n', '\n') : text;
  const branch = (await fromGit(d.pin, access, names, target)) ? said(view.full) : null;
  const next = `v${last + 1}`;
  let diff = [];
  let hits = [];
  let dismissed = '';
  let busy = false;
  let done = false;
  const now = () => (crlf ? field.value.replaceAll('\n', '\r\n') : field.value);
  const changed = () => !done && field.value !== base;

  // --- The parts ------------------------------------------------------------------------

  const field = el('textarea', { id: 'file-text', class: 'mono', spellcheck: 'false', autocapitalize: 'off', autocomplete: 'off', wrap: 'off', 'aria-label': `Edit ${path}` });
  field.value = base;
  const numbers = el('div', { class: 'nos', 'aria-hidden': 'true' });
  const write = el('div', { class: 'editlines' }, numbers, field);
  const changes = el('div', { id: 'file-diff', role: 'region', 'aria-label': 'Changes', tabindex: '0', hidden: true });
  const total = el('span', { class: 'mono', id: 'file-tally' });
  const toEdit = el('button', { type: 'button', id: 'show-edit', 'aria-pressed': 'true' }, 'Edit');
  const toChanges = el('button', { type: 'button', id: 'show-changes', 'aria-pressed': 'false' }, 'Changes', total);
  const side = el('span', { class: 'editside', id: 'edit-side' },
    el('span', { class: 'fromto' }, el('span', { class: 'chip old' }, `v${d.n}`), icon('go', 14), el('span', { class: 'chip' }, next)),
    el('span', { class: 'seg quiet', role: 'group', 'aria-label': 'Edit or see the changes' }, toEdit, toChanges));
  const note = el('div', { id: 'file-note', hidden: true });
  const message = el('input', { type: 'text', id: 'file-message', maxlength: 500, autocomplete: 'off', placeholder: 'What changed (optional)', 'aria-label': 'What changed (optional)' });
  const words = el('span', {}, `Pin ${next}`);
  const pin = el('button', { type: 'submit', class: 'pin', id: 'file-pin', disabled: true }, icon('mk', 20), words);
  const cancel = el('button', { type: 'button', class: 'ghost strong', id: 'file-cancel', onclick: () => leave(shut) }, 'Cancel');
  const form = el('form', { id: 'file-form', onsubmit: (ev) => { ev.preventDefault(); publish(); } }, note,
    el('div', { class: 'editrow' }, message, branch ? el('span', { class: 'mono onbranch', title: 'The branch this version goes on' }, icon('branch', 16), el('span', { class: 'name' }, branch)) : null, cancel, pin));
  const editor = el('div', { id: 'editor' }, write, changes, form);

  // --- Notes ------------------------------------------------------------------------------

  const say = (id, title, text2, buttons = []) => { note.hidden = false; note.dataset.note = id; note.replaceChildren(alertBox(title, text2, buttons)); };
  const quiet = (id) => { if (!id || note.dataset.note === id) { note.hidden = true; delete note.dataset.note; note.replaceChildren(); } };

  /// Leave the editor, or the page: with changes, only after one question.
  function leave(go) {
    if (busy) return;
    if (!changed()) { go(); return; }
    say('leave', 'Leave without pinning?', 'What you changed here is kept nowhere else.', [button('Leave', () => { done = true; go(); }, 'leave-edit'), button('Keep editing', () => { quiet('leave'); field.focus(); }, 'keep-editing')]);
    $('#leave-edit').focus();
  }
  const closing = (ev) => { if (changed() || busy) ev.preventDefault(); };
  // A link on the page asks here; closing the tab leaves only the browser to.
  const going = (ev) => {
    const a = ev.target.closest?.('a[href]');
    if (!a || a.target || ev.button || ev.ctrlKey || ev.metaKey || ev.shiftKey || ev.altKey || (!changed() && !busy)) return;
    ev.preventDefault();
    leave(() => { location.href = a.href; });
  };
  document.addEventListener('click', going, true);
  // Another branch, or the way back: a new address on the same page.
  const here = location.href;
  const moving = (ev) => {
    if (!changed() && !busy) return;
    const to = location.href;
    if (to === here) return;
    ev.stopImmediatePropagation();
    history.replaceState(null, '', here);
    leave(() => { location.href = to; });
  };
  window.addEventListener('beforeunload', closing);
  window.addEventListener('hashchange', moving, true);
  function shut() {
    done = true;
    window.removeEventListener('beforeunload', closing);
    window.removeEventListener('hashchange', moving, true);
    document.removeEventListener('click', going, true);
    delete root.dataset.editing;
    editor.remove();
    side.remove();
    back();
  }

  // --- While typing --------------------------------------------------------------------------

  let rows = 0;
  function measure() {
    let n = 1;
    for (let i = field.value.indexOf('\n'); i >= 0; i = field.value.indexOf('\n', i + 1)) n++;
    if (n === rows) return;
    rows = n;
    field.rows = n;
    numbers.textContent = Array.from({ length: n }, (_, i) => i + 1).join('\n');
  }
  const label = () => { words.textContent = hits.length && dismissed !== field.value ? 'Pin anyway' : `Pin ${next}`; };

  function check() {
    if (busy || done) return;
    diff = field.value === base ? [] : K.line_diff(base, field.value);
    total.textContent = tally(diff);
    if (!changes.hidden) drawDiff(changes, diff);
    if (note.dataset.note === 'leave' && !changed()) quiet('leave');
    const n = bytesOf(now());
    if (n > TEXT_MAX) {
      hits = [];
      const long = tooLongWords(n, 'Remove something, or change the file on your computer.');
      say('limit', long.title, long.words);
      pin.disabled = true;
      label();
      return;
    }
    quiet('limit');
    pin.disabled = !changed();
    // As in a new version of a text pin: what the whole text holds.
    hits = changed() ? K.scan_secrets(field.value) : [];
    if (hits.length && dismissed !== field.value) {
      say('secret', ...secretWords(hits), [button('Dismiss', () => { dismissed = field.value; quiet('secret'); label(); field.focus(); }, 'dismiss')]);
    } else quiet('secret');
    label();
  }
  let later = 0;
  field.addEventListener('input', () => {
    measure();
    pin.disabled = !changed();
    clearTimeout(later);
    later = setTimeout(check, field.value.length > 200000 ? 600 : 150);
  });
  field.addEventListener('paste', (ev) => {
    const got = ev.clipboardData.getData('text/plain');
    if (got.length <= TEXT_MAX) return;
    ev.preventDefault();
    const long = tooLongWords(bytesOf(got), 'Change the file on your computer instead.');
    say('limit', long.title, long.words);
  });

  function flip(on) {
    toEdit.setAttribute('aria-pressed', String(!on));
    toChanges.setAttribute('aria-pressed', String(on));
    write.hidden = on;
    changes.hidden = !on;
    clearTimeout(later);
    check();
    if (on) drawDiff(changes, diff); else field.focus();
  }
  toEdit.addEventListener('click', () => flip(false));
  toChanges.addEventListener('click', () => flip(true));

  // --- Pinning ----------------------------------------------------------------------------------

  async function publish() {
    if (busy || pin.disabled) return;
    // A secret found only now is shown before anything is sent.
    const warned = note.dataset.note === 'secret';
    clearTimeout(later);
    check();
    if (pin.disabled || (!warned && note.dataset.note === 'secret')) return;
    busy = true;
    for (const x of [field, message]) x.readOnly = true;
    for (const x of [pin, cancel]) x.disabled = true;
    words.textContent = 'Pinning…';
    try {
      const p = await kunai.editFile({ index, full: view.full, base: d.version, path, text: now(), author: await author(), message: message.value, git: !!branch });
      done = true;
      busy = false;
      window.removeEventListener('hashchange', moving, true);
      show(d, location.hash, { path, n: p.n, branch });
    } catch (e) {
      busy = false;
      for (const x of [field, message]) x.readOnly = false;
      for (const x of [pin, cancel]) x.disabled = false;
      label();
      if (e.moved) {
        say('moved', 'There is a newer version', `${movedOn(branch, e)} Nothing was pinned, and your draft is still here. Copy it, and put it into the latest version.`,
          [button('Copy my draft', async (ev) => { const b = ev.currentTarget; b.textContent = (await copy(now())) ? 'Copied' : 'Copy failed'; }, 'copy-draft'),
            latest(d)]);
        pin.disabled = true;
      } else say('failed', 'Not pinned', `${e.message}.`);
    }
  }
  editor.addEventListener('keydown', (ev) => { if (ev.key === 'Enter' && (ev.ctrlKey || ev.metaKey)) { ev.preventDefault(); publish(); } });

  measure();
  check();
  root.dataset.editing = 'true';
  $('#at-path').after(editor);
  $('#crumbs').append(side);
  field.focus({ preventScroll: true });
  field.setSelectionRange(0, 0);
}
