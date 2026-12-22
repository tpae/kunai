// kunai browser glue. Everything that touches bytes goes through the WASM
// module (kunai-core); this file only moves bytes between the network,
// IndexedDB, WebAuthn and the page. No framework, no third-party code.

import init, * as K from './kunai_wasm.js';

export { K };
export const ready = init({ module_or_path: new URL('./kunai_wasm_bg.wasm', import.meta.url) });
export const now = () => Math.floor(Date.now() / 1000);
export const GAP_LIMIT = 20;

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

// --- Network ------------------------------------------------------------------

async function ok(r) {
  if (r.ok) return r;
  let msg = `${r.status}`;
  try { msg = (await r.json()).message || msg; } catch (_) { /* not JSON */ }
  const e = new Error(msg);
  e.status = r.status;
  throw e;
}

export async function getBytes(path) {
  const r = await ok(await fetch(path, { cache: 'no-store' }));
  return new Uint8Array(await r.arrayBuffer());
}

export async function getJSON(path) {
  return (await ok(await fetch(path, { cache: 'no-store' }))).json();
}

export async function postCBOR(path, body) {
  // A write refused for coming too soon did nothing: when the wait the
  // server names is short, sit it out rather than hand it to a person.
  for (let tries = 0; ; tries++) {
    const r = await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/cbor' }, body });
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

export async function getSeed() {
  return kvGet('seed');
}

export async function ensureSeed() {
  await ready;
  let seed = await kvGet('seed');
  if (!seed) {
    seed = K.seed_new();
    await kvSet('seed', seed);
    // Ask the browser not to evict this origin's storage (Safari deletes
    // script-written storage after 7 days without a visit otherwise).
    if (navigator.storage && navigator.storage.persist) navigator.storage.persist().catch(() => {});
  }
  return seed;
}

export async function localPins() {
  return (await kvGet('pins')) || [];
}

export async function rememberPin(entry) {
  const pins = await localPins();
  const i = pins.findIndex((p) => p.pin === entry.pin);
  if (i >= 0) pins[i] = { ...pins[i], ...entry }; else pins.push(entry);
  await kvSet('pins', pins);
}

/// The entry of one pin this browser knows.
export async function localPin(pin) {
  return (await localPins()).find((p) => p.pin === pin) || null;
}

export async function forgetPin(pin) {
  await kvSet('pins', (await localPins()).filter((p) => p.pin !== pin));
}

/// The index of a pin this seed owns.
export async function indexOf(seed, pin) {
  const local = (await localPins()).find((p) => p.pin === pin);
  if (local) return local.index;
  const next = (await kvGet('next')) || 0;
  const i = K.find_index(seed, pin, next + 4096);
  if (i === undefined || i === null) throw new Error('This pin was not made with the key in this browser.');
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

/// Remember a head sequence this browser just wrote (publish, new version,
/// replace share link): the server accepted it, so it is the newest known.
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
  const ipns = await getBytes(`/api/v1/ipns/${pin}`);
  const info = K.verify_ipns(pin, ipns, now());
  checkFresh(pin, Number(info.sequence));
  const head = await getBytes(`/api/v1/blocks/${info.head}`);
  const h = K.verify_head(pin, info.head, head);
  const version = await getBytes(`/api/v1/blocks/${h.version}`);
  const v = K.verify_version(pin, h.version, version);
  return { ipns, head, version, info, h, v, headCid: info.head };
}

// --- Publishing ---------------------------------------------------------------------------

/// The next unused pin of this key, set aside for the caller.
export async function takeIndex() {
  const seed = await ensureSeed();
  let index = (await kvGet('next')) || 0;
  while (await pinExists(K.pin_id(seed, index))) index++;
  await kvSet('next', index + 1);
  return { seed, index, pin: K.pin_id(seed, index) };
}

/// Give back an index nothing was published at, if it was the last taken.
export async function returnIndex(index) {
  if ((await kvGet('next')) === index + 1) await kvSet('next', index);
}

/// Prepare a new pin. Links are known before anything is uploaded.
export async function prepareNew(text, lang, title, priv) {
  const { seed, index } = await takeIndex();
  const empty = new Uint8Array();
  const p = K.prepare_publish(seed, index, text, lang, title || undefined, priv, empty, empty, empty, now());
  return { ...p, index, private: priv, title: title || null, kind: K.kind_of(title || '', lang), links: linksFor(p.pin, p.version, p.link_key) };
}

export function linksFor(pin, version, key) {
  const base = location.origin;
  return {
    // The key goes after the #: browsers do not send that part, so opening
    // the link never gives kunai the key.
    share: K.format_link(base, pin, key || undefined, true),
    latest: `${base}/p/${pin}`,
    permanent: `${base}/v/${version}` + (key ? `#k=${key}` : ''),
  };
}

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

/// Publish a new pin. The link is known, shown and copied (`onPrepared`)
/// before the upload starts. On failure the error carries `prepared`, so
/// the same pin can be retried with `retryNew` and the shown link stays valid.
export async function publishNew(text, lang, title, priv, { onPrepared, onRetry } = {}) {
  for (let i = 0; i < 16; i++) {
    const p = await prepareNew(text, lang, title, priv);
    if (onPrepared) onPrepared(p);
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
  await upload(p, { onRetry });
  recordSeq(p.pin, p.seq);
  await remembered(p);
  return p;
}

/// Keep what a list of pins shows about a pin that was just published.
async function remembered(p) {
  const at = now();
  const entry = { pin: p.pin, index: p.index, private: p.private, title: p.title || null, kind: p.kind, n: p.n, updated: at };
  if (p.n === 1) entry.created = at;
  await rememberPin(entry);
  await kvSet('usage', null);
}

/// Publish a folder whose blocks are all staged: `sign(title, now)` gives
/// its signed publish. `at` is what `takeIndex` returned.
export async function publishFolder(sign, at, title, priv, { onRetry } = {}) {
  const p = await sign(title || undefined, now());
  const out = { ...p, index: at.index, private: priv, title: title || null, kind: 'folder', links: linksFor(p.pin, p.version, p.link_key) };
  return retryNew(out, { onRetry });
}

export async function publishVersion(pin, text, lang, title, { onRetry } = {}) {
  const seed = await ensureSeed();
  const index = await indexOf(seed, pin);
  for (let i = 0; i < 3; i++) {
    const s = await fetchState(pin);
    const p = K.prepare_publish(seed, index, text, lang, title || undefined, s.h.private, s.ipns, s.head, s.version, now());
    try {
      await upload(p, { onRetry });
      recordSeq(pin, p.seq);
      const out = { ...p, index, private: s.h.private, title: title || null, kind: K.kind_of(title || '', lang), links: linksFor(pin, p.version, p.link_key) };
      await remembered(out);
      return out;
    } catch (e) {
      if (e.status !== 409) throw e; // 409: someone published in between; rebase
    }
  }
  throw new Error('The pin kept changing. Try again.');
}

export async function revoke(pin) {
  const seed = await ensureSeed();
  const index = await indexOf(seed, pin);
  const s = await fetchState(pin);
  const p = K.prepare_revoke(seed, index, s.ipns, s.head, s.version, now());
  await postCBOR('/api/v1/revoke', p.body);
  recordSeq(pin, p.seq);
  await rememberPin({ pin, index, off: null });
  return { ...p, links: linksFor(pin, s.h.version, p.link_key) };
}

/// Turn a pin's link off: a new key that nobody is given. The owner still
/// opens the pin, from the seed.
export async function turnOff(pin) {
  const r = await revoke(pin);
  await rememberPin({ pin, off: Number(r.generation) });
  return r;
}

export async function unpin(pin, versionCid) {
  const seed = await ensureSeed();
  const index = await indexOf(seed, pin);
  const body = K.prepare_unpin(seed, index, location.origin, versionCid || undefined, now());
  const r = await postCBOR('/api/v1/unpin', body);
  if (!versionCid) await forgetPin(pin);
  await kvSet('usage', null);
  return r;
}

/// Plan, limits and usage of this key's account on this instance, or, with
/// an index, of one of its pins. Signed by the account's or the pin's key.
async function usageOf(seed, index) {
  return postCBOR('/api/v1/usage', K.prepare_usage(seed, index, location.origin, now()));
}

const USAGE_MINUTES = 10;
const USAGE_PINS = 8;

/// What this key's pins hold on this instance. An account's own usage
/// counts the pins linked to it, and a pin made in a browser is linked to
/// none, so those are asked one by one: the answers are kept until the pin
/// changes. Never creates a key. Null when there is none.
export async function usage() {
  const seed = await getSeed();
  if (!seed) return null;
  await ready;
  const kept = await kvGet('usage');
  if (kept && now() - kept.at < USAGE_MINUTES * 60) return kept;
  const account = await usageOf(seed);
  let bytes = account.usage.bytes || 0;
  let asked = 0;
  let missing = 0;
  for (const p of await localPins()) {
    let stored = p.stored;
    if (!stored || stored.n !== p.n) {
      if (asked >= USAGE_PINS) { missing++; continue; }
      asked++;
      const u = await usageOf(seed, p.index);
      stored = { n: p.n, bytes: u.usage.bytes || 0, linked: !!u.account };
      await rememberPin({ pin: p.pin, stored });
    }
    if (!stored.linked) bytes += stored.bytes;
  }
  const max = account.limits.live_bytes_per_account;
  const out = { at: missing ? 0 : now(), account, bytes, max, missing, percent: max ? Math.min(100, Math.ceil((bytes / max) * 100)) : null };
  await kvSet('usage', out);
  return out;
}

/// The current share key of a pin this device owns, read from its head record.
export async function currentKey(pin) {
  const seed = await ensureSeed();
  const index = await indexOf(seed, pin);
  const s = await fetchState(pin);
  return s.h.private ? K.link_key(seed, index, s.h.generation) : null;
}

/// Read a version of an owned pin (for "New version": prefill and diff).
export async function openOwn(pin, versionCid) {
  const seed = await ensureSeed();
  const index = await indexOf(seed, pin);
  const s = await fetchState(pin);
  const cid = versionCid || s.h.version;
  const vbytes = cid === s.h.version ? s.version : await getBytes(`/api/v1/blocks/${cid}`);
  const v = K.verify_version(pin, cid, vbytes);
  if (v.tree) throw new Error('This pin is a folder. Its new versions come from the terminal: kunai update <link> ., or git push.');
  const content = await getBytes(`/api/v1/blocks/${v.content}`);
  return K.open_own(seed, index, cid, vbytes, content);
}

/// The text of any version of a pin whose state is verified, with the
/// link's key or, for its owner, from the seed.
export async function openVersion(state, cid, key, index) {
  const pin = state.h.pin;
  const vbytes = cid === state.h.version ? state.version : await getBlock(cid);
  const v = K.verify_version(pin, cid, vbytes);
  const content = await getBlock(v.content);
  if (!v.private) return K.open_public(cid, vbytes, content);
  if (key) return K.open_private(pin, key, state.headCid, state.head, cid, vbytes, content);
  return K.open_own(await getSeed(), index, cid, vbytes, content);
}

/// The derivation index of `pin` if the key on this device made it, else
/// null. Never creates a key: viewing a page must not.
export async function ownedIndex(pin) {
  const seed = await getSeed();
  if (!seed) return null;
  await ready;
  const local = (await localPins()).find((p) => p.pin === pin);
  if (local) return local.index;
  const next = (await kvGet('next')) || 0;
  const i = K.find_index(seed, pin, next + GAP_LIMIT);
  return i === undefined ? null : i;
}

/// The renderer (kunai-render in its own WASM module), loaded on first use.
/// Only pages that decrypt in the browser, and the preview, need it.
const loaded = {};
function lazily(name) {
  loaded[name] ||= (async () => {
    const m = await import(`./${name}.js`);
    await m.default({ module_or_path: new URL(`./${name}_bg.wasm`, import.meta.url) });
    return m;
  })();
  return loaded[name];
}
export const renderer = () => lazily('kunai_render_wasm');

/// What of a folder is left out by default; only the folder chooser needs it.
export const picker = () => lazily('kunai_pick_wasm');

/// Find this seed's pins on the server: derive pins 0, 1, 2, ... and stop
/// after GAP_LIMIT unused indices in a row. The server sees these lookups.
export async function discoverPins(seed) {
  await ready;
  const known = new Map((await localPins()).map((p) => [p.pin, p]));
  const found = [];
  let gap = 0;
  for (let i = 0; gap < GAP_LIMIT; i++) {
    const pin = K.pin_id(seed, i);
    const r = await fetch(`/api/v1/pins/${pin}`, { cache: 'no-store' });
    if (r.status === 404) { gap++; continue; }
    gap = 0;
    if (r.ok) {
      const info = await r.json();
      if (!info.removed) found.push({ ...known.get(pin), pin, index: i, private: info.private, created: info.created, updated: info.updated, ...(await listed(seed, i, pin, info)) });
    }
  }
  const next = found.length ? Math.max(...found.map((p) => p.index)) + 1 : 0;
  return { found, next };
}

/// The name and kind of a pin's newest version, from its signed record.
async function listed(seed, index, pin, info) {
  try {
    const m = K.own_meta(seed, index, info.version, await getBlock(info.version));
    return { title: m.title || null, kind: m.tree ? 'folder' : K.kind_of(m.title || '', m.lang), n: m.n };
  } catch (_) {
    return { title: info.versions?.[0]?.title || null, kind: 'text', n: info.latest };
  }
}

/// Bring the list of pins up to date with what the key's other devices did.
/// Only for a key that has other devices, and not more than now and then:
/// the instance sees these lookups.
export async function syncPins() {
  const o = await ownership();
  if (o.state !== 'secured' && o.state !== 'file') return false;
  const last = (await kvGet('synced')) || 0;
  if (now() - last < 300) return false;
  await kvSet('synced', now());
  const { found, next } = await discoverPins(await getSeed());
  await kvSet('pins', found);
  await kvSet('next', Math.max(next, (await kvGet('next')) || 0));
  return true;
}

// --- Verification for the verified panel and browser-only links ---------------------------

/// Verify a pin from raw blocks: IPNS → head → version chain → content hash.
/// With `key` (from #k=), decrypt the selected version locally.
export async function verifyAndOpen(pin, versionCid, key) {
  const s = await fetchState(pin);
  const steps = [];
  steps.push(`IPNS record signed by ${pin.slice(0, 12)}…, sequence ${s.info.sequence}`);
  steps.push(`Head record ${s.headCid.slice(0, 16)}… signed by the same key, naming version ${s.v.n} as the latest`);
  // The shown version first: its own record, signed by the pin's key. The
  // links back through the history are walked on demand (walkHistory), so
  // a long history costs nothing until asked for.
  const cid = versionCid || s.h.version;
  let target;
  if (cid === s.h.version) {
    target = { cid, bytes: s.version, v: s.v };
  } else {
    const bytes = await getBytes(`/api/v1/blocks/${cid}`);
    target = { cid, bytes, v: K.verify_version(pin, cid, bytes) };
    if (target.v.n >= s.v.n) throw new Error('This version is not older than the latest one.');
  }
  steps.push(`Version record ${cid.slice(0, 16)}… (version ${target.v.n}) signed by the same key`);
  let opened = null;
  let contentOk = false;
  let wrongKey = false;
  try {
    const content = await getBytes(`/api/v1/blocks/${target.v.content}`);
    K.check_block(target.v.content, content);
    contentOk = true;
    steps.push(`Content ${target.v.content.slice(0, 16)}… matches its hash`);
    if (target.v.tree) {
      steps.push('A repository: its root tree is checked path by path below');
    } else if (target.v.private) {
      if (key) {
        // Everything above is checked already, so what fails here is the key.
        try {
          opened = K.open_private(pin, key, s.headCid, s.head, target.cid, target.bytes, content);
          steps.push('Decrypted in this browser');
        } catch (_) {
          wrongKey = true;
        }
      }
    } else {
      opened = K.open_public(target.cid, target.bytes, content);
    }
  } catch (e) {
    if (e.status === 404 || e.status === 410) steps.push('Content was removed by its author');
    else throw e;
  }
  return { state: s, target, opened, contentOk, wrongKey, steps };
}

// --- Repositories ----------------------------------------------------------------------

/// A block by CID. Blocks are immutable, so the browser's cache may keep them.
export async function getBlock(cid) {
  const r = await ok(await fetch(`/api/v1/blocks/${cid}`));
  return new Uint8Array(await r.arrayBuffer());
}

/// A verified repository version, from `verifyAndOpen`'s result: the head
/// and version records are checked by the wasm module, and so is the
/// previous record (for the commit's parent) when it is still stored.
export async function openRepo(verified, key) {
  const s = verified.state;
  const t = verified.target;
  const repo = new K.Repo(t.v.pin, key || undefined, s.headCid, s.head, t.cid, t.bytes);
  if (t.v.prev) {
    try { repo.set_prev(t.v.prev, await getBlock(t.v.prev)); } catch (e) { if (!(e.status === 404 || e.status === 410)) throw e; }
  }
  return repo;
}

/// Run a repository step until it has every block it needs: each round
/// fetches the blocks it names, in parallel, and hands them over for
/// checking.
async function untilDone(repo, step, onFetch) {
  let fetched = 0;
  for (;;) {
    const r = step();
    if (!r.need) return { result: r, fetched };
    const need = r.need;
    for (let i = 0; i < need.length; i += 8) {
      const batch = need.slice(i, i + 8);
      const bytes = await Promise.all(batch.map(getBlock));
      batch.forEach((c, j) => repo.put(c, bytes[j]));
      fetched += batch.length;
      if (onFetch) onFetch(fetched, need.length);
    }
  }
}

/// Verify one path of a repository version: `{result, fetched}`.
export function repoResolve(repo, path) {
  return untilDone(repo, () => repo.resolve(path));
}

/// Read and verify one file of a repository version.
export function repoRead(repo, path, onFetch) {
  return untilDone(repo, () => repo.read(path), onFetch);
}

/// Walk the chain from the latest version back to version 1, verifying
/// every record and every link, and check that `target` is in it. Calls
/// `progress(n)` as it goes. Returns the number of records.
export async function walkHistory(pin, state, target, progress) {
  let child = { cid: state.h.version, bytes: state.version, v: state.v };
  let found = child.cid === target.cid;
  let count = 1;
  while (child.v.prev) {
    const cid = child.v.prev;
    const bytes = await getBytes(`/api/v1/blocks/${cid}`);
    const v = K.verify_version(pin, cid, bytes);
    K.verify_link(child.cid, child.bytes, cid, bytes);
    child = { cid, bytes, v };
    count++;
    if (cid === target.cid) found = true;
    if (progress && count % 25 === 0) progress(count);
  }
  if (!found) throw new Error(`version ${target.v.n} is not in this pin's history`);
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
  const seed = (await kvGet('seed')) || K.seed_new();
  const cred = await navigator.credentials.create({
    publicKey: {
      rp: { name: 'kunai' },
      user: { id: random(16), name: 'kunai key', displayName: 'kunai key' },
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
  const next = (await kvGet('next')) || 0;
  const body = K.keychain_put(prf, id, seed, next, 0, now());
  const r = await ok(await fetch('/api/v1/keychain', { method: 'PUT', body }));
  const { version } = await r.json();
  await kvSet('seed', seed);
  if (navigator.storage && navigator.storage.persist) navigator.storage.persist().catch(() => {});
  await kvSet('passkey', { credential: K.b64url_encode(id), version, created: now() });
  return { credential: K.b64url_encode(id) };
}

/// On a new device: pick a passkey, fetch the keychain, unwrap the seed.
export async function passkeyRestore() {
  const { id, prf } = await prfFor(null);
  const ts = now();
  const r = await fetch('/api/v1/keychain', {
    cache: 'no-store',
    headers: {
      'Kunai-Credential': K.b64url_encode(id),
      'Kunai-Time': String(ts),
      'Kunai-Signature': K.keychain_get_signature(prf, id, ts),
    },
  });
  if (r.status === 401) throw new Error('No kunai key is stored with this passkey on this instance.');
  await ok(r);
  const { data, version } = await r.json();
  const kc = K.keychain_open(prf, id, K.b64url_decode(data));
  const existing = await kvGet('seed');
  if (existing && K.seed_to_text(existing) !== K.seed_to_text(kc.seed)) {
    const pins = await localPins();
    if (pins.length) throw new Error('This browser already holds a different key with pins. Save its key file and sign out before using another one.');
  }
  await kvSet('seed', kc.seed);
  await kvSet('passkey', { credential: K.b64url_encode(id), version, restored: now() });
  await kvSet('usage', null);
  const { found, next } = await discoverPins(kc.seed);
  await kvSet('next', Math.max(next, kc.next));
  await kvSet('pins', found);
  return { pins: found.length };
}

export async function ownership() {
  const [seed, passkey, pins] = await Promise.all([kvGet('seed'), kvGet('passkey'), localPins()]);
  if (!seed) return { state: 'none', pins };
  // `device`: only this browser holds the key. `file`: there is a key file.
  const file = await kvGet('keyfile');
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
  const db = await idb();
  await new Promise((resolve, reject) => {
    const t = db.transaction('kv', 'readwrite');
    t.objectStore('kv').clear();
    t.oncomplete = () => resolve();
    t.onerror = () => reject(t.error);
  });
}

export async function importSeed(text) {
  await ready;
  const seed = K.seed_from_text(text.trim());
  const pins = await localPins();
  const existing = await kvGet('seed');
  if (existing && pins.length && K.seed_to_text(existing) !== K.seed_to_text(seed)) {
    throw new Error('This browser already holds a different key with pins. Save its key file and sign out before using another one.');
  }
  if (existing && !pins.length) await kvSet('passkey', null);
  await kvSet('seed', seed);
  await kvSet('keyfile', now());
  await kvSet('usage', null);
  const { found, next } = await discoverPins(seed);
  await kvSet('next', next);
  await kvSet('pins', found);
  return { pins: found.length };
}
