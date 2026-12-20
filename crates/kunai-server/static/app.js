// Page controllers. Pages are server-rendered; this adds behaviour.
import * as kunai from './kunai.js';

const $ = (s) => document.querySelector(s);
const el = (tag, attrs = {}, ...kids) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === 'class') e.className = v; else if (k.startsWith('on')) e.addEventListener(k.slice(2), v); else e.setAttribute(k, v);
  }
  for (const k of kids) if (k !== null && k !== undefined) e.append(k);
  return e;
};
export { $, el };

async function copy(text) {
  try { await navigator.clipboard.writeText(text); return true; } catch (_) { return false; }
}

// --- Editor ---------------------------------------------------------------------------

async function editorPage() {
  await kunai.ready;
  const K = kunai.K;
  const text = $('#text');
  const lang = $('#lang');
  for (const l of K.langs()) lang.append(el('option', { value: l }, l));
  lang.value = 'text';
  let langTouched = false;
  lang.addEventListener('change', () => { langTouched = true; });
  const guess = () => { if (!langTouched) lang.value = K.guess_lang(getText()); };
  let getText = () => text.value;
  text.addEventListener('input', guess);
  text.addEventListener('paste', () => setTimeout(guess, 0));

  $('#publish-form').addEventListener('submit', async (ev) => {
    ev.preventDefault();
    const body = getText();
    if (!body.trim()) return;
    const isPublic = $('#public').checked;
    if (isPublic) {
      const hits = K.scan_secrets(body);
      if (hits.length) {
        const w = $('#warnings');
        w.hidden = false;
        w.replaceChildren(el('p', {}, 'This public pin looks like it contains a secret:'),
          el('ul', {}, ...hits.map((h) => el('li', {}, `line ${h.line}: ${h.kind}`))),
          el('p', {}, 'Publish anyway? Public pins are permanent and readable by anyone.'));
        if (!confirm('This public pin looks like it contains a secret. Publish anyway?')) return;
      }
    }
    $('#publish').disabled = true;
    const sealed = $('#sealed');
    try {
      const p = await kunai.publishNew(body, lang.value, $('#title').value, !isPublic, (p) => showSealed(p, 'uploading'));
      showSealed(p, 'live');
    } catch (e) {
      sealed.hidden = false;
      sealed.replaceChildren(el('p', { class: 'bad' }, `Not published: ${e.message}`));
    } finally {
      $('#publish').disabled = false;
    }
  });

  async function showSealed(p, status) {
    const s = $('#sealed');
    s.hidden = false;
    const link = p.links.share;
    if (status === 'uploading') await copy(link);
    s.replaceChildren(
      el('p', {}, el('strong', {}, status === 'live' ? 'Sealed. ' : 'Uploading… '),
        status === 'live' ? `Version ${p.n}, ${new Date().toLocaleString()}, fingerprint ${K.fingerprint(p.version)}` : 'The link is not live until the upload is confirmed.'),
      el('p', { class: 'link', id: 'share-link', 'data-status': status }, link),
      el('div', { class: 'row' },
        el('button', { type: 'button', onclick: () => copy(link) }, 'Copy link'),
        el('a', { href: link }, 'Open')),
      p.private ? el('p', { class: 'muted' }, 'Anyone with this link can read the pin. The key after ?k= is shown to kunai when the link is opened; ',
        el('a', { href: p.links.browser }, 'the #k= link'), ' keeps it in the browser.') : null,
    );
  }
}

// --- Your pins ---------------------------------------------------------------------------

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
    $('#passkey-create').hidden = o.state === 'secured' || !kunai.passkeySupported();
    $('#passkey-restore').hidden = !kunai.passkeySupported();
    const list = $('#pins');
    if (!o.pins.length) { list.replaceChildren(); return; }
    list.replaceChildren(el('table', {}, el('tr', {}, el('th', {}, 'Pin'), el('th', {}, 'Visibility'), el('th', {}, '')),
      ...o.pins.map((p) => el('tr', { 'data-pin': p.pin },
        el('td', {}, el('a', { href: `/p/${p.pin}`, 'data-own': '1' }, p.title || p.pin.slice(0, 16) + '…')),
        el('td', {}, p.private ? 'private' : 'public'),
        el('td', {}, el('a', { href: `/p/${p.pin}#own` }, 'open'))))));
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

const pages = { editor: editorPage, me: mePage };
const run = pages[document.body.dataset.page];
if (run) run().catch((e) => console.error(e));
