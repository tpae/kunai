// kunai browser glue. Everything that touches bytes goes through the WASM
// module (kunai-core); this file only moves bytes between the network,
// IndexedDB, WebAuthn and the page. No framework, no third-party code.
//
// Longer than 1,000 lines on purpose, like pin.js: each module is a file that the
// server serves, hashes into every page and signs, and one more for a page to wait for.

import init, * as K from './kunai_wasm.js';
import * as book from './book.js';

export { K };

// --- The app's own files --------------------------------------------------------

/// The hashes of this build's files, from the page: the same table by which
/// the browser checks the modules that modules import.
const HASHES = JSON.parse(document.querySelector('script[type=importmap]').textContent).integrity;
const stale = () => { throw Object.assign(new Error('A part of this page could not be loaded, or this instance was updated since you opened it. Reload the page'), { tell: true }); };

/// Fetch a file of this build. The browser refuses one with another hash.
export async function own(name) {
  const url = new URL(`./${name}`, import.meta.url);
  const integrity = HASHES[url.pathname];
  if (!integrity) throw new Error(`${name} is not a part of this build`);
  const r = await fetch(url, { integrity }).catch(stale);
  return r.ok ? r : stale();
}

/// The compiled module of `<name>_bg.wasm`. It is compiled while it comes in,
/// which `fetch` does not allow with an `integrity`: that hands over nothing
/// before it has everything. So its hash is worked out here, beside it, and a
/// module with another one is dropped before anything of it runs (D404).
export async function module(name) {
  const file = `${name}_bg.wasm`;
  if (!WebAssembly.compileStreaming || !globalThis.crypto?.subtle) return WebAssembly.compile(await (await own(file)).arrayBuffer());
  const url = new URL(`./${file}`, import.meta.url);
  const [compiled, bytes] = await fetch(url).then((r) => {
    if (!r.ok) return stale();
    const copy = r.clone();
    return Promise.all([WebAssembly.compileStreaming(r), copy.arrayBuffer()]);
  }).catch(stale);
  const sum = await crypto.subtle.digest('SHA-256', bytes);
  return HASHES[url.pathname] === `sha256-${btoa(String.fromCharCode(...new Uint8Array(sum)))}` ? compiled : stale();
}

/// A script that is loaded when something first needs it.
export const part = (name) => import(`./${name}`).catch(stale);

let loading = null;
let compiled = null;
/// The module with everything but the renderer, once: the folder worker runs it too.
export const core = () => (compiled ||= module('kunai_wasm'));
/// Await this before using `K`. The module is loaded when somebody first
/// does: a page that only informs, read by somebody without a key, never
/// needs it.
export const ready = { then: (done, failed) => (loading ||= core().then((m) => init({ module_or_path: m }))).then(done, failed) };
export const now = () => Math.floor(Date.now() / 1000);
export const GAP_LIMIT = 20;

/// The next pin number that nobody on this device has taken. The account
/// pin says which ones have pins; this covers those being published.
const TAKEN = 'taken';

// --- IndexedDB key-value store ------------------------------------------------

function idb() {
  return new Promise((resolve, reject) => {
    const r = indexedDB.open('kunai', 1);
    r.onupgradeneeded = () => r.result.createObjectStore('kv');
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}

export async function kvGet(key) {
  const db = await idb();
  return new Promise((resolve, reject) => {
    const r = db.transaction('kv').objectStore('kv').get(key);
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}

export async function kvSet(key, value) {
  const db = await idb();
  return new Promise((resolve, reject) => {
    const t = db.transaction('kv', 'readwrite');
    t.objectStore('kv').put(value, key);
    t.oncomplete = () => resolve();
    t.onerror = () => reject(t.error);
  });
}

/// Change a value in one step, whatever other tabs do. Returns the new one.
export async function kvUpdate(key, change) {
  const db = await idb();
  return new Promise((resolve, reject) => {
    const t = db.transaction('kv', 'readwrite');
    const store = t.objectStore('kv');
    let value;
    store.get(key).onsuccess = (ev) => { value = change(ev.target.result); store.put(value, key); };
    t.oncomplete = () => resolve(value);
    t.onerror = () => reject(t.error);
  });
}

// --- Network ------------------------------------------------------------------

/// `fetch` that asks for errors as JSON: they are a line of text otherwise.
const ask = (path, init = {}) => fetch(path, { ...init, headers: { Accept: 'application/json, */*', ...init.headers } });

async function ok(r) {
  if (r.ok) return r;
  let msg = `${r.status}`;
  try { msg = (await r.json()).message || msg; } catch (_) { /* not JSON */ }
  const e = new Error(msg);
  e.status = r.status;
  throw e;
}

/// Where blocks are read: the server, or the store's own public address. The
/// page says which.
const blocksAt = document.documentElement.dataset.blocks || '';

export async function getBytes(path) {
  const r = await ok(await ask(path, { cache: 'no-store' }));
  return new Uint8Array(await r.arrayBuffer());
}

export async function getJSON(path) {
  return (await ok(await ask(path, { cache: 'no-store' }))).json();
}

/// The last answer to an instance that asks for proof of work before it
/// takes a pin without an account.
let worked = null;
let working = null;

/// Work in short pieces, so that the page goes on. `document` hears
/// `kunai-work` with whether it is under way.
async function work({ challenge, bits }) {
  await ready;
  const { port1, port2 } = new MessageChannel(); // unlike a timer, not held back in a tab behind another
  const tell = (on) => document.dispatchEvent(new CustomEvent('kunai-work', { detail: on }));
  tell(true);
  try {
    for (let from = 0, count = 5000; ;) {
      const t = performance.now();
      const a = K.work_attempt(challenge, bits, from, count);
      if (a) { worked = a; return; }
      from += count;
      count = Math.max(1000, Math.min(200000, Math.round(count * 25 / Math.max(1, performance.now() - t))));
      await new Promise((next) => { port1.onmessage = next; port2.postMessage(0); });
    }
  } finally { port1.close(); tell(false); }
}

/// A write that adds to a pin: `fetch`, with the work done that the instance asks for.
export async function send(path, init) {
  for (let tries = 0; ; tries++) {
    const had = worked;
    const r = await ask(path, had ? { ...init, headers: { ...init.headers, 'Kunai-Work': had } } : init);
    if (r.status !== 428 || tries >= 3) return r;
    const asked = (await r.json()).work;
    // Several streams of one folder are asked at once; one works for all.
    const pin = asked.challenge.split('.')[0];
    while (working) await working;
    if (worked !== had && worked && worked.split('.')[0] === pin) continue;
    working = work(asked).finally(() => { working = null; });
    await working;
  }
}

export async function postCBOR(path, body) {
  // A write refused for coming too soon did nothing: when the wait the
  // server names is short, sit it out rather than hand it to a person.
  for (let tries = 0; ; tries++) {
    const r = await send(path, { method: 'POST', headers: { 'Content-Type': 'application/cbor' }, body });
    const wait = r.status === 429 ? Number(r.headers.get('Retry-After')) : 0;
    if (!(wait > 0 && wait <= 10) || tries >= 3) return (await ok(r)).json();
    await new Promise((done) => setTimeout(done, wait * 1000));
  }
}

export async function pinExists(pin) {
  const r = await fetch(`/api/v1/pins/${pin}`, { cache: 'no-store' });
  if (r.status === 404) return false;
  if (r.ok || r.status === 410 || r.status === 451) return true;
  throw new Error(`checking ${pin}: ${r.status}`);
}

// --- Seed and pins on this device ------------------------------------------------

// The seed is kept sealed under a key that the browser holds and gives to
// nobody, this page included: it can ask for the key to be used, and that is
// all (D296). WebCrypto is there on https and on localhost; at a plain http
// address in somebody's own network the seed is kept as it is.

const sealing = (iv) => ({ name: 'AES-GCM', iv, additionalData: new TextEncoder().encode('kunai seed') });

/// What the next page may know before it is painted (theme.js): that this
/// browser holds a key, and whether it is kept anywhere else. Not whose.
function flag(state) {
  try {
    if (state) { localStorage.setItem('kunai-key', state); return; }
    for (const k of ['kunai-key', 'kunai-rows']) localStorage.removeItem(k);
  } catch (_) { /* storage is off: the page finds out as it goes */ }
  delete document.documentElement.dataset.key;
}

/// Keep `seed`. With `was`, only if that is what is there: another tab may
/// have signed out or changed the key.
async function keepSeed(seed, was = null) {
  let kept = seed;
  let key = null;
  if (crypto.subtle) {
    key = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, false, ['encrypt', 'decrypt']);
    const iv = random(12);
    kept = { iv, sealed: new Uint8Array(await crypto.subtle.encrypt(sealing(iv), key, seed)) };
  }
  const db = await idb();
  await new Promise((resolve, reject) => {
    const t = db.transaction('kv', 'readwrite');
    const store = t.objectStore('kv');
    store.get('seed').onsuccess = (ev) => {
      const now = ev.target.result;
      if (was && !(now instanceof Uint8Array && now.every((b, i) => b === was[i]))) return;
      store.put(kept, 'seed');
      if (key) store.put(key, 'seed-key');
    };
    t.oncomplete = () => resolve();
    t.onerror = () => reject(t.error);
  });
  if (!was) flag('only'); // until `ownership` knows more
}

export async function getSeed() {
  const db = await idb();
  // Both in one step, or another tab could change them in between.
  const [kept, key] = await new Promise((resolve, reject) => {
    const store = db.transaction('kv').objectStore('kv');
    const seed = store.get('seed');
    const by = store.get('seed-key');
    by.onsuccess = () => resolve([seed.result, by.result]);
    by.onerror = () => reject(by.error);
  });
  if (!kept) { flag(null); return kept; }
  if (kept instanceof Uint8Array) {
    // From before it was sealed, or from a place that cannot.
    if (crypto.subtle) await keepSeed(kept, kept);
    return kept;
  }
  try {
    return new Uint8Array(await crypto.subtle.decrypt(sealing(kept.iv), key, kept.sealed));
  } catch (_) {
    throw Object.assign(new Error('The key in this browser cannot be opened any more. Sign out, and sign in with your passkey, key file or recovery phrase'), { tell: true, locked: true });
  }
}

export async function ensureSeed() {
  await ready;
  let seed = await getSeed();
  if (!seed) {
    seed = K.seed_new();
    await keepSeed(seed);
    await book.madeHere();
    await book.reopen();
    // Ask the browser not to evict this origin's storage (Safari deletes
    // script-written storage after 7 days without a visit otherwise).
    if (navigator.storage && navigator.storage.persist) navigator.storage.persist().catch(() => {});
  }
  return seed;
}

/// Where the pins this page was sent from are remembered, for the page they
/// lead to: finding a pin's number by deriving them all takes a while.
const hint = (pin) => `kunai-index:${pin}`;
export function rememberIndex(pin, index) {
  try { sessionStorage.setItem(hint(pin), String(index)); } catch (_) { /* it is found the long way */ }
}

/// The number of a pin this seed made, or null.
async function findIndex(seed, pin) {
  let told = null;
  try { told = sessionStorage.getItem(hint(pin)); } catch (_) { /* no storage */ }
  const known = [told === null ? null : Number(told), book.row(pin)?.index];
  for (const i of known) if (Number.isInteger(i) && K.pin_id(seed, i) === pin) return i;
  for (let g = 0; g < 8; g++) if (K.pin_id(seed, K.account_number(g)) === pin) return K.account_number(g);
  await book.open();
  const upTo = Math.max(await book.next().catch(() => 0), (await kvGet(TAKEN)) || 0) + GAP_LIMIT;
  const i = K.find_index(seed, pin, upTo);
  if (i === undefined || i === null) return null;
  rememberIndex(pin, i);
  return i;
}

/// The index of a pin this seed owns.
export async function indexOf(seed, pin) {
  const i = await findIndex(seed, pin);
  if (i === null) throw new Error('This pin was not made with the key in this browser.');
  return i;
}

// --- Verified state ---------------------------------------------------------------------

/// Fetch and verify IPNS record → head record → latest version record.
/// Rollback detection: the highest IPNS sequence this browser has verified
/// for each pin. Signatures prove who wrote a record, not that it is the
/// newest, so an instance or cache could serve an older state; a sequence
/// lower than one seen before is refused.
export function checkFresh(pin, seq) {
  const k = `kunai-seen-seq:${pin}`;
  let seen = null;
  try { seen = localStorage.getItem(k); } catch { return; }
  if (seen !== null && seq < Number(seen)) {
    // A restored instance: the reader may accept the older state, never silently.
    if (!declined.has(pin) && rollbackHandler && rollbackHandler(rollbackQuestion(seq, Number(seen)))) {
      try { localStorage.setItem(k, String(seq)); } catch { /* no memory */ }
      return;
    }
    declined.add(pin);
    throw new Error(`rollback: the instance served head sequence ${seq}, but this browser has already verified sequence ${seen} for this pin. It is serving an older state (a rolled-back instance or a stale cache).`);
  }
  if (seen === null || seq > Number(seen)) {
    try { localStorage.setItem(k, String(seq)); } catch { /* storage full or disabled: no memory */ }
  }
}

/// Remember a head sequence this browser just wrote (publish, new version): the server accepted it, so it is the newest known.
export function recordSeq(pin, seq) {
  const k = `kunai-seen-seq:${pin}`;
  try {
    const seen = localStorage.getItem(k);
    if (seen === null || Number(seq) > Number(seen)) localStorage.setItem(k, String(seq));
  } catch { /* no memory */ }
}

export function rollbackQuestion(seq, seen) {
  return `This instance serves an older state of this pin: head sequence ${seq}, but this browser has already verified sequence ${seen}.\n\n`
    + `This happens when an instance is restored from a backup, or when a cache or the instance serves stale or withheld data.\n\n`
    + `Accept sequence ${seq} and abandon sequence ${seen}? Versions published after sequence ${seq} are lost on this instance. `
    + 'This browser will then remember the older sequence for this pin.';
}

let rollbackHandler = null;
const declined = new Set();
/// `fn(question)` decides whether to accept a rolled-back head (returns true
/// to accept). Without one, every rollback is refused.
export function setRollbackHandler(fn) { rollbackHandler = fn; }

export async function fetchState(pin) {
  await ready;
  let [ipns, info, head] = [];
  // A publish deletes the head record of before: when the one that was named
  // is not there, the newest IPNS record may name another.
  for (let tries = 0, last = null; ; tries++) {
    ipns = await getBytes(`/api/v1/ipns/${pin}`);
    info = K.verify_ipns(pin, ipns, now());
    checkFresh(pin, Number(info.sequence));
    if (last && last.head === info.head) throw last.error;
    try { head = await getBytes(`/ipfs/${info.head}`); break; } catch (error) {
      if (error.status !== 404 || tries >= 3) throw error;
      last = { head: info.head, error };
    }
  }
  const h = K.verify_head(pin, info.head, head);
  const version = await getBytes(`/ipfs/${h.version}`);
  const v = K.verify_version(pin, h.version, version);
  return { ipns, head, version, info, h, v, headCid: info.head };
}

// --- Publishing ---------------------------------------------------------------------------

/// The next unused pin of this key, set aside for the caller.
export async function takeIndex() {
  const seed = await ensureSeed();
  await book.open();
  let index = Math.max(await book.next(), (await kvGet(TAKEN)) || 0);
  while (await pinExists(K.pin_id(seed, index))) {
    // Another device's, or one that this device never came to list.
    const at = index++;
    book.found(seed, at).then((op) => op && book.change(op)).catch((e) => console.warn(e));
  }
  await kvSet(TAKEN, index + 1);
  if (document.body.dataset.accounts !== 'optional') await claim(index);
  return { seed, index, pin: K.pin_id(seed, index) };
}

/// Link pin `index` to this key's account here, so that the instance keeps it.
/// The account pin is linked to itself alone: it says nothing about the others.
export async function claim(index) {
  const seed = await ensureSeed();
  const r = await postCBOR('/api/v1/claim', K.prepare_claim(seed, index, location.origin, now()));
  await kvSet('usage', null);
  return r;
}

/// Give back an index nothing was published at, if it was the last taken.
export async function returnIndex(index) {
  if ((await kvGet(TAKEN)) === index + 1) await kvSet(TAKEN, index);
}

/// Prepare a new pin.
async function prepareNew(text, lang, title) {
  const { seed, index } = await takeIndex();
  const empty = new Uint8Array();
  const p = K.prepare_publish(seed, index, text, lang, title || undefined, empty, empty, empty, now());
  return { ...p, index, title: title || null, kind: K.kind_of(title || '', lang), size: bytesIn(text) };
}

const bytesIn = (text) => new TextEncoder().encode(text).length;

/// Upload a prepared publish. Retries network failures and 5xx/429;
/// `onRetry(attempt, error, delayMs)` reports each retry. A 409 on a new pin
/// means another device took this index, so the caller re-prepares.
export async function upload(p, { retries = 3, onRetry } = {}) {
  for (let attempt = 0; ; attempt++) {
    try {
      return await postCBOR('/api/v1/publish', p.body);
    } catch (e) {
      if (e.status && e.status < 500 && e.status !== 429) throw e;
      if (attempt >= retries) throw e;
      const delay = 1000 * 2 ** attempt;
      if (onRetry) onRetry(attempt + 1, e, delay);
      await new Promise((r) => setTimeout(r, delay));
    }
  }
}

/// Publish a new pin. On failure the error carries `prepared`, so the same
/// pin can be retried with `retryNew`.
export async function publishNew(text, lang, title, { onRetry } = {}) {
  for (let i = 0; i < 16; i++) {
    const p = await prepareNew(text, lang, title);
    try {
      return await retryNew(p, { onRetry });
    } catch (e) {
      if (e.status === 409 && i < 15) continue;
      e.prepared = p;
      throw e;
    }
  }
}

export async function retryNew(p, { onRetry } = {}) {
  p.unclaimed = (await upload(p, { onRetry })).unclaimed;
  recordSeq(p.pin, p.seq);
  await remembered(p);
  return p;
}

/// The pin is out. The list of pins follows on its own: it is kept here
/// first, and neither its failure nor its time is the pin's.
async function remembered(p) {
  const at = now();
  rememberIndex(p.pin, p.index);
  await book.change({ op: 'put', row: { i: p.index, name: p.title || '', kind: p.kind, size: p.size, n: p.n, created: p.n === 1 ? at : 0, updated: at } }).catch((e) => console.warn(e));
  await kvSet('usage', null);
}

/// Publish a folder whose blocks are all staged: `sign(title, now)` gives
/// its signed publish. `at` is what `takeIndex` returned, `size` the bytes in the folder.
export async function publishFolder(sign, at, title, size, { onRetry } = {}) {
  const p = await sign(title || undefined, now());
  const out = { ...p, index: at.index, title: title || null, kind: 'folder', size };
  return retryNew(out, { onRetry });
}

export async function publishVersion(pin, text, lang, title, { onRetry } = {}) {
  const seed = await ensureSeed();
  const index = await indexOf(seed, pin);
  if (K.is_account_index(index)) throw new Error('This is your account pin: it holds the list of your pins, and only kunai itself changes it');
  for (let i = 0; i < 3; i++) {
    const s = await fetchState(pin);
    const p = K.prepare_publish(seed, index, text, lang, title || undefined, s.ipns, s.head, s.version, now());
    try {
      const { unclaimed } = await upload(p, { onRetry });
      recordSeq(pin, p.seq);
      const out = { ...p, unclaimed, index, title: title || null, kind: K.kind_of(title || '', lang), size: bytesIn(text) };
      await remembered(out);
      return out;
    } catch (e) {
      if (e.status !== 409) throw e; // 409: someone published in between; rebase
    }
  }
  throw new Error('The pin kept changing. Try again.');
}

export async function unpin(pin, versionCid) {
  const seed = await ensureSeed();
  const index = await indexOf(seed, pin);
  if (K.is_account_index(index)) throw new Error('This is your account pin: it holds the list of your pins, and only kunai itself changes it');
  const body = K.prepare_unpin(seed, index, location.origin, versionCid || undefined, now());
  const r = await postCBOR('/api/v1/unpin', body);
  if (!versionCid) await book.change({ op: 'gone', i: index }).catch((e) => console.warn(e));
  await kvSet('usage', null);
  return r;
}

/// Plan, limits and usage of this key's account on this instance, or, with
/// an index, of one of its pins. Signed by the account's or the pin's key.
async function usageOf(seed, index) {
  return postCBOR('/api/v1/usage', K.prepare_usage(seed, index, location.origin, now()));
}

/// When the instance removes an own pin that is in no account and that nobody
/// opened, or null.
export async function removedAfter(index) {
  return (await usageOf(await getSeed(), index)).unclaimed?.removed_after || null;
}

const USAGE_MINUTES = 10;
const USAGE_PINS = 8;

/// What this key's pins hold on this instance. An account's own usage
/// counts the pins linked to it, and a pin made in a browser is linked to
/// none, so those are asked one by one: the answers are kept until the pin
/// changes. The account pin itself is left out. Never creates a key. Null when there is none.
export async function usage() {
  const seed = await getSeed();
  if (!seed) return null;
  await ready;
  const kept = await kvGet('usage');
  if (kept && now() - kept.at < USAGE_MINUTES * 60) return kept;
  const account = await usageOf(seed);
  const own = await book.stored(async (index) => {
    const u = await usageOf(seed, index);
    return { bytes: u.usage.bytes || 0, linked: !!u.account };
  }, USAGE_PINS);
  const bytes = (account.usage.bytes || 0) + own.bytes;
  const { missing } = own;
  const max = account.limits.live_bytes_per_account;
  const out = { at: missing ? 0 : now(), account, bytes, max, missing, percent: max ? Math.min(100, Math.ceil((bytes / max) * 100)) : null };
  await kvSet('usage', out);
  return out;
}

// --- Share links, for the owner -------------------------------------------------------

/// Make a share link for `path` of a version this seed opens: whatever the
/// link covers must have been resolved already, so that nothing is waited
/// for. With `follow`, the full name of a branch or tag that `version` is the
/// tip of (see `caughtUp`), the link goes where that goes. Returns the link at once, to copy while the press still counts, and
/// `made`, which settles when the server has the grant. The token is in
/// this answer only; the request carries the wrapped key.
export function share(version, path, { label, expires, window, fixed, follow, epoch, fork } = {}) {
  const ask = new K.Ask(label || undefined, expires === undefined || expires === null ? undefined : now() + expires, window || undefined, !!fixed, follow || undefined, epoch, !!fork);
  const g = version.share(path, ask, location.origin, now());
  if (g.need) throw new Error('This part of the pin has not been opened yet.');
  const send = async () => {
    // The same request twice makes one link, so a broken connection is
    // simply tried again.
    for (let tries = 0; ; tries++) {
      try {
        await postCBOR('/api/v1/grants', g.body);
        return;
      } catch (e) {
        if ((e.status && e.status < 500) || tries >= 2) throw e;
        await new Promise((done) => setTimeout(done, 700 * 2 ** tries));
      }
    }
  };
  return { link: K.share_link(location.origin, g.token), id: g.id, short: g.short, made: send() };
}

/// The live links of an own pin, newest first: `{links, limit}`.
export async function shareLinks(index) {
  const seed = await getSeed();
  const r = await postCBOR('/api/v1/grants/list', K.prepare_grants(seed, index, location.origin, now()));
  const links = r.grants.map((g) => ({ ...K.read_grant(seed, index, K.b64url_decode(g.grant)), ends: g.ends, first_used: g.first_used, last_used: g.last_used }));
  return { links, limit: r.limit };
}

/// Ask the instance to have a version stamped. It answers with what it holds
/// about the version then: a promise by the calendars, or more.
export async function stamp(index, versionCid) {
  return postCBOR('/api/v1/proofs/stamp', K.prepare_stamp(await getSeed(), index, location.origin, versionCid, now()));
}

/// What the instance says of each version of an own pin that has a timestamp.
export async function proofs(index) {
  return (await postCBOR('/api/v1/proofs/list', K.prepare_proof_read(await getSeed(), index, location.origin, now()))).proofs;
}

export async function unshare(index, id) {
  await postCBOR('/api/v1/grants/revoke', K.prepare_unshare(await getSeed(), index, location.origin, id, now()));
}

/// Send every block that `from` (a `K.Rekey` or the account pin's writer)
/// has waiting, in signed streams, one after the other.
const STREAM = 4 << 20;
export async function stage(from) {
  for (;;) {
    const [id] = from.pack(STREAM);
    if (id === undefined) return;
    const body = from.body(id);
    for (let failures = 0; ;) {
      let r = null;
      try {
        r = await send('/api/v1/stage/car', { method: 'POST', body, headers: { 'Content-Type': 'application/vnd.ipld.car', 'Kunai-Command': from.command(id, location.origin, now()) } });
      } catch (e) { if (failures >= 3) throw e; }
      if (r && r.ok) { await r.arrayBuffer(); break; }
      if (r && r.status === 429 && Number(r.headers.get('Retry-After')) <= 60) {
        await new Promise((done) => setTimeout(done, 1000 * Number(r.headers.get('Retry-After') || 1)));
        continue;
      }
      if (r && ((r.status < 500 && r.status !== 408) || failures >= 3)) await ok(r);
      await new Promise((done) => setTimeout(done, 1000 * 2 ** failures++));
    }
    from.arrived(id);
  }
}

/// A listed row as an operation names it.
const rowOf = ({ index: i, name, kind, size, n, branches, tags, created, updated }) => ({ i, name, kind, size, n, branches, tags, created, updated });

/// Lock out past readers of `path` ('' for the whole pin): fetch what is
/// under it, seal it again under new keys, end the links to it, publish.
/// Links end before the new version is out; a run that stops can be made
/// again. `progress(sealed, all)`. Returns `{n, ended}`.
export async function rekey(index, path, progress) {
  const seed = await getSeed();
  const pin = K.pin_id(seed, index);
  let ended = 0;
  for (let tries = 0; tries < 3; tries++) {
    const s = await fetchState(pin);
    const job = new K.Rekey(seed, index, s.ipns, s.head, s.version, path, now());
    try {
      await sealAgain(job, progress);
      await stage(job);
      for (const l of (await shareLinks(index)).links.filter((x) => K.rekey_ends(x.path, path))) { await unshare(index, l.id); ended++; }
      const p = job.publish(now());
      await upload(p);
      recordSeq(pin, p.seq);
      const was = book.row(pin);
      if (was) await book.change({ op: 'put', row: { ...rowOf(was), n: p.n, updated: now() } }).catch((e) => console.warn(e));
      await kvSet('usage', null);
      return { n: p.n, ended };
    } catch (e) {
      if (e.status === 409) continue; // someone published in between
      if (ended) e.message = `${e.message}. The links to it have ended, but it is not locked yet: do it again to finish`;
      throw e;
    } finally {
      job.free();
    }
  }
  throw new Error('The pin kept changing. Try again.');
}

/// The branches and tags of an own pin, opened here from its sealed names.
/// What is done with them is never told to the server.
export async function namesOf(index, state) {
  return K.names_of(await getSeed(), index, state.ipns, state.head, state.version, now());
}

/// The version that the branch or tag `full` is at, a branch's under the
/// keys the pin has now, and the epoch of those: `{at, epoch, added}`, `added` the number of
/// the version that this had to publish, if it did. A branch that has not moved since a re-key is not: its files are
/// sealed again and published on it, so that a link to it is worth its name.
export async function caughtUp(index, full) {
  const seed = await getSeed();
  const pin = K.pin_id(seed, index);
  for (let tries = 0; tries < 3; tries++) {
    const s = await fetchState(pin);
    const names = K.names_of(seed, index, s.ipns, s.head, s.version, now());
    const at = [...names.branches, ...names.tags].find((r) => r.full === full)?.at;
    if (!at) throw new Error('It is not in the pin any more.');
    const record = await getBlock(at);
    const v = K.verify_version(pin, at, record);
    const { epoch } = names;
    // A tag stays at the version it names.
    if (!v.tree || (v.epoch === epoch && !names.rekeyed) || full.startsWith('refs/tags/')) return { at, epoch };
    const job = K.Rekey.catch_up(seed, index, s.ipns, s.head, s.version, full, at, record, now());
    try {
      await sealAgain(job);
      await stage(job);
      const next = job.next(now());
      if (!next) return { at, epoch };
      await postCBOR('/api/v1/publish/batch', next.body);
      recordSeq(pin, next.seq);
      return { at: next.version, epoch, added: next.n };
    } catch (e) {
      if (e.status !== 409) throw e; // someone published in between
    } finally {
      job.free();
    }
  }
  throw new Error('The pin kept changing. Try again.');
}

/// Put `text` in one file of an own folder pin, or without a `text` take the
/// file out: one commit on the branch
/// `full`, which has to be at the version `base` still. Otherwise nothing is
/// published, and the error says `moved` and the `n` it is at. What the edit
/// needs that is sealed under an older key is sealed again in the same version.
export async function editFile({ index, full, base, path, text, author, message, git }) {
  const seed = await getSeed();
  const pin = K.pin_id(seed, index);
  let sent = null;
  for (let tries = 0; ; tries++) {
    const s = await fetchState(pin);
    const names = K.names_of(seed, index, s.ipns, s.head, s.version, now());
    const at = names.branches.find((r) => r.full === full)?.at;
    // The answer to what was sent before was lost, and it did arrive.
    if (sent && at === sent.version) return remember(sent);
    if (at !== base) throw Object.assign(new Error('There is a newer version'), { moved: true, n: at ? (await recordAt(pin, at)).v.n : null });
    const job = K.Rekey.edit(seed, index, s.ipns, s.head, s.version, full, at, await getBlock(at), path, text, author, message, git, now());
    try {
      await sealAgain(job);
      await stage(job);
      sent = job.next(now());
      await postCBOR('/api/v1/publish/batch', sent.body);
      return await remember(sent);
    } catch (e) {
      // 409: something else in the pin changed, perhaps this branch too.
      if (tries >= 3 || (e.status && e.status < 500 && e.status !== 409 && e.status !== 429)) throw e;
      if (e.status !== 409) await new Promise((r) => setTimeout(r, 1000 * 2 ** tries));
    } finally {
      job.free();
    }
  }
  async function remember(p) {
    recordSeq(pin, p.seq);
    await kvSet('usage', null);
    return p;
  }
}

/// Make a new pin of this key's with what `version`, opened by a share link,
/// shows: sealed again here, block by block. `bytes` is what it holds. The pin
/// says in sealed data where it is from.
export async function fork(version, bytes, progress) {
  const at = await takeIndex();
  let job = null;
  try {
    const { limits, plan } = await usageOf(at.seed, at.index);
    // The instance is not told that this is a fork, so its limit is kept here.
    if (limits.fork_size !== null && bytes > limits.fork_size) throw new Error(`it holds ${bytes} bytes, and the ${plan} plan allows forks of ${limits.fork_size}. Nothing was sent`);
    job = new K.Fork(at.seed, at.index, version);
    await sealAgain(job, progress);
    await stage(job);
    const kind = job.folder() ? 'folder' : K.kind_of(job.title() || '', job.lang());
    return await retryNew({ ...job.publish(now()), index: at.index, title: job.title() || null, kind, size: bytes });
  } catch (e) {
    await returnIndex(at.index);
    throw e;
  } finally {
    job?.free();
  }
}

/// Fetch what a re-key job asks for and hand it over, sending what it sealed.
async function sealAgain(job, progress) {
  for (let want = job.want(PARALLEL); want.length; want = job.want(PARALLEL)) {
    const got = await getBlocks(want);
    want.forEach((c, i) => job.put(c, got[i]));
    if (job.waiting() >= STREAM) await stage(job);
    if (progress) progress(...job.progress());
  }
  job.finish();
}

// --- Opening a pin ----------------------------------------------------------------------

export async function ownerAccess(index) {
  return K.Access.owner(await getSeed(), index);
}

/// What a share link opens. Only the lookup ID is sent, and the answer is
/// opened with the token here.
export async function sharedAccess(token) {
  return K.Access.shared(await getBytes(`/api/v1/grants/${K.token_lookup(token)}`), token);
}

/// Verify a version of a pin from its raw records, and get it ready to be
/// opened with `access`. Without `cid` the one the access shows. `state` is
/// what `fetchState` gave, if it is here already.
export async function openVersion(access, cid, state) {
  const pin = access.pin();
  state ||= await fetchState(pin);
  // Where the signed head says that a link's branch or tag is.
  const shown = access.shown(state.headCid, state.head);
  const at = cid || shown;
  if (!at || (access.follows() && !shown)) throw new Error('The branch or tag this link follows is not in the pin any more.');
  const bytes = at === state.h.version ? state.version : await getBlock(at);
  const v = K.verify_version(pin, at, bytes);
  // With branches, a version newer than the default one's is on another.
  if (v.n > (state.h.last ?? state.v.n) || (v.n === state.v.n && at !== state.h.version)) throw new Error('This version is not in the history that the latest one ends.');
  const version = await versionAt(access, at, bytes, v);
  const target = { cid: at, bytes, v };
  // The tip of what is followed: what an older version is older than.
  const tip = shown === at || !shown ? target : shown === state.h.version ? { cid: shown, bytes: state.version, v: state.v } : await recordAt(pin, shown);
  return { state, target, tip, version };
}

async function versionAt(access, cid, bytes, v) {
  const version = new K.Version(access, cid, bytes);
  // For the commit's parents, as far as their records are still stored.
  if (v.tree) {
    await Promise.all(v.parents.map(async (p) => {
      try { version.set_prev(p, await getBlock(p)); } catch (e) { if (!(e.status === 404 || e.status === 410)) throw e; }
    }));
  }
  return version;
}

/// A verified record of a version: `{cid, bytes, v}`.
export async function recordAt(pin, cid) {
  const bytes = await getBlock(cid);
  return { cid, bytes, v: K.verify_version(pin, cid, bytes) };
}

/// The versions that `tip` follows from over all of its parents, itself
/// first, the newest first: each call of `more(k)` gives up to `k` more.
/// Every record and every link is checked. Only addresses of blocks are asked for.
export function history(pin, tip) {
  const seen = new Set([tip.cid]);
  let open = [tip];
  return {
    get done() { return !open.length; },
    async more(k) {
      const out = [];
      while (open.length && out.length < k) {
        // Parents have lower numbers, so the highest one is next.
        open.sort((a, b) => a.v.n - b.v.n);
        const x = open.pop();
        out.push(x);
        const next = x.v.parents.filter((p) => !seen.has(p));
        next.forEach((p) => seen.add(p));
        open.push(...await Promise.all(next.map(async (p) => {
          const r = await recordAt(pin, p);
          K.verify_link(x.cid, x.bytes, p, r.bytes);
          return r;
        })));
      }
      return out;
    },
  };
}

/// What differs between two opened versions: `[{path, change, old, new, same_bytes}]`.
export async function compare(older, newer) {
  const c = new K.Compare(older, newer);
  try {
    return (await untilDone(c, () => c.step())).result.changes;
  } finally {
    c.free();
  }
}

/// Another version of the same pin, by its record's CID.
export async function olderVersion(access, cid) {
  return new K.Version(access, cid, await getBlock(cid));
}

/// The newest text of an owned pin, for a new version of it.
export async function openOwn(pin) {
  const index = await indexOf(await ensureSeed(), pin);
  const { state, version } = await openVersion(await ownerAccess(index));
  if (state.v.tree) throw new Error('This pin is a folder. Its new versions come from the terminal: kunai update <address> ., or git push.');
  const { result } = await readPath(version, '');
  return { n: state.v.n, text: new TextDecoder().decode(result.bytes), meta: version.meta() };
}

/// The derivation index of `pin` if the key on this device made it, else
/// null. Never creates a key: viewing a page must not.
export async function ownedIndex(pin) {
  const seed = await getSeed();
  if (!seed) return null;
  await ready;
  return findIndex(seed, pin);
}

/// The renderer (kunai-render in its own WASM module), loaded on first use.
/// Only pages that decrypt in the browser, and the preview, need it.
const loaded = {};
function lazily(name) {
  loaded[name] ||= (async () => {
    const [m, code] = await Promise.all([part(`${name}.js`), module(name)]);
    await m.default({ module_or_path: code });
    return m;
  })();
  return loaded[name];
}
export const renderer = () => lazily('kunai_render_wasm');

/// What of a folder is left out by default; only the folder chooser needs it.
export const picker = () => lazily('kunai_pick_wasm');

// --- Paths ------------------------------------------------------------------------------

/// How many blocks are fetched at a time, by all that a page reads: the list
/// of pins is read beside what the page shows.
const PARALLEL = 6;
let fetching = 0;
const waiting = [];

/// Run `f` when fewer than `PARALLEL` others are running.
async function inSix(f) {
  if (fetching < PARALLEL) fetching++;
  else await new Promise((go) => waiting.push(go)); // takes over a place
  try {
    return await f();
  } finally {
    const go = waiting.shift();
    if (go) go(); else fetching--;
  }
}

/// A block by CID, from the block address. Blocks are immutable, so the
/// browser's cache may keep them. Whoever uses the bytes checks them against
/// the CID: every call of kunai-core that takes a block does.
const SHARED = 64 * 1024; // larger blocks are the store's to give
export async function getBlock(cid) {
  const url = `${blocksAt}/ipfs/${cid}`;
  for (let tries = 0; ; tries++) {
    let r = null;
    try {
      const bytes = await inSix(async () => {
        r = await fetch(url, { credentials: 'omit' });
        return r.ok ? new Uint8Array(await r.arrayBuffer()) : null;
      });
      if (bytes) return bytes;
    } catch (e) {
      if (tries >= 3) throw new Error(`the block address ${blocksAt || location.origin} cannot be reached (${e.message})`);
    }
    if (r && !r.ok && ((r.status < 500 && r.status !== 429) || tries >= 3)) {
      // Small blocks share an object, which a plain store cannot look into,
      // and it cannot say why a block is gone. The server can.
      if (blocksAt && (r.status === 403 || r.status === 404)) {
        const there = await ok(await fetch(`/ipfs/${cid}`, { method: 'HEAD', cache: 'no-store' }));
        if (Number(there.headers.get('content-length')) <= SHARED) return new Uint8Array(await (await ok(await fetch(`/ipfs/${cid}`))).arrayBuffer());
      }
      await ok(r);
    }
    await new Promise((done) => setTimeout(done, 300 * 3 ** tries));
  }
}

/// Blocks that came many in one answer, which the browser's own cache cannot
/// keep: the newest `KEEP` small ones, sealed as they are stored. Browsers
/// have `caches` on secure pages only; without it they are fetched again.
const KEPT = 'kunai-blocks';
const KEEP = 1024;
const shelf = async () => (globalThis.caches ? caches.open(KEPT).catch(() => null) : null);

async function shelve(got) {
  const c = await shelf();
  if (!c) return;
  await Promise.all([...got].filter(([, b]) => b.length <= SHARED).map(([cid, b]) => c.put(`/ipfs/${cid}`, new Response(b))));
  const all = await c.keys(); // the oldest first
  await Promise.all(all.slice(0, Math.max(0, all.length - KEEP)).map((k) => c.delete(k)));
}

const B32 = 'abcdefghijklmnopqrstuvwxyz234567';
function cidText(bytes) {
  let [out, bits, n] = ['b', 0, 0];
  for (const b of bytes) {
    n = ((n << 8) | b) & 0xfff;
    for (bits += 8; bits >= 5; bits -= 5) out += B32[(n >> (bits - 5)) & 31];
  }
  return bits ? out + B32[(n << (5 - bits)) & 31] : out;
}

/// The blocks of a CARv1 of CIDs with SHA-256 hashes: `[cid, bytes, hash]`.
function* carBlocks(b) {
  let at = 0;
  const number = () => {
    let [n, f] = [0, 1];
    for (;;) {
      if (at >= b.length) throw new Error('the answer broke off');
      const x = b[at++];
      n += (x & 127) * f;
      if (x < 128) return n;
      f *= 128;
    }
  };
  const head = number(); // which moves `at`
  at += head;
  while (at < b.length) {
    const end = number() + at;
    if (end > b.length || end - at < 36) throw new Error('the answer broke off');
    yield [cidText(b.subarray(at, at + 36)), b.slice(at + 36, end), b.subarray(at + 4, at + 36)];
    at = end;
  }
}

/// Whether these bytes have this hash: what is kept must be right, or it would
/// be wrong again each time. Where the browser cannot say, nothing is kept, and
/// what uses a block checks it, as always.
async function matches(b, hash) {
  if (!crypto.subtle) return true;
  const is = new Uint8Array(await crypto.subtle.digest('SHA-256', b));
  return is.every((x, i) => x === hash[i]);
}

/// How many blocks go into one request.
const TOGETHER = 128;

/// Ask the server for many small blocks at once. `took(cid, bytes)` hears of
/// each that came, from here or from there; what it does not hear of is to be
/// fetched one by one. Only while the server is the block address: another
/// one is asked for each block, and the server hears of none.
async function getTogether(cids, took) {
  if (blocksAt && blocksAt !== location.origin) return;
  const open = new Set(cids);
  const c = await shelf();
  if (c) {
    await Promise.all([...open].map(async (cid) => {
      const r = await c.match(`/ipfs/${cid}`).catch(() => null);
      if (r) { const b = new Uint8Array(await r.arrayBuffer()); open.delete(cid); took(cid, b); }
    }));
  }
  const some = async (want) => {
    // What did not fit is asked for again as long as something comes.
    while (want.length > 1) {
      const got = new Map();
      try {
        const r = await inSix(() => ask('/api/v1/blocks', { method: 'POST', credentials: 'omit', cache: 'no-store', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ cids: want }) })
          .then(async (r) => (r.ok ? new Uint8Array(await r.arrayBuffer()) : null)));
        if (!r) return;
        for (const [cid, b, hash] of carBlocks(r)) if (want.includes(cid) && await matches(b, hash)) got.set(cid, b);
      } catch (_) { return; }
      if (!got.size) return;
      for (const [cid, b] of got) took(cid, b);
      shelve(got).catch(() => {});
      want = want.filter((x) => !got.has(x));
    }
  };
  const list = [...open];
  const parts = [];
  for (let i = 0; i < list.length; i += TOGETHER) parts.push(some(list.slice(i, i + TOGETHER)));
  await Promise.all(parts);
}

/// Several blocks, in the order asked.
/// `each(i, bytes)` is called as they arrive.
async function getBlocks(cids, each) {
  const out = new Array(each ? 0 : cids.length);
  const have = new Set();
  if (cids.length > 1) {
    const at = new Map();
    cids.forEach((c, i) => at.set(c, [...(at.get(c) || []), i]));
    await getTogether(cids, (cid, b) => {
      for (const i of at.get(cid) || []) if (!have.has(i)) { have.add(i); if (each) each(i, b); else out[i] = b; }
    });
  }
  let next = 0;
  let failed = false;
  const one = async () => {
    while (next < cids.length && !failed) {
      const i = next++;
      if (have.has(i)) continue;
      try {
        const b = await getBlock(cids[i]);
        if (each) each(i, b); else out[i] = b;
      } catch (e) { failed = true; throw e; }
    }
  };
  await Promise.all(Array.from({ length: Math.min(PARALLEL, cids.length) }, one));
  return out;
}

/// Run a step of a version, or of the account pin, until it has every block it needs: each round
/// fetches the blocks it names, in parallel, and hands them over for
/// checking.
export async function untilDone(version, step, onFetch) {
  let fetched = 0;
  for (;;) {
    const r = step();
    if (!r || !r.need) return { result: r, fetched };
    const need = r.need;
    await getBlocks(need, (i, bytes) => {
      version.put(need[i], bytes);
      fetched++;
      if (onFetch) onFetch(fetched, need.length);
    });
  }
}

/// Verify one path below what the access covers: `{result, fetched}`. The
/// result is null when the version does not have what a link covers.
export function resolvePath(version, path) {
  return untilDone(version, () => version.resolve(path));
}

/// Read and verify one file.
export function readPath(version, path, onFetch) {
  return untilDone(version, () => version.read(path), onFetch);
}

/// Walk from `tip` back over every parent to version 1, verifying every
/// record and every link, and check that `target` is among them. Calls
/// `progress(n)` as it goes. Returns the number of records.
export async function walkHistory(pin, tip, target, progress) {
  const line = history(pin, tip);
  let [found, count] = [false, 0];
  while (!line.done) {
    for (const x of await line.more(25)) {
      count++;
      if (x.cid === target.cid) found = true;
    }
    if (progress) progress(count);
  }
  if (!found) throw new Error(`version ${target.v.n} is not in this history`);
  return count;
}

// --- Passkey keychain -----------------------------------------------------------------------

export function passkeySupported() {
  return !!(window.PublicKeyCredential && navigator.credentials);
}

function random(n) {
  return crypto.getRandomValues(new Uint8Array(n));
}

/// Ask a passkey for its PRF output. `credId` null lets the user pick one.
async function prfFor(credId) {
  await ready;
  const a = await navigator.credentials.get({
    publicKey: {
      challenge: random(32),
      allowCredentials: credId ? [{ type: 'public-key', id: credId }] : [],
      userVerification: 'required',
      extensions: { prf: { eval: { first: K.keychain_salt() } } },
    },
  });
  const r = a.getClientExtensionResults();
  if (!r.prf || !r.prf.results || !r.prf.results.first) {
    throw new Error('This passkey or browser does not support the PRF extension, so it cannot hold your key. Save the key file instead.');
  }
  return { id: new Uint8Array(a.rawId), prf: new Uint8Array(r.prf.results.first) };
}

/// Create a passkey and store this device's seed, encrypted under it.
export async function passkeyCreate() {
  await ready;
  // A key made for this passkey is kept only once the passkey holds it.
  const seed = (await getSeed()) || K.seed_new();
  // The browser refuses a second one on a device that has one already.
  const has = (await waysBack()).passkeys.map((p) => ({ type: 'public-key', id: K.b64url_decode(p.credential) }));
  const name = `kunai key, ${new Date().toISOString().slice(0, 10)}`;
  const cred = await navigator.credentials.create({
    publicKey: {
      rp: { name: 'kunai' },
      user: { id: random(16), name, displayName: name },
      excludeCredentials: has,
      challenge: random(32),
      pubKeyCredParams: [{ type: 'public-key', alg: -8 }, { type: 'public-key', alg: -7 }, { type: 'public-key', alg: -257 }],
      authenticatorSelection: { residentKey: 'required', userVerification: 'required' },
      extensions: { prf: { eval: { first: K.keychain_salt() } } },
    },
  });
  const ext = cred.getClientExtensionResults();
  if (!ext.prf || ext.prf.enabled === false) {
    throw new Error('This passkey does not support the PRF extension, so it cannot hold your key. Your key stays in this browser; you can save it as a file.');
  }
  const id = new Uint8Array(cred.rawId);
  // Some browsers return the PRF output at creation; others only on use.
  const prf = ext.prf.results && ext.prf.results.first ? new Uint8Array(ext.prf.results.first) : (await prfFor(id)).prf;
  const body = K.keychain_put(prf, id, seed, 0, now());
  const r = await ok(await ask('/api/v1/keychain', { method: 'PUT', body }));
  const { version } = await r.json();
  if (!(await getSeed())) {
    await keepSeed(seed);
    await book.madeHere();
  }
  if (navigator.storage && navigator.storage.persist) navigator.storage.persist().catch(() => {});
  await kvSet('passkey', { credential: K.b64url_encode(id), version, created: now(), listed: await passkeyTell(id, prf, seed) });
  await book.reopen();
  return { credential: K.b64url_encode(id) };
}

/// On a new device: pick a passkey, fetch the keychain, unwrap the seed.
export async function passkeyRestore() {
  const { id, prf } = await prfFor(null);
  const r = await ask('/api/v1/keychain', { cache: 'no-store', headers: passkeyProof(id, prf) });
  if (r.status === 401) throw new Error('No kunai key is stored with this passkey on this instance.');
  await ok(r);
  const { data, version } = await r.json();
  const kc = K.keychain_open(prf, id, K.b64url_decode(data));
  await replaceable(kc.seed);
  await keepSeed(kc.seed);
  await kvSet('passkey', { credential: K.b64url_encode(id), version, restored: now(), listed: await passkeyTell(id, prf, kc.seed) });
  await kvSet('usage', null);
  return arrive();
}

function passkeyProof(id, prf) {
  const ts = now();
  return { 'Kunai-Credential': K.b64url_encode(id), 'Kunai-Time': String(ts), 'Kunai-Signature': K.keychain_get_signature(prf, id, ts) };
}

/// Tell the instance that this passkey holds this account's key, so that it
/// can be listed and removed from another device. Whether that worked: the
/// passkey is as good without, and is told of again at the next sign-in.
async function passkeyTell(id, prf, seed) {
  try {
    const body = K.prepare_passkey(seed, 'passkey-add', id, location.origin, now());
    await ok(await ask('/api/v1/passkeys/add', { method: 'POST', headers: passkeyProof(id, prf), body }));
    return true;
  } catch (e) {
    console.warn(e);
    return false;
  }
}

/// Every way back into this account that is known here: the passkeys that the
/// instance lists, this browser's, and whether a key file or the phrase was
/// kept, which only the browser it was done in knows. `asked` is false when
/// the instance did not say.
export async function waysBack() {
  await ready;
  const [seed, here, file, phrase] = await Promise.all([getSeed(), kvGet('passkey'), kvGet('keyfile'), kvGet('phrase')]);
  if (!seed) return { passkeys: [], file: false, phrase: false, count: 0, asked: true };
  let passkeys = [];
  let asked = true;
  try {
    ({ passkeys } = await postCBOR('/api/v1/passkeys', K.prepare_passkeys(seed, location.origin, now())));
  } catch (e) {
    console.warn(e);
    asked = false;
  }
  for (const p of passkeys) p.here = p.credential === here?.credential;
  if (here && !passkeys.some((p) => p.here)) {
    // Removed from another device; or never told of, by an older app.
    if (asked && here.listed) await kvSet('passkey', null);
    else passkeys.push({ credential: here.credential, created: here.created || here.restored, here: true, unlisted: true });
  }
  return { passkeys, file: !!file, phrase: !!phrase, count: passkeys.length + (file ? 1 : 0) + (phrase ? 1 : 0), asked };
}

/// Take a passkey off this account: the instance forgets the key sealed under it.
export async function passkeyRemove(credential) {
  await ready;
  const body = K.prepare_passkey(await getSeed(), 'passkey-remove', K.b64url_decode(credential), location.origin, now());
  await ok(await ask('/api/v1/passkeys/remove', { method: 'POST', body }));
  if ((await kvGet('passkey'))?.credential === credential) await kvSet('passkey', null);
}

/// The key as 24 words, and that somebody has them on paper.
export async function phrase() {
  await ready;
  return K.seed_to_phrase(await ensureSeed());
}
export const phraseKept = () => kvSet('phrase', now());

/// Refuse to replace a key that has pins here.
async function replaceable(seed) {
  const existing = await getSeed();
  if (!existing || K.seed_to_text(existing) === K.seed_to_text(seed)) return;
  await book.open();
  if (book.seen()?.live || ((await kvGet(TAKEN)) || 0) > 0) throw new Error('This browser already holds a different key with pins. Save its key file and sign out before using another one.');
  await forget();
}

/// A key came to this device: read its list of pins.
async function arrive() {
  await book.reopen();
  await book.sync(true);
  return { pins: book.seen()?.live || 0 };
}

export async function ownership() {
  const [seed, passkey] = await Promise.all([getSeed(), kvGet('passkey')]);
  if (!seed) return { state: 'none', pins: 0 };
  await book.open();
  const pins = book.seen()?.live || 0;
  // `device`: only this browser holds the key. `file`: there is a key file, or
  // the phrase is on paper.
  const file = (await kvGet('keyfile')) || (await kvGet('phrase'));
  flag(passkey || file ? 'kept' : 'only');
  return { state: passkey ? 'secured' : file ? 'file' : 'device', passkey, pins };
}

export async function exportSeed() {
  await ready;
  const seed = await ensureSeed();
  await kvSet('keyfile', now());
  return K.seed_to_text(seed);
}

/// Take the key and everything about its pins out of this browser.
export async function signOut() {
  await forget();
  try { sessionStorage.clear(); } catch (_) { /* nothing was kept */ }
}

async function forget() {
  await globalThis.caches?.delete(KEPT).catch(() => {});
  const db = await idb();
  await new Promise((resolve, reject) => {
    const t = db.transaction('kv', 'readwrite');
    t.objectStore('kv').clear();
    t.oncomplete = () => resolve();
    t.onerror = () => reject(t.error);
  });
  flag(null);
}

export async function importSeed(text) {
  await ready;
  const seed = K.seed_from_text(text.trim());
  await replaceable(seed);
  await keepSeed(seed);
  await kvSet(/\s/.test(text.trim()) ? 'phrase' : 'keyfile', now());
  await kvSet('usage', null);
  return arrive();
}
