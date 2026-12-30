// Signing in, and the account page: the ways back in, and what is used.
import * as kunai from './kunai.js';
import { $, el, icon, iconButton, asks, fill, settle, copyBy, short, human, count, day, save, planName } from './ui.js';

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
  if (e.name === 'InvalidStateError') return 'This device or security key already has a passkey for this account.';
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

/// Ask for a phrase in `box`, and hand what was typed to `use`. Nothing of it
/// goes to a spelling service or a list of earlier entries.
function phraseFrom(box, use) {
  const text = el('textarea', { id: 'phrase-text', rows: '4', 'aria-label': 'The 24 words of your recovery phrase', placeholder: 'The 24 words, in order', autocomplete: 'off', autocapitalize: 'none', autocorrect: 'off', spellcheck: 'false' });
  const form = el('form', { id: 'phrase-form' }, text, el('button', { type: 'submit', class: 'solid', id: 'phrase-use' }, icon('key', 18), 'Sign in'));
  form.addEventListener('submit', (ev) => { ev.preventDefault(); if (text.value.trim()) use(text.value, $('button', form)); });
  box.replaceChildren(form);
  box.hidden = false;
  text.focus();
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
    choice.replaceChildren(el('a', { class: 'go', href: '/', 'aria-label': 'New pin', title: 'New pin' }, icon('plus', 22)));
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
      ? `This browser holds the key to ${count(o.pins, 'pin')}. Add a passkey to reach ${o.pins === 1 ? 'it' : 'them'} from elsewhere.`
      : 'This browser holds a key. Add a passkey to use it from your other devices.';
    $('span', go).textContent = 'Add a passkey';
    go.addEventListener('click', () => busy(go, create));
    choice.replaceChildren(el('button', { class: 'under', type: 'button', id: 'passkey-use', onclick: (ev) => busy(ev.currentTarget, use) }, 'I have a passkey'));
    choice.hidden = false;
    return;
  }
  if (o.state === 'secured') {
    $('span', go).textContent = 'Your pins';
    go.addEventListener('click', () => { location.href = '/pins'; });
    return;
  }
  go.addEventListener('click', () => busy(go, use));
  choice.replaceChildren(el('button', { class: 'under', type: 'button', id: 'passkey-new', onclick: (ev) => busy(ev.currentTarget, create) }, 'New passkey'));
  choice.hidden = false;
}

// --- /me -----------------------------------------------------------------------------

/// How many ways lead back into the account when this browser is gone, what
/// to do about too few, and one card with all of them. `again` shows the
/// page anew.
async function showWays(again) {
  const w = await kunai.waysBack();
  $('#ways-count').dataset.ways = String(Math.min(w.count, 2));
  $('#ways-title').textContent = w.count === 0 ? 'No way back into this account' : `${count(w.count, 'way')} back into this account.`;
  $('#ways-words').textContent = [
    w.count === 0 ? 'This browser holds the only copy of your key. If its storage is cleared or the device is lost, nobody can change or delete your pins again. Add a passkey or save the key file.' : null,
    w.count === 1 ? 'If you lose it and this browser, your pins cannot be changed or deleted again. Add another.' : null,
    w.asked ? null : 'The instance did not say which passkeys there are, so there may be more.',
  ].filter(Boolean).join(' ');
  $('#ways-list').replaceChildren(...w.passkeys.map((p) => el('li', { 'data-credential': p.credential }, el('div', { class: 'way' },
    icon('key', 18), el('span', {}, p.created ? `Passkey, ${day(p.created)}` : `Passkey ${p.credential.slice(-4)}`, p.here ? el('span', { class: 'chip' }, 'This browser') : null),
    p.unlisted ? el('span', { class: 'small' }, 'Sign in with it once more to be able to remove it')
      : iconButton('trash', `Remove the passkey${p.created ? ` added ${day(p.created)}` : ''}`, { class: 'ib remove', onclick: (ev) => removing(ev.currentTarget, p, w, again) })))));
  $('#phrase-way').hidden = !w.phrase;
  $('#ways').hidden = false;
}

/// Ask where the button is before a passkey is removed. The last one gets
/// stronger words.
function removing(b, p, w, again) {
  const last = w.passkeys.length === 1;
  say(!last ? 'It will not sign anyone in any more. It does not change your key: whoever used it before may still have that.'
    : w.phrase || w.file ? `This is the last passkey. After this only ${w.phrase ? 'the recovery phrase you wrote down' : 'the key file you saved'} leads back into this account.`
      : 'This is the last passkey. After this nothing leads back into this account but this browser.');
  asks(b, 'Remove this passkey', async () => {
    await kunai.passkeyRemove(p.credential);
    say('The passkey is removed. Delete it in your device or password manager too.');
    changed();
    await again();
    $('#passkey-create').focus();
  }, (e) => say(e.message, true));
}

export async function mePage() {
  await kunai.ready;

  async function show() {
    // Without a key there is only the way to sign in; each part that is for
    // one of the two has a `data-when`.
    if ((await kunai.ownership()).state === 'none') { $('#ways').hidden = true; settle($('.accountpage')); return; }
    $('#passkey-create').hidden = !kunai.passkeySupported();
    const used = kunai.usage(); // asked for beside the ways back, not after them
    used.catch(() => {});
    const key = kunai.K.account_id(await kunai.getSeed());
    $('#copy-key .mono').textContent = short(key);
    $('#copy-key').dataset.key = key;
    $('#plan-name').textContent = planName();
    await showWays(show);
    settle($('.accountpage'));
    const trouble = $('#plan-problem');
    try {
      const u = await used;
      $('#plan-name').textContent = planName(u.account.plan);
      $('#plan-pct').textContent = u.percent === null ? human(u.bytes) : `${human(u.bytes)} / ${human(u.max)}`;
      $('.plan .meter').hidden = u.percent === null;
      fill($('.plan .meter'), (u.percent || 0) / 100);
      trouble.textContent = [u.account.read_only ? 'Over the limit: pins in this account take no new versions until you delete something.' : null,
        u.missing ? `${count(u.missing, 'pin')} not counted yet. Open this page again to count more.` : null].filter(Boolean).join(' ');
    } catch (e) {
      trouble.textContent = `Not known what is used: ${e.message}`;
    }
    trouble.hidden = !trouble.textContent;
  }

  $('#copy-key').addEventListener('click', (ev) => copyBy(ev.currentTarget, ev.currentTarget.dataset.key));
  $('#passkey-create').addEventListener('click', async (ev) => {
    const b = ev.currentTarget;
    b.disabled = true;
    const bad = await addPasskey();
    b.disabled = false;
    say(bad || 'Your key is kept with your passkey now.', bad);
    await show();
  });
  $('#seed-export').addEventListener('click', async () => {
    await saveKeyFile();
    say('Key file saved. Keep it secret: whoever has it controls every pin you made.');
    await show();
  });
  $('#sign-out').addEventListener('click', async (ev) => {
    const b = ev.currentTarget;
    // Words only where something would be lost.
    if ((await kunai.ownership()).state === 'device') say('This browser holds the only copy of your key. If you sign out now, nobody can change or delete your pins again, not even you. Save the key file first.', true);
    asks(b, 'Sign out of this browser', async () => { await kunai.signOut(); location.href = '/'; }, (e) => say(e.message, true));
  });
  await show();
}
