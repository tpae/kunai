// The panels over an own pin or somebody's link: sharing in one sentence and
// the links there are, the clone command, and keeping a link one was given.
import * as kunai from './kunai.js';
import * as book from './book.js';
import { $, $$, el, copy, flash, size, span, secretsIn, slots } from './ui.js';
import { open, close, update, opened, tell } from './line.js';
import { kindly, said } from './refs.js';

const utc = (ts) => `${new Date(ts * 1000).toISOString().slice(0, 16).replace('T', ' ')} UTC`;

/// The one sentence that sharing is, for a translator to move about whole.
const SENTENCE = 'Whoever has this link can read {what} until {when}.';
/// The times that a press on the second slot goes through, how each reads
/// in it, and how it is said once the link is there.
const ENDS = [
  [3600, '1 hour from now', 'It ends in 1 hour'],
  [86400, '1 day from now', 'It ends in 1 day'],
  [7 * 86400, '7 days from now', 'It ends in 7 days'],
  [null, 'you end it', 'It works until you end it'],
];
const WEEK = 2;

let left = null;
/// What was to be said after the page that a lock-out loads.
try { left = sessionStorage.getItem('kunai-note'); sessionStorage.removeItem('kunai-note'); } catch (_) { /* nothing was left */ }
export const waiting = () => !!left;

/// `c` is what the page has open: see read.js.
/// `atOnce`: the button was pressed already, on the page.
export async function sharePanel(c, atOnce = false) {
  const { index, names, view, d, version, old, path } = c;
  const inView = path.split('/').pop();
  let ends = WEEK;
  let whole = !path;
  let anyway = false;
  let made = null; // the link just made: the button copies it again
  let rows = [];

  // --- The sentence -----------------------------------------------------------------

  const what = el('button', { type: 'button', id: 'link-what', disabled: !path, onclick: () => { whole = !whole; words(); terms(); } });
  const when = el('button', { type: 'button', id: 'link-ends', onclick: () => { ends = (ends + 1) % ENDS.length; words(); terms(); } });
  function words() {
    what.textContent = whole ? 'the whole pin' : c.kind === 'dir' ? `${inView}/` : inView;
    what.dataset.value = whole ? '' : path;
    when.textContent = ENDS[ends][1];
    when.dataset.value = ENDS[ends][0] ?? '';
    when.setAttribute('aria-label', `${ENDS[ends][1]}. Press to change when it ends`);
  }
  const FIXED = 'only';
  /// What the link follows: the branch in view, a tag, or this very version.
  function follows() {
    const option = (value, text, on) => el('option', { value, selected: on }, text);
    const group = (label, some) => (some.length ? el('optgroup', { label }, ...some) : null);
    const main = view.full === names.default;
    const branch = !view.full.startsWith('refs/tags/');
    return [el('label', { class: 'fieldname', for: 'link-follows' }, 'What it follows'), el('select', { id: 'link-follows', class: 'field', onchange: terms },
      group(branch ? 'The branch in view' : 'The tag in view', [option(main ? '' : view.full, `${said(view.full)}${main ? ', the default branch' : ''}`, !old)]),
      group('One version', [option(FIXED, `v${d.n}, exactly as it is`, old)]),
      group('Tags', names.tags.filter((r) => r.full !== view.full).map((r) => option(r.full, r.name))))];
  }
  /// The terms are others now: a link made before is not the one meant.
  function terms() {
    anyway = false;
    made = null;
    $('#share-secrets')?.remove();
    $('#made-link')?.remove();
    problem.textContent = '';
    button();
  }
  const problem = el('p', { class: 'strong', id: 'link-problem', role: 'alert' });
  const button = (label, disabled) => update({ acts: [{ id: 'make-link', label: label || (anyway ? 'Share anyway' : 'Copy link'), main: true, disabled, run: make }] }, 'share');

  const list = el('ul', { id: 'links' });
  const cap = el('span', { id: 'link-count' });
  const note = el('p', { class: 'quiet', id: 'links-note', role: 'status', hidden: true });
  const say = (text) => { note.textContent = text; note.hidden = !text; };
  const none = el('p', { class: 'quiet', id: 'links-none', hidden: true }, 'Nobody else can open this pin. A share link lets whoever has it read what it covers.');
  words();
  const tick = el('input', { type: 'checkbox', id: 'link-window', onchange: terms });
  open('share', {
    label: `Share ${d.name}`, focus: when,
    body: [
      el('div', { class: 'pad', id: 'link-form' },
        el('p', { class: 'sentence' }, ...slots(SENTENCE, { what, when })),
        el('label', { class: 'check' }, tick, el('span', {}, 'And it ends 10 minutes after it is first opened.')),
        ...(view ? follows() : []),
        el('label', { class: 'fieldname', for: 'link-label' }, 'Label, which only you can read'),
        el('input', { type: 'text', class: 'field', id: 'link-label', maxlength: 100, autocomplete: 'off', placeholder: 'Who is it for?', oninput: () => { if (made) terms(); } }),
        old && !view ? el('p', { class: 'small', id: 'link-old' }, `This link will show v${d.n} only. To share the latest version, go back to it first.`) : null,
        problem),
      el('section', { 'aria-label': 'Links' }, note, none, list, el('p', { class: 'quiet', id: 'link-room', hidden: true }, cap)),
    ],
    state: { icon: 'link', text: `Share ${d.name}`, acts: [] },
  });
  button();

  // --- Making one ------------------------------------------------------------------------

  /// The version the link would show now, ready to be shared, and how. The
  /// one in view needs nothing more, so that the link can be copied at once.
  async function target(covers) {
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
  }

  async function make() {
    if (made) { button((await copy(made)) ? 'Copied' : 'Copy failed'); return; }
    problem.textContent = '';
    const covers = whole ? '' : path;
    try {
      button(undefined, true);
      const to = await target(covers);
      const found = to.version.findings(covers);
      if (found.length && !anyway) {
        anyway = true;
        $('#link-form').prepend(secretsIn(found));
        $('#panel').scrollTop = 0;
        button();
        $('#make-link').focus();
        return;
      }
      const l = kunai.share(to.version, covers, { label: $('#link-label').value.trim(), expires: ENDS[ends][0], window: tick.checked ? 600 : null, ...to.terms });
      const copied = copy(l.link);
      await l.made;
      const good = await copied;
      if (opened() !== 'share') return;
      made = l.link;
      $('#share-secrets')?.remove();
      $('#made-link')?.remove();
      $('#link-form').append(el('div', { id: 'made-link', class: 'pad-top' }, el('span', { id: 'made-text' }, l.link), el('p', { class: 'small' }, 'This is the only time it is shown.')));
      const how = `${good ? 'Link copied. ' : ''}${ENDS[ends][2]}.`;
      update({ text: how, icon: 'check' }, 'share');
      button(good ? 'Copied' : 'Copy');
      $('#make-link').focus();
      tell(how);
      await refresh();
      if (to.added) say(`kunai added a commit of its own to ${kindly(to.terms.follow)}: v${to.added}, with the same files under the keys this pin has since it was re-keyed.`);
    } catch (e) {
      button();
      problem.textContent = `No link was made: ${e.message}`;
    }
  }

  // --- The links there are ------------------------------------------------------------------

  async function refresh() {
    try {
      const { links, limit } = await kunai.shareLinks(index);
      rows = links;
      cap.textContent = limit === null ? String(rows.length) : `${rows.length} of ${limit}`;
      $('#link-room').replaceChildren(cap, limit === null ? ' links to this pin.' : ' links to this pin that there can be.');
      $('#link-room').hidden = !rows.length;
      none.hidden = rows.length > 0;
      list.replaceChildren(...rows.map(row));
    } catch (e) {
      say(`The share links could not be read: ${e.message}`);
    }
  }

  function row(l) {
    const t = kunai.now();
    const covers = l.path || 'The whole pin';
    const at = l.version ? $$('#history li').find((li) => li.dataset.cid === l.version) : null;
    const only = l.version ? `${at ? `v${at.dataset.n}` : 'one version'} only` : l.follows ? kindly(l.follows) : null;
    const until = l.ends ? `ends in ${span(l.ends - t + 59)}` : 'no end';
    const window = l.window && !l.first_used ? `, or ${span(l.window)} after it is first opened` : '';
    const used = l.last_used ? `last used ${t - l.last_used < 60 ? 'just now' : `${span(t - l.last_used)} ago`}` : 'not opened yet';
    const name = l.label || `Link ${l.short}`;
    const li = el('li', { class: 'linkrow', 'data-id': l.id, 'data-short': l.short },
      el('span', { class: 'label' }, name), el('span', { class: 'state ends', title: l.ends ? utc(l.ends) : null }, until + window),
      el('button', { type: 'button', class: 'under revoke', 'aria-label': `End ${name}`, onclick: () => sure(li,
        'This link stops working for everybody. Whoever opened it may have kept what they read, and a key they kept still opens this part of the pin wherever its encrypted blocks are.',
        'End the link', 'really-revoke', async () => {
          await kunai.unshare(index, l.id);
          await refresh();
          say('Ended. That link no longer opens anything.');
          tell(note.textContent);
          when.focus();
        }) }, 'End it'),
      el('div', { class: 'more' }, el('span', { class: 'covers' }, [covers, only].filter(Boolean).join(', ')), el('span', { class: 'used' }, used),
        el('button', { type: 'button', class: 'under lockout', 'aria-label': `Lock out past readers of ${covers}`, onclick: () => lockOut(l, li) }, 'Lock out past readers')));
    return li;
  }

  /// Re-key what a link covers. Said before: what it does, what it costs,
  /// which links end, and what it does not undo.
  function lockOut(l, li) {
    const of = l.path || 'the whole pin';
    const all = rows.filter((x) => kunai.K.rekey_ends(x.path, l.path)).length;
    const above = rows.filter((x) => !kunai.K.rekey_ends(x.path, l.path) && kunai.K.rekey_ends(l.path, x.path) && !x.version).map((x) => `“${x.label || `Link ${x.short}`}”`);
    const cost = el('span', { id: 'lock-size' }, 'everything under it');
    sure(li, ['From the next version on, a key somebody kept opens nothing of ', el('b', {}, of), ': up to ', cost, ` is uploaded again, and the ${all === 1 ? 'link to it ends' : `${all} links to it end`}. Versions already published stay readable with the old key.`],
      'Lock them out', 'really-lock', async (b) => {
        const { n } = await kunai.rekey(index, l.path, (done, total) => { if (total) b.textContent = `Sealing ${done} of ${total}…`; });
        const go = above.length ? ` ${above.join(', ')} still ${above.length === 1 ? 'opens' : 'open'} it, being for a folder above.` : '';
        left = `v${n} seals ${of} under new keys. kunai added it, a commit of its own with the same files. Links made from now on open it from v${n} on.${go}`;
        close();
        await c.reload(old ? `/p/${d.pin}` : null);
      });
    kunai.resolvePath(version, l.path).then(({ result }) => { if (result) cost.textContent = size(result.entry.size); }).catch(() => {});
  }

  if (left) { say(left); left = null; }
  if (atOnce) await make();
  await refresh();
  if (opened() === 'share') $('#panel').dataset.loaded = 'true';
}

/// One question at a time, under the row it is about.
function sure(li, text, label, id, run) {
  $('#ask')?.remove();
  const back = document.activeElement;
  const problem = el('p', { class: 'strong', role: 'alert' });
  const shut = () => { box.remove(); if (back?.isConnected) back.focus(); };
  const box = el('div', { class: 'confirm', id: 'ask', role: 'group', 'aria-label': 'Are you sure?' }, el('p', { role: 'alert' }, ...[text].flat()),
    el('div', { class: 'acts' }, el('button', { type: 'button', class: 'act main', id, onclick: async (ev) => {
      const b = ev.currentTarget;
      b.disabled = true;
      try { await run(b); box.remove(); } catch (e) { problem.textContent = `Not done: ${e.message}`; b.disabled = false; b.textContent = label; }
    } }, label), el('button', { type: 'button', class: 'act', onclick: shut }, 'Keep it')), problem);
  li.append(box);
  $('button', box).focus();
}

// --- Clone ------------------------------------------------------------------------------------

/// `url` is the git address of the pin: with its owner's key, or a link.
export function clonePanel({ name, url, owner }) {
  const line = `git clone ${url}`;
  open('clone', {
    label: `Clone ${name}`, focus: '#copy-clone',
    body: el('div', { class: 'pad' }, el('h2', { class: 'cap' }, 'With git'), el('code', { class: 'command', id: 'clone-line', tabindex: '0' }, line),
      owner ? el('p', { class: 'small' }, 'This address opens with your key. Anyone else clones with a share link.') : null,
      el('h2', { class: 'cap' }, 'First time? Install the CLI once'), el('code', { class: 'command dimmer', id: 'install-line', tabindex: '0' }, document.body.dataset.install),
      el('p', { class: 'small' }, el('a', { href: '/cli' }, 'How it works'))),
    state: { icon: 'term', text: `Clone ${name}`, acts: [{ id: 'copy-clone', label: 'Copy', main: true, run: async () => { const good = await copy(line); flash($('#copy-clone'), good ? 'Copied' : 'Copy failed'); tell(good ? 'Copied' : 'Copy failed'); } }] },
  });
}

// --- Keeping a link -----------------------------------------------------------------------------

/// A reader keeps this link, under a name of their own. It is a secret of
/// whoever made it: it goes into the account pin, sealed, and nowhere else.
export function savePanel({ name, link, done }) {
  const s = book.savedAt(link);
  const problem = el('p', { class: 'strong', role: 'alert' });
  const field = el('input', { type: 'text', class: 'field', id: 'save-name', maxlength: 200, autocomplete: 'off' });
  field.value = s ? s.name : name || 'Untitled';
  const act = (op) => async (ev) => {
    ev?.preventDefault();
    try {
      await kunai.ensureSeed();
      const { words, ...change } = op();
      await book.change(change);
      close();
      done();
      tell(words);
    } catch (e) { problem.textContent = e.message; }
  };
  const keep = act(() => ({ op: 'save', link, name: field.value, at: kunai.now(), words: 'Saved' }));
  open('save', {
    label: 'Save this link', focus: field,
    body: el('form', { class: 'pad', id: 'save-form', onsubmit: keep }, el('label', { class: 'fieldname', for: 'save-name' }, 'Saved as'), field,
      el('p', { class: 'small pad-top' }, 'It is kept encrypted with your own list of pins. Whoever made the link can still end it.'), problem),
    state: { icon: 'star', text: s ? 'Saved' : 'Save this link', acts: [s ? { id: 'forget-it', label: 'Remove', run: act(() => ({ op: 'forget', link, at: kunai.now(), words: 'Removed' })) } : null, { id: 'save-it', label: 'Save', main: true, run: keep }] },
  });
  field.select();
}
