// One file of a repository, edited where it is read. A save is one commit on
// the branch in view, made, sealed and signed in this browser (SPEC.md,
// "Editing a file"). The line is the save bar.
import * as kunai from './kunai.js';
import { $, el, copy, size, human, limits, planName, diffRows, plusMinus, short } from './ui.js';
import * as book from './book.js';
import { rest, ask, close, opened, note, tell } from './line.js';

/// What a text may have, as for a pin of one text.
export const EDIT_MAX = 1024 * 1024 - 64;

/// The text as it is edited and the bytes it came from, or null for a file
/// that a text area would change by itself: one that is not UTF-8, or whose
/// lines do not all end the same way.
export function draftOf(bytes) {
  if (bytes.length > EDIT_MAX || bytes.includes(0)) return null;
  let text;
  try { text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes); } catch (_) { return null; }
  const pairs = text.split('\r\n').length - 1;
  if (text.split('\r').length - 1 !== pairs || (pairs && text.split('\n').length - 1 !== pairs)) return null;
  return { text: text.replaceAll('\r\n', '\n'), crlf: pairs > 0 };
}

/// Edit the file in view. `landed(p)` hears of the new version, `done()`
/// draws the line of the page again, `go(href)` opens another place in the pin.
export async function editFile(c, { landed, done, go }) {
  const K = kunai.K;
  const root = document.documentElement;
  const from = draftOf(await c.file.read());
  if (!from || root.dataset.editing) return;
  await book.isOpen();
  // As git writes it: these signs end a name there.
  const author = (book.seen()?.profile?.name || '').replace(/[<>\x00-\x1f]/g, '').trim() || short(c.pin);
  const next = (c.got.state.h.last ?? c.got.state.v.n) + 1;
  const box = $('#content');
  const read = [...box.children];
  const nos = el('div', { class: 'nos', 'aria-hidden': 'true' });
  const text = el('textarea', { class: 'edit-text', id: 'edit-text', wrap: 'off', spellcheck: 'false', autocapitalize: 'off', autocomplete: 'off', 'aria-label': `The text of ${c.file.name}` });
  text.value = from.text;
  const page = el('div', { class: 'edit' }, nos, text);
  const changes = el('div', { id: 'edit-changes', hidden: true });
  let message = '';
  let view = 'write';
  let busy = false;
  let stopped = '';
  let diff = [];
  let lines = -1;
  let dismissed = null;

  const changed = () => text.value !== from.text;
  const bytes = () => new TextEncoder().encode(from.crlf ? text.value.replaceAll('\n', '\r\n') : text.value);

  function line() {
    const words = plusMinus(diff);
    rest({ name: 'edit', icon: 'pen', pre: [`v${c.n} → v${next}`, el('span', { class: 'less' }, words ? `  ${words}` : '')],
      input: { id: 'edit-message', label: 'What changed (optional)', holder: 'What changed (optional)', value: message, max: 500, typed: (v) => { message = v; }, enter: () => { if (changed()) save(); } },
      acts: [{ id: 'edit-view', label: view === 'write' ? 'Changes' : 'Edit', disabled: busy || (view === 'write' && !changed()), run: () => look(view === 'write' ? 'changes' : 'write') },
        { id: 'edit-pin', label: busy ? 'Pinning…' : `Pin v${next}`, main: true, disabled: busy || !changed(), run: () => save() }],
      esc: () => leave(null), escName: 'Stop editing' });
  }

  function measure() {
    const n = text.value.split('\n').length;
    if (n === lines) return;
    lines = n;
    nos.textContent = Array.from({ length: n }, (_, i) => i + 1).join('\n');
    text.style.height = `calc(${n} * var(--row) + 24px)`;
  }

  let later = 0;
  function typed() {
    measure();
    if (stopped) { stopped = ''; if (['edit-secret', 'edit-limit', 'edit-failed'].includes(opened())) close(false); }
    clearTimeout(later);
    // A line of one's own appears at once; what changed is counted after it.
    later = setTimeout(() => { diff = changed() ? K.line_diff(from.text, text.value) : []; line(); }, text.value.length > 100000 ? 400 : 60);
    if (!changed() === !$('#edit-pin')?.disabled) line();
  }

  function look(to) {
    view = to;
    clearTimeout(later);
    diff = changed() ? K.line_diff(from.text, text.value) : [];
    page.hidden = to !== 'write';
    changes.hidden = to === 'write';
    if (to !== 'write') { changes.replaceChildren(diffRows(diff) || el('p', { class: 'none' }, 'No changes yet.')); }
    line();
    if (to === 'write') text.focus({ preventScroll: true }); else $('#edit-view').focus();
  }

  /// A panel above the line that says why it is not pinned.
  function say(id, title, words, acts) {
    stopped = id;
    ask(id, { label: title, title, icon: 'alert', words, acts: [...acts, ...(acts.some((a) => a.main) ? [] : [{ id: 'edit-back', label: 'Keep writing', main: true, run: back }])] });
  }
  const back = () => { close(false); if (view === 'write') text.focus({ preventScroll: true }); else look('write'); };

  async function save() {
    if (busy || !changed()) return;
    const data = bytes();
    const most = limits().file_size;
    if (most && data.length > most) {
      say('edit-limit', `This is over the ${planName().toLowerCase()} limit`, [`This file is ${size(data.length)} and the ${planName().toLowerCase()} plan holds ${human(most)} in one file. Remove something, or get more room.`], [{ id: 'see-plans', label: 'See plans', main: true, run: () => window.open('/plans', '_blank', 'noopener') }]);
      return;
    }
    if (data.length > EDIT_MAX) {
      say('edit-limit', 'This is too long to edit here', [`It is ${size(data.length)}, and the page edits texts of up to ${human(1 << 20)}. Remove something, or push it with git.`], []);
      return;
    }
    const hits = K.scan_secrets(text.value);
    const all = text.value.split('\n');
    const secrets = hits.map((h) => `${h.kind} ${all[h.line - 1]}`).join('\n');
    if (hits.length && dismissed !== secrets) {
      say('edit-secret', hits.length === 1 ? `Line ${hits[0].line} looks like a secret key` : `${hits.length} lines look like secret keys`,
        [`${hits.length === 1 ? `It looks like: ${hits[0].kind}.` : `${hits.slice(0, 5).map((h) => `Line ${h.line}: ${h.kind}`).join('. ')}.`} Take it out before you pin: every version is kept until you unpin it, and whoever reads it may keep a copy.`],
        [{ id: 'edit-back', label: 'Keep writing', run: back }, { id: 'edit-anyway', label: 'Pin anyway', main: true, run: () => { dismissed = secrets; close(false); save(); } }]);
      return;
    }
    busy = true;
    text.readOnly = true;
    line();
    tell('Pinning');
    try {
      const p = await kunai.commitFile(c.index, { full: c.view.full, at: c.cid, path: c.path, data, message, author });
      stop();
      landed({ pin: c.pin, n: p.n, was: c.n, path: c.path, branch: c.view.name });
      await go(null);
    } catch (e) {
      busy = false;
      text.readOnly = false;
      line();
      if (e.moved) {
        say('edit-moved', `${c.view.name} has moved`, [`Somebody pinned to it while you were editing, with git or in another window. Nothing was changed. Your draft is still here: copy it, open the newest version, and put your change into that.`],
          [{ id: 'edit-copy', label: 'Copy the draft', main: true, run: async () => { const good = await copy(text.value); $('#ask-problem').textContent = good ? 'Copied.' : 'It could not be copied: select it in the page instead.'; } },
            { id: 'edit-newest', label: 'Open the newest', run: () => { stop(); go(null); } }]);
      } else say('edit-failed', 'Not pinned', [`${e.message}. Your draft is still here.`], [{ id: 'edit-again', label: 'Try again', main: true, run: () => { close(false); save(); } }]);
    }
  }

  /// Out of the editor, to `href` or back to the file.
  function leave(href) {
    if (busy) return;
    const away = () => { stop(); if (href) go(href); else { done(); $('#edit-file')?.focus(); } };
    if (!changed()) { away(); return; }
    ask('leave', { label: 'Leave without pinning?', icon: 'pen', words: ['What you changed is not pinned, and nothing of it is kept.'], acts: [{ id: 'leave-it', label: 'Leave it', run: () => { close(false); away(); } }, { id: 'edit-back', label: 'Keep writing', main: true, run: back }] });
  }
  /// The browser went elsewhere in the pin: stay until that is answered.
  c.leave = (shown) => {
    const href = location.href;
    history.pushState(null, '', shown);
    leave(href);
  };

  const unload = (ev) => { if (changed() || busy) ev.preventDefault(); };
  const keys = (ev) => { if ((ev.ctrlKey || ev.metaKey) && (ev.key === 'Enter' || ev.key.toLowerCase() === 's')) { ev.preventDefault(); if (!opened()) save(); } };
  const working = ({ detail: on }) => note(on ? 'This instance asks your device for a little computing first.' : `By ${author}`);
  function stop() {
    clearTimeout(later);
    delete root.dataset.editing;
    removeEventListener('beforeunload', unload);
    document.removeEventListener('keydown', keys);
    document.removeEventListener('kunai-work', working);
    close(false);
    note();
    page.remove();
    changes.remove();
    for (const x of read) x.hidden = false;
  }

  root.dataset.editing = 'true';
  addEventListener('beforeunload', unload);
  document.addEventListener('keydown', keys);
  document.addEventListener('kunai-work', working);
  text.addEventListener('input', typed);
  for (const x of read) x.hidden = true;
  box.append(page, changes);
  measure();
  line();
  note(`By ${author}`);
  text.focus({ preventScroll: true });
  text.setSelectionRange(0, 0);
}
