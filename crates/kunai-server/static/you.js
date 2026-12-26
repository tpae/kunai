// Signing in, the account, and your pins as a page of their own.
import * as kunai from './kunai.js';
import { $, $$, el, copy, flash, short, human, count, day, save, planName } from './ui.js';
import { rest, ask, close, tell, isLight, switchTheme } from './line.js';
import { phraseIn, phraseFrom } from './phrase.js';
import * as book from './book.js';
import { pinRows } from './rows.js';

function say(msg, bad) {
  const s = $('#key-status');
  s.textContent = msg;
  s.dataset.state = bad ? 'bad' : 'ok';
}

/// What the browser says when a passkey prompt is closed is about its
/// specification; say what happened.
function passkeyError(e) {
  if (e.name === 'NotAllowedError' || e.name === 'AbortError') return 'The passkey was not used. Nothing changed.';
  if (e.name === 'InvalidStateError') return 'This device or security key already has a passkey for this account. Add the second one on another.';
  // The words of kunai's own checks, without the kind of error before them.
  const said = e.message.replace(/^invalid encoding: /, '');
  return said[0].toUpperCase() + said.slice(1);
}

const saveKeyFile = async () => save(`${await kunai.exportSeed()}\n`, 'kunai-key.txt', 'text/plain');

// --- /signin -------------------------------------------------------------------------

export async function signinPage() {
  const alt = $('#keyfile-go');
  const choice = $('#passkey-choice');
  const file = $('#seed-import');
  await kunai.ready;
  const o = await kunai.ownership();

  const done = (n) => {
    say(n ? `Signed in. ${count(n, 'pin')} found.` : 'Signed in. Nothing is pinned with this key yet.');
    location.href = n ? '/pins' : '/';
  };
  /// The line, with the main button for where one stands.
  const line = (label, run, href) => rest({ name: 'signin', icon: 'key', text: location.host, acts: [
    { id: 'phrase-go', label: 'Recovery phrase', run: () => phraseFrom($('#phrase-box'), (words, b) => busy(b, async () => done((await kunai.importSeed(words)).pins))) },
    label ? { id: 'passkey-go', label, main: true, run, href } : null] });
  // A list that is missing is found again from the key, which takes a while.
  document.addEventListener('book-changed', () => { if (book.state.phase === 'rebuilding') say(`Your list of pins is missing here. Looking for your pins${book.state.found ? `: ${book.state.found} found` : ''}…`); });
  const busy = async (button, work) => {
    if (button) button.disabled = true;
    try { await work(); } catch (e) { say(passkeyError(e), true); }
    if (button?.isConnected) button.disabled = false;
  };
  const use = async () => done((await kunai.passkeyRestore()).pins);
  const create = async () => {
    await kunai.passkeyCreate();
    say('Your key is kept with your passkey. Sign in with it on any device.');
    choice.hidden = true;
    line('New pin', () => { location.href = '/'; }, '/');
    $('#passkey-go').focus();
  };
  const other = (id, label, run) => { choice.replaceChildren(el('button', { class: 'act', type: 'button', id, onclick: (ev) => busy(ev.currentTarget, run) }, label)); choice.hidden = false; };

  alt.addEventListener('click', () => file.click());
  file.addEventListener('change', async () => {
    const f = file.files[0];
    file.value = '';
    if (!f) return;
    await busy(alt, async () => {
      if (f.size > 4096) throw new Error('That is not a kunai key file.');
      done((await kunai.importSeed(await f.text())).pins);
    });
  });

  if (o.state === 'secured' || o.state === 'file') {
    say(o.state === 'secured' ? 'You are signed in with a passkey on this device.' : 'You are signed in on this device, and your key is kept outside it.');
  }
  if (!kunai.passkeySupported()) {
    say('This browser has no passkeys. Use a key file or a recovery phrase instead.');
    line(null);
  } else if (o.state === 'device' || o.state === 'file') {
    // This browser's key has no passkey yet: that is what signing in adds.
    $('#lead').textContent = o.pins
      ? `This browser holds the key to ${count(o.pins, 'pin')}. Add a passkey to reach ${o.pins === 1 ? 'it' : 'them'} from your other devices.`
      : 'This browser holds a key. Add a passkey to use it from your other devices.';
    line('Add a passkey', () => busy($('#passkey-go'), create));
    other('passkey-use', 'I already have a kunai passkey', use);
  } else if (o.state === 'secured') {
    line('Go to your pins', () => { location.href = '/pins'; }, '/pins');
  } else {
    line('Continue with a passkey', () => busy($('#passkey-go'), use));
    other('passkey-new', 'New here? Make a passkey', create);
  }
}

// --- /me -----------------------------------------------------------------------------

const OWNERSHIP = {
  none: 'You have not pinned anything from this browser yet, so there is no key.',
  device: 'Your key lives in this browser only. If its storage is cleared, nobody can edit or unpin your pins again.',
  file: 'Your key lives in this browser, and you keep it outside too.',
  secured: 'Your key is kept with a passkey. The same passkey opens it on your other devices.',
};

function planDetails(u) {
  const l = u.account.limits;
  const lim = (k) => (l[k] === null || l[k] === undefined ? 'no limit' : l[k].toLocaleString('en-US'));
  const rows = [
    ['Stored', `${human(u.bytes)} of ${human(u.max)}`],
    ['Pins linked to this account', String(u.account.usage.pins || 0)],
    ['One pin, all versions', human(l.live_bytes_per_pin)],
    ['One version', `${lim('files_per_version')} files, ${human(l.bytes_per_version)}`],
    ['Largest file', human(l.file_size)],
  ];
  return [
    el('dl', {}, ...rows.flatMap(([k, v]) => [el('dt', {}, k), el('dd', {}, v)])),
    u.missing ? el('p', {}, `${count(u.missing, 'pin')} not counted yet. Open this page again to count more.`) : null,
    u.account.read_only ? el('p', { class: 'strong' }, 'Over the limit: pins linked to this account take no new versions until you unpin something. Reading and unpinning still work.') : null,
    el('p', {}, 'Stored counts every pin made with this key. A pin is linked to the account only when you ask (kunai claim); the limits of one pin hold either way. ', el('a', { href: '/plans' }, 'See plans')),
  ];
}

/// How many ways lead back into the account when this browser is gone, and
/// what to do about too few. `again` shows the page anew.
async function showWays(again) {
  const w = await kunai.waysBack();
  const kinds = [w.passkeys.length ? count(w.passkeys.length, 'passkey') : null, w.phrase ? 'your recovery phrase' : null, w.file ? 'your key file' : null].filter(Boolean);
  const title = w.count === 0 ? 'No way back into this account' : `${count(w.count, 'way')} back into this account`;
  $('#ways').hidden = false;
  $('#ways').dataset.few = String(w.count < 2);
  $('#ways').dataset.count = String(w.count);
  const none = $('#ways-none');
  none.hidden = w.count > 1;
  none.replaceChildren(el('strong', {}, w.count ? 'One way back into this account' : title), w.count
    ? 'If you lose that and this browser, your pins cannot be edited or unpinned again. Add another.'
    : 'This browser holds the only copy of your key. If its storage is cleared or the device is lost, nobody can edit or unpin your pins again. Add a passkey or write down the recovery phrase.');
  $('#ways-words').textContent = [
    kinds.length ? `${kinds.join(', ').replace(/, ([^,]*)$/, ' and $1')}.`.replace(/^y/, 'Y') : null,
    w.phrase || w.file ? 'Whether you still have what you wrote down or saved, only you know.' : null,
    w.asked ? null : 'The instance did not say which passkeys there are, so there may be more.',
  ].filter(Boolean).join(' ');
  $('#ways-list').replaceChildren(...w.passkeys.map((p) => el('li', { class: 'setting', 'data-credential': p.credential },
    el('span', { class: 't' }, 'Passkey'), el('span', { class: 's' }, `${p.created ? `of ${day(p.created)}` : p.credential.slice(-4)}${p.here ? ', used in this browser' : ''}${p.unlisted ? '. Sign in with it once more to be able to remove it' : ''}`),
    p.unlisted ? null : el('button', { type: 'button', class: 'act small', 'aria-label': `Remove the passkey${p.created ? ` of ${day(p.created)}` : ''}`, onclick: (ev) => removing(ev.currentTarget, p, w, again) }, 'Remove'))));
  $('#passkey-setting .t').textContent = w.passkeys.length ? 'Another passkey' : 'Passkey';
  $('#phrase-setting .s').textContent = w.phrase ? '24 words, on paper' : '24 words to write on paper';
  $('#file-setting .s').textContent = w.file ? 'Saved from this browser' : 'Your key as a file, to keep where nobody else reads';
  rest({ ...lineOf(title), icon: w.count ? 'key' : 'alert' });
}

const lineOf = (text) => ({ name: 'you', icon: 'key', text, acts: [{ id: 'sign-out', label: 'Sign out', run: signOut }], slash: true });

async function signOut() {
  const o = await kunai.ownership();
  const only = o.state === 'device';
  ask('sign-out', {
    label: 'Sign out of this browser?', icon: 'key',
    words: [only ? 'This browser holds the only copy of your key. If you sign out now, nobody can edit or unpin your pins again, not even you. Save the key file or write down the recovery phrase first.'
      : 'Your pins stay up. Sign in again with your passkey, key file or recovery phrase.'],
    acts: [{ id: 'really-out', label: only ? 'Sign out anyway' : 'Sign out', main: !only, run: async () => { await kunai.signOut(); location.href = '/'; } },
      only ? { id: 'save-first', label: 'Save the key file', main: true, run: () => { close(); $('#seed-export').click(); } } : null].filter(Boolean),
  });
}

/// Ask before a passkey is removed, and once more when it is the last one.
function removing(b, p, w, again) {
  $('#removing')?.remove();
  const last = w.passkeys.length === 1;
  const close_ = () => { box.remove(); b.focus(); };
  const act = async (ev) => {
    ev.currentTarget.disabled = true;
    try {
      await kunai.passkeyRemove(p.credential);
      say('The passkey is removed. The instance no longer has the key that was sealed under it. Delete the passkey itself in your device or password manager.');
      await again();
    } catch (e) { say(e.message, true); close_(); }
  };
  const sure = () => {
    said.replaceChildren(el('strong', {}, 'This is the last passkey. Remove it all the same?'),
      el('p', {}, w.phrase || w.file ? `After this only ${w.phrase ? 'the recovery phrase you wrote down' : 'the key file you saved'} leads back into this account. Have you got it at hand?` : 'After this nothing leads back into this account but this browser.'));
    yes.replaceWith(el('button', { type: 'button', class: 'act', id: 'remove-last', onclick: act }, 'Remove the last passkey'));
    $('#keep-passkeys').focus();
  };
  const yes = el('button', { type: 'button', class: 'act', id: 'really-remove', onclick: last ? sure : act }, 'Remove');
  const said = el('div', { role: 'alert' }, el('strong', {}, `Remove the passkey${p.created ? ` of ${day(p.created)}` : ''}?`),
    el('p', {}, 'It will not sign anyone in any more. Do this when you lost the device it was on. Whoever used it before may still have the key: this does not change your key.'));
  const box = el('div', { class: 'below', id: 'removing' }, said, el('div', { class: 'acts' }, yes, el('button', { type: 'button', class: 'act main', id: 'keep-passkeys', onclick: close_ }, 'Keep it')));
  b.closest('li').append(box);
  $('button', box).focus();
}

export async function mePage() {
  await kunai.ready;
  const plan = $('#plan');
  const row = $('#plan-row');
  row.addEventListener('click', () => {
    plan.hidden = !plan.hidden;
    row.setAttribute('aria-expanded', String(!plan.hidden));
  });

  const form = $('#profile-form');
  const edit = $('#edit-profile');
  let picture; // undefined: as it is. Empty bytes: none.
  const inForm = $('.face', form);
  const showPicture = async () => {
    const got = picture === undefined ? await book.avatar() : picture.length ? { bytes: picture, type: '' } : null;
    const old = $('img', inForm);
    if (old) URL.revokeObjectURL(old.src);
    inForm.replaceChildren(got ? el('img', { alt: 'Your picture', src: URL.createObjectURL(new Blob([got.bytes], { type: got.type })) }) : el('span', { 'aria-hidden': 'true' }));
    $('#remove-picture').hidden = !got;
  };
  const problem = (words) => { $('#profile-status').textContent = words || ''; };
  const open = async (on) => {
    form.hidden = !on;
    edit.setAttribute('aria-expanded', String(on));
    problem();
    if (!on) { edit.focus(); return; }
    await book.isOpen();
    const p = book.seen()?.profile;
    $('#profile-name').value = p?.name || '';
    $('#profile-bio').value = p?.bio || '';
    picture = undefined;
    await showPicture();
    $('#profile-name').focus();
  };
  const op = () => ({ op: 'profile', name: $('#profile-name').value, bio: $('#profile-bio').value, ...(picture === undefined ? {} : { avatar: picture }), at: kunai.now() });
  edit.addEventListener('click', () => open(form.hidden));
  $('#cancel-profile').addEventListener('click', () => open(false));
  $('#choose-picture').addEventListener('click', () => $('#profile-picture').click());
  $('#remove-picture').addEventListener('click', async () => { picture = new Uint8Array(); await showPicture(); $('#choose-picture').focus(); });
  $('#profile-picture').addEventListener('change', async (ev) => {
    const f = ev.target.files[0];
    if (!f) return;
    const was = picture;
    // The size first: what is too large is not read.
    picture = f.size > 256 * 1024 ? null : new Uint8Array(await f.arrayBuffer());
    const bad = picture ? kunai.K.check_op(op()) : 'a picture is at most 256 kB';
    ev.target.value = '';
    problem(bad && `${bad[0].toUpperCase()}${bad.slice(1).replace(/^[^:]*: /, '')}.`);
    if (bad) picture = was; else await showPicture();
  });
  form.addEventListener('submit', async (ev) => {
    ev.preventDefault();
    try {
      await book.change(op());
      await open(false);
      showProfile();
    } catch (e) { problem(e.message); }
  });
  let face = null; // the picture as a URL of this page, and which one it is
  async function showProfile() {
    const p = book.seen()?.profile;
    const signed = !!(await kunai.getSeed());
    $('#title').textContent = p?.name || 'You';
    $('#lead').hidden = !p?.bio;
    $('#lead').textContent = p?.bio || '';
    $('#pin-count').textContent = signed ? count(book.seen()?.live || 0, 'pin') : 'None yet';
    const which = p?.avatar ? `${p.avatar} ${p.at}` : null;
    if (which === (face?.which ?? null)) return;
    const got = which && await book.avatar();
    if (face) URL.revokeObjectURL(face.url);
    face = got ? { which, url: URL.createObjectURL(new Blob([got.bytes], { type: got.type })) } : null;
    // A picture is only ever an <img> of bytes that are one.
    $('#me-picture').hidden = !face;
    $('#me-picture').replaceChildren(...(face ? [el('img', { alt: '', src: face.url })] : []));
  }
  document.addEventListener('book-changed', () => showProfile().catch(console.error));

  async function show() {
    const o = await kunai.ownership();
    const has = o.state !== 'none';
    $('#ownership').textContent = OWNERSHIP[o.state];
    $('#ownership').hidden = o.state === 'device'; // the warning says it
    edit.hidden = !has;
    await showProfile();
    $('#passkey-setting').hidden = !kunai.passkeySupported();
    $('#signin-row').hidden = has;
    $('#key-setting').hidden = !has;
    $('#plan-part').hidden = !has;
    if (!has) {
      $('#ways').hidden = true;
      $('#ways-none').hidden = true;
      $('#me-key').hidden = true;
      rest({ name: 'you', icon: 'key', text: 'No key in this browser', acts: [{ id: 'to-signin', label: 'Sign in', main: true, href: '/signin', run: () => { location.href = '/signin'; } }], slash: true });
      return;
    }
    await showWays(show);
    const key = kunai.K.account_id(await kunai.getSeed());
    $('#me-key').textContent = short(key);
    $('#me-key').hidden = false;
    $('#copy-key').dataset.key = key;
    $('#plan-name').textContent = planName();
    try {
      const u = await kunai.usage();
      $('#plan-name').textContent = planName(u.account.plan);
      $('#plan-pct').textContent = u.percent === null ? human(u.bytes) : `${human(u.bytes)} of ${human(u.max)}, ${u.percent}%`;
      plan.replaceChildren(...planDetails(u).filter(Boolean));
    } catch (e) {
      plan.replaceChildren(el('p', {}, `The plan and its usage could not be read: ${e.message}`));
    }
  }

  /// Pins that the instance keeps for a while only: once there is a way back
  /// into the account, they go into it.
  async function keepPins() {
    let all = [];
    try { all = JSON.parse(sessionStorage.getItem('kunai-keep') || '[]'); sessionStorage.removeItem('kunai-keep'); } catch (_) { /* nothing was left */ }
    const kept = [];
    let words = '';
    for (const k of all) {
      try { await kunai.claim(k.index); kept.push(k.name); } catch (e) { words += ` ${k.name} is still kept only until ${day(k.until)}: ${e.message}.`; }
    }
    if (kept.length) words = ` ${kept.length === 1 ? `${kept[0]} is` : `${count(kept.length, 'pin')} are`} in your account now, and ${kept.length === 1 ? 'stays' : 'stay'}.${words}`;
    return words;
  }

  $('#copy-key').addEventListener('click', async (ev) => {
    const b = ev.currentTarget;
    const good = await copy(b.dataset.key);
    flash(b, good ? 'Copied' : 'Copy failed');
    if (!good) $('#key-setting .s').textContent = b.dataset.key;
  });
  $('#passkey-create').addEventListener('click', async (ev) => {
    const b = ev.currentTarget;
    b.disabled = true;
    let bad = null;
    try { await kunai.passkeyCreate(); } catch (e) { bad = passkeyError(e); }
    b.disabled = false;
    say(bad || `Your key is kept with your passkey now.${await keepPins()}`, bad);
    await show();
  });
  $('#phrase-row').addEventListener('click', () => {
    const li = $('#phrase-setting');
    const old = $('#phrase-box');
    if (old) { old.remove(); return; }
    const box = el('div', { class: 'below framed', id: 'phrase-box' });
    li.append(box);
    phraseIn(box, async (kept) => {
      box.remove();
      if (kept) say(`Your recovery phrase is right. With it you can sign in on any device. Keep the paper where you keep other things that must not be lost.${await keepPins()}`);
      await show();
      $('#phrase-row').focus();
    });
  });
  $('#seed-export').addEventListener('click', async () => {
    await saveKeyFile();
    say(`Key file saved. Keep it secret: whoever has it controls every pin you made.${await keepPins()}`);
    await show();
  });
  const theme = () => { $('#theme-is').textContent = `${isLight() ? 'Light' : 'Dark'}${document.documentElement.dataset.theme === 'auto' ? ', as this device is set' : ''}`; };
  $('#theme').addEventListener('click', () => { switchTheme(); theme(); tell($('#theme-is').textContent); });
  matchMedia('(prefers-color-scheme:light)').addEventListener('change', theme);
  theme();
  await book.isOpen();
  await show();
}

// --- /pins ---------------------------------------------------------------------------

export async function pinsPage() {
  const words = () => $('#find')?.value || '';
  let rows = null;
  rest({ name: 'pins', icon: 'search', input: { id: 'find', label: 'Find a pin', holder: 'Find a pin', value: words(), typed: () => rows.show(), enter: () => { if (words().trim()) rows.first()?.click(); } },
    acts: [{ id: 'new', label: 'New', main: true, href: '/', run: () => { location.href = '/'; } }], slash: true });
  rows = pinRows(words);
  const phase = () => {
    const { trouble, phase: at, found } = book.state;
    $('#rebuilding').hidden = at !== 'rebuilding' && !trouble;
    $('#rebuilding').textContent = trouble ? `The last change to this list is only on this device: ${trouble}. It goes to your account when it can.` : `Your list of pins is missing here. Looking for your pins${found ? `: ${found} found` : ''}…`;
  };
  document.addEventListener('book-changed', phase);
  $('#types').addEventListener('click', (ev) => {
    const b = ev.target.closest('button');
    if (!b) return;
    for (const x of $$('#types button')) x.setAttribute('aria-pressed', String(x === b));
    rows.only(b.dataset.type);
  });
  await book.reach(20);
  phase();
  rows.show();
  await book.sync(true).catch((e) => console.warn(e)); // the page says so
}

// --- A link that is off -----------------------------------------------------------------

/// The page of a link that does not work. When it was kept, the list says
/// from now on that it ended.
export async function deadPage() {
  const token = location.pathname.match(/^\/s\/([^/]+)/)?.[1];
  // Other pages that only say something, such as "slow down" or "no such
  // file", say nothing about the link.
  if (!token || !$('#turned-off') || !(await kunai.getSeed())) return;
  await book.isOpen();
  const link = `${location.origin}/s/${token}`;
  const s = book.savedAt(link);
  if (!s) return;
  if (!s.ended) await book.change({ op: 'ended', link, at: kunai.now() });
  $('#lead').after(el('p', { class: 'words', id: 'was-saved' }, 'You saved it as ', el('b', {}, s.name), '.'));
}
