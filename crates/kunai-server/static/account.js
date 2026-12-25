// Signing in, the account page, and your pins as a page of their own.
import * as kunai from './kunai.js';
import { $, $$, el, icon, copy, flash, short, human, count, day, save, planName } from './ui.js';
import { phraseIn, phraseFrom } from './phrase.js';
import * as book from './book.js';
import { panel } from './panel.js';
import { showWho } from './shell.js';

const changed = () => document.dispatchEvent(new Event('pins-changed'));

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

export async function addPasskey() {
  try {
    await kunai.passkeyCreate();
    changed();
    return null;
  } catch (e) {
    return passkeyError(e);
  }
}

export async function saveKeyFile() {
  save(`${await kunai.exportSeed()}\n`, 'kunai-key.txt', 'text/plain');
  changed();
}

// --- /signin -------------------------------------------------------------------------

export async function signinPage() {
  const go = $('#passkey-go');
  const alt = $('#keyfile-go');
  const choice = $('#passkey-choice');
  const file = $('#seed-import');
  await kunai.ready;
  const o = await kunai.ownership();

  const done = (n) => {
    changed();
    say(n ? `Signed in. ${count(n, 'pin')} found.` : 'Signed in. Nothing is pinned with this key yet.');
    location.href = n ? '/pins' : '/';
  };
  const busy = async (button, work) => {
    button.disabled = true;
    try { await work(); } catch (e) { say(passkeyError(e), true); }
    button.disabled = false;
  };
  const use = async () => done((await kunai.passkeyRestore()).pins);
  const create = async () => {
    await kunai.passkeyCreate();
    changed();
    say('Your key is kept with your passkey. Sign in with it on any device.');
    go.hidden = true;
    choice.replaceChildren(el('a', { class: 'big', href: '/' }, 'New pin'));
    choice.hidden = false;
    $('a', choice).focus();
  };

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

  $('#phrase-go').addEventListener('click', () => phraseFrom($('#phrase-box'), (words, b) => busy(b, async () => done((await kunai.importSeed(words)).pins))));

  if (o.state === 'secured' || o.state === 'file') {
    say(o.state === 'secured' ? 'You are signed in with a passkey on this device.' : 'You are signed in on this device, and your key is kept outside it.');
  }
  if (!kunai.passkeySupported()) {
    go.hidden = true;
    say('This browser has no passkeys. Use a key file or a recovery phrase instead.');
    return;
  }
  if (o.state === 'device' || o.state === 'file') {
    // This browser's key has no passkey yet: that is what signing in adds.
    $('#signin p').textContent = o.pins
      ? `This browser holds the key to ${count(o.pins, 'pin')}. Add a passkey to reach ${o.pins === 1 ? 'it' : 'them'} from your other devices.`
      : 'This browser holds a key. Add a passkey to use it from your other devices.';
    $('span', go).textContent = 'Add a passkey';
    go.addEventListener('click', () => busy(go, create));
    choice.replaceChildren(el('button', { class: 'under', type: 'button', id: 'passkey-use', onclick: (ev) => busy(ev.currentTarget, use) }, 'I already have a kunai passkey'));
    choice.hidden = false;
    return;
  }
  if (o.state === 'secured') {
    $('span', go).textContent = 'Go to your pins';
    go.addEventListener('click', () => { location.href = '/pins'; });
    return;
  }
  go.addEventListener('click', () => busy(go, use));
  choice.replaceChildren(el('button', { class: 'under', type: 'button', id: 'passkey-new', onclick: (ev) => busy(ev.currentTarget, create) }, 'New here? Make a passkey'));
  choice.hidden = false;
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
  const few = w.count < 2;
  $('#ways').hidden = false;
  $('#ways').dataset.few = String(few);
  $('#ways-title').textContent = w.count === 0 ? 'No way back into this account' : `${count(w.count, 'way')} back into this account`;
  $('#ways-words').replaceChildren(...[
    kinds.length ? `${kinds.join(', ').replace(/, ([^,]*)$/, ' and $1')}. `.replace(/^y/, 'Y') : null,
    w.count === 0 ? 'This browser holds the only copy of your key. If its storage is cleared or the device is lost, nobody can edit or unpin your pins again. Add a passkey or write down the recovery phrase.' : null,
    w.count === 1 ? 'If you lose that and this browser, your pins cannot be edited or unpinned again. Add another.' : null,
    w.phrase || w.file ? 'Whether you still have what you wrote down or saved, only you know.' : null,
    w.asked ? null : ' The instance did not say which passkeys there are, so there may be more.',
  ].filter(Boolean).flatMap((x) => [x.trim(), ' ']));
  $('#ways-list').replaceChildren(...w.passkeys.map((p) => el('li', { 'data-credential': p.credential },
    icon('key', 18), el('span', {}, `Passkey ${p.created ? `of ${day(p.created)}` : p.credential.slice(-4)}`, p.here ? el('span', { class: 'small' }, ' used in this browser') : null),
    p.unlisted ? el('span', { class: 'small' }, 'Sign in with it once more to be able to remove it')
      : el('button', { type: 'button', class: 'ghost', onclick: (ev) => removing(ev.currentTarget, p, w, again) }, 'Remove'))));
}

/// Ask before a passkey is removed, and once more when it is the last one.
function removing(b, p, w, again) {
  $('#removing')?.remove();
  const last = w.passkeys.length === 1;
  const close = () => { box.remove(); b.focus(); };
  const act = async (ev) => {
    ev.currentTarget.disabled = true;
    try {
      await kunai.passkeyRemove(p.credential);
      say('The passkey is removed. The instance no longer has the key that was sealed under it. Delete the passkey itself in your device or password manager.');
      changed();
      await again();
    } catch (e) { say(e.message, true); close(); }
  };
  const sure = () => {
    $('.said', box).replaceChildren(el('strong', {}, 'This is the last passkey. Remove it all the same?'),
      el('span', {}, w.phrase || w.file ? `After this only ${w.phrase ? 'the recovery phrase you wrote down' : 'the key file you saved'} leads back into this account. Have you got it at hand?` : 'After this nothing leads back into this account but this browser.'));
    yes.replaceWith(el('button', { type: 'button', class: 'ghost', id: 'remove-last', onclick: act }, 'Remove the last passkey'));
    $('#keep-passkeys').focus();
  };
  const yes = el('button', { type: 'button', class: 'ghost', id: 'really-remove', onclick: last ? sure : act }, 'Remove');
  const box = el('div', { class: 'alert', id: 'removing', role: 'alert' }, icon('alert', 20),
    el('span', { class: 'said' }, el('strong', {}, `Remove the passkey${p.created ? ` of ${day(p.created)}` : ''}?`),
      el('span', {}, 'It will not sign anyone in any more. Do this when you lost the device it was on. Whoever used it before may still have the key: this does not change your key.')),
    yes, el('button', { type: 'button', class: 'ghost', id: 'keep-passkeys', onclick: close }, 'Keep it'));
  b.closest('li').after(box);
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
  const inForm = $('.disc', form);
  const showPicture = async () => {
    const got = picture === undefined ? await book.avatar() : picture.length ? { bytes: picture, type: '' } : null;
    const old = $('img', inForm);
    if (old) URL.revokeObjectURL(old.src);
    inForm.replaceChildren(got ? el('img', { alt: 'Your picture', src: URL.createObjectURL(new Blob([got.bytes], { type: got.type })) }) : icon('mk', 48));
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
  function showProfile() {
    const p = book.seen()?.profile;
    $('#me-name').hidden = !p?.name;
    $('#me-name').textContent = p?.name || '';
    $('#me-bio').hidden = !p?.bio;
    $('#me-bio').textContent = p?.bio || '';
    $('#pin-count').textContent = (book.seen()?.live || 0).toLocaleString('en-US');
    showWho().catch(console.error);
  }
  document.addEventListener('book-changed', showProfile);

  async function show() {
    const o = await kunai.ownership();
    const has = o.state !== 'none';
    $('#ownership').textContent = OWNERSHIP[o.state];
    $('#copy-key').hidden = !has;
    edit.hidden = !has;
    showProfile();
    $('#pin-count').textContent = String(o.pins);
    $('#passkey-create').hidden = !has || !kunai.passkeySupported();
    $('#phrase-row').hidden = !has;
    $('#signin-row').hidden = has;
    $('#seed-export').hidden = !has;
    $('#sign-out').hidden = !has;
    if (!has) {
      row.hidden = true;
      $('#ways').hidden = true;
      return;
    }
    await showWays(show);
    const key = kunai.K.account_id(await kunai.getSeed());
    $('#copy-key .mono').textContent = short(key);
    $('#copy-key').dataset.key = key;
    row.hidden = false;
    $('#plan-name').textContent = planName();
    try {
      const u = await kunai.usage();
      $('#plan-name').textContent = planName(u.account.plan);
      $('#plan-pct').textContent = u.percent === null ? human(u.bytes) : `${u.percent}%`;
      $('.meter span', row).style.width = `${u.percent || 0}%`;
      plan.replaceChildren(...planDetails(u).filter(Boolean));
    } catch (e) {
      plan.replaceChildren(el('p', {}, `The plan and its usage could not be read: ${e.message}`));
    }
  }

  $('#copy-key').addEventListener('click', async (ev) => {
    const b = ev.currentTarget;
    flash($('.mono', b), (await copy(b.dataset.key)) ? 'Copied' : b.dataset.key);
  });
  $('#passkey-create').addEventListener('click', async (ev) => {
    const b = ev.currentTarget;
    b.disabled = true;
    const bad = await addPasskey();
    b.disabled = false;
    say(bad || 'Your key is kept with your passkey now.', bad);
    await show();
  });
  $('#phrase-row').addEventListener('click', () => {
    const box = $('#phrase-box');
    if (!box.hidden) { box.replaceChildren(); box.hidden = true; return; }
    phraseIn(box, async (kept) => {
      if (kept) say('Your recovery phrase is right. With it you can sign in on any device. Keep the paper where you keep other things that must not be lost.');
      $('#phrase-row').focus();
      changed();
      await show();
    });
  });
  $('#seed-export').addEventListener('click', async () => {
    await saveKeyFile();
    say('Key file saved. Keep it secret: whoever has it controls every pin you made.');
    await show();
  });
  const out = $('#sign-out');
  out.addEventListener('click', async () => {
    const o = await kunai.ownership();
    const old = $('#confirm-out');
    if (old) { old.remove(); return; }
    const words = o.state !== 'device'
      ? 'Your pins stay up. Sign in again with your passkey, key file or recovery phrase.'
      : 'This browser holds the only copy of your key. If you sign out now, nobody can edit or unpin your pins again, not even you. Save the key file or write down the recovery phrase first.';
    const box = el('div', { class: 'alert', id: 'confirm-out', role: 'alert' }, icon('alert', 20),
      el('span', { class: 'said' }, el('strong', {}, 'Sign out of this browser?'), el('span', {}, words)),
      o.state === 'device' ? el('button', { type: 'button', class: 'ghost strong', onclick: () => $('#seed-export').click() }, 'Save the key file') : null,
      el('button', { type: 'button', class: 'ghost', id: 'really-out', onclick: async () => {
        await kunai.signOut();
        location.href = '/';
      } }, o.state === 'device' ? 'Sign out anyway' : 'Sign out'),
      el('button', { type: 'button', class: 'ghost', onclick: () => { box.remove(); out.focus(); } }, 'Stay'));
    out.after(box);
    $('button', box).focus();
  });
  await show();
}

// --- /pins ---------------------------------------------------------------------------

export async function pinsPage() {
  const p = panel({
    scroller: $('.scroll'), search: $('#pq'), list: $('#pinlist'), count: $('#types [data-type=""]'), empty: $('#pins-empty'), none: $('#pins-none'),
    favorites: $('#page-favorites'), saved: $('#page-saved'), height: 69, large: true,
  });
  $('#types').addEventListener('click', (ev) => {
    const b = ev.target.closest('button');
    if (!b) return;
    for (const x of $$('#types button')) x.setAttribute('aria-pressed', String(x === b));
    p.only(b.dataset.type);
  });
  await book.reach(20);
  p.show();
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
  $('.notice .words').append(el('p', { id: 'was-saved' }, 'You saved it as ', el('b', {}, s.name), '.'));
}
