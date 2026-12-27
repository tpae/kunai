// The account pin in the browser: your list of pins, favorites, saved links
// and profile. A change is written to this device first, shows at once, and
// goes up after it; two devices that write at once are merged by applying
// the changes again (SPEC.md, "The account pin"). What is in the pin and how
// a change is applied is kunai-core's; this fetches, keeps and sends.
import * as kunai from './kunai.js';
import { kvGet, kvSet, kvUpdate, now } from './kunai.js';

/// Newest records of the account pin that this browser has seen.
const CACHE = 'account';
/// Changes that are not in a published version yet: `[{id, op}]`.
const QUEUE = 'account-queue';
/// Set while a key was made here and has published nothing, so that no
/// device has to look for its pins.
const FRESH = 'account-fresh';
const SYNCED = 'account-synced';
/// What each pin stores on the instance, for the plan's meter.
const STORED = 'account-stored';

const none = new Uint8Array();
const AT_ONCE = 8;

/// `phase`: closed, opening, ready, rebuilding. `found`: pins found so far
/// by a rebuild. `trouble`: why the last change is only on this device.
export const state = { phase: 'closed', found: 0, trouble: null };
let account = null;
let top = null;
/// Rows of the files of the index that were read, by the file's CID.
const files = new Map();

const changed = () => document.dispatchEvent(new Event('book-changed'));
const need = (a, step) => kunai.untilDone(a, step).then((r) => r.result);

// --- One at a time --------------------------------------------------------------------

let last = Promise.resolve();
/// Local work on `account`, in the order asked.
function inTurn(work) {
  const r = last.then(work);
  last = r.catch(() => {});
  return r;
}

const locked = (work) => (navigator.locks ? navigator.locks.request('kunai-account', work) : work());

// --- What shows -----------------------------------------------------------------------

async function look(a) {
  const t = await need(a, () => a.top());
  t.stars = new Set(t.favorites.map((f) => f.index));
  const live = new Set(t.shards.map((s) => s.cid));
  for (const cid of files.keys()) if (!live.has(cid)) files.delete(cid);
  // Files that were read stay read when a change gave them another CID.
  const again = top ? t.shards.filter((s) => !files.has(s.cid) && top.shards.some((o) => o.shard === s.shard && o.read)) : [];
  if (again.length) await read(a, again);
  for (const s of t.shards) s.read = files.has(s.cid);
  listed = null;
  return t;
}

async function read(a, shards) {
  const got = await need(a, () => a.rows(new Uint32Array(shards.map((s) => s.shard))));
  for (const g of got) files.set(shards.find((s) => s.shard === g.shard).cid, g.rows);
}

/// Favorites, saved links, profile and the number of pins; null until open.
export const seen = () => top;

/// Whether a pin comes before everything in a file that was not read: the
/// one that changed last is first, then the one with the higher number.
const before = (r, s) => r.updated > s.updated || (r.updated === s.updated && r.index > s.shard * 64 + 63);

let listed = null;
/// The pins read so far whose place in the list, newest change first, is
/// settled: `{rows, total, whole}`.
export function list() {
  if (!top) return { rows: [], total: 0, whole: false };
  if (listed) return listed;
  const rows = top.shards.filter((s) => s.read).flatMap((s) => files.get(s.cid));
  rows.sort((a, b) => b.updated - a.updated || b.index - a.index);
  const next = top.shards.find((s) => !s.read); // they are in the same order
  let n = rows.length;
  if (next) for (n = 0; n < rows.length && before(rows[n], next); n++);
  listed = { rows: n < rows.length ? rows.slice(0, n) : rows, total: top.live, whole: !next };
  return listed;
}

/// Read the files with the newest changes until the first `n` pins are
/// settled, or all are. Returns `list()`.
export async function reach(n) {
  await isOpen();
  try {
    const enough = () => !account || !top || list().whole || list().rows.length >= n;
    while (!enough()) {
      // A turn for each few files, so that a change is not kept waiting.
      await inTurn(async () => {
        if (enough()) return; // whoever was before in the queue read them
        const missing = top.shards.filter((s) => !s.read);
        // As many files as could hold the rows, and one that settles them.
        let some = 0;
        for (let left = n - list().rows.length; left > 0 && some < missing.length; some++) left -= missing[some].live;
        some = missing.slice(0, Math.min(some + 1, n === Infinity ? 32 : AT_ONCE));
        await read(account, some);
        for (const s of some) s.read = true;
        listed = null;
      });
    }
  } catch (e) {
    if (!broken(e)) throw e;
    await sync(true);
  }
  return list();
}

export const all = () => reach(Infinity);

/// One pin this browser has read about, by its ID.
export function row(pin) {
  for (const rows of files.values()) { const r = rows.find((x) => x.pin === pin); if (r) return r; }
  return (top && top.favorites.find((x) => x.pin === pin)) || null;
}

export const isFavorite = (index) => !!top && top.stars.has(index);

/// The saved link at an address of this page's host, or nothing.
export const savedAt = (link) => top?.saved.find((s) => s.link === link);

/// The profile's picture as `{bytes, type}`, or null.
export async function avatar() {
  await isOpen();
  return inTurn(() => (account ? need(account, () => account.avatar()) : null));
}

/// The first pin number that the index does not know of.
export async function next() {
  await isOpen();
  return inTurn(() => (account ? need(account, () => account.next()) : 0));
}

// --- Opening --------------------------------------------------------------------------

let opening = null;
let settle;
/// Settles once there is something to show, or nothing to show it from.
let opened = new Promise((done) => { settle = done; });

/// Settles once there is something to show, however long that takes.
export async function isOpen() {
  await open();
  await opened;
}

/// Show what this browser kept, with the changes still waiting; then ask
/// for what other devices did. Never makes a key.
export function open() {
  opening ||= (async () => {
    const seed = await kunai.getSeed();
    if (!seed) { state.phase = 'closed'; settle(); return; }
    await kunai.ready;
    state.phase = 'opening';
    const c = await kvGet(CACHE);
    const ops = (await kvGet(QUEUE)) || [];
    if (c || (await kvGet(FRESH))) {
      try {
        const a = c ? new kunai.K.Account(seed, c.generation, c.ipns, c.head, c.version, now()) : new kunai.K.Account(seed, 0, none, none, none, now());
        await inTurn(async () => {
          if (ops.length) await need(a, () => a.apply_queue(ops.map((o) => o.op)));
          top = await look(a);
          account = a;
        });
        state.phase = 'ready';
        settle();
        changed();
      } catch (e) { console.warn(e); } // the instance's copy decides
    }
    const old = now() - ((await kvGet(SYNCED)) || 0) > 60;
    if (!account || ops.length || old) sync().catch((e) => console.warn(e));
  })().catch((e) => { settle(); throw e; });
  return opening;
}

/// Another key is in this browser now, or none: forget the one before.
export async function reopen() {
  opening = null;
  account = null;
  top = null;
  listed = null;
  files.clear();
  Object.assign(state, { phase: 'closed', found: 0, trouble: null });
  opened = new Promise((done) => { settle = done; });
  await open();
}

export async function madeHere() {
  await kvSet(FRESH, true);
}

// --- Changing -------------------------------------------------------------------------

/// Make changes: they are kept on this device, show at once, and go up on
/// their own. Resolves when they are kept.
export async function change(...ops) {
  await kunai.ready;
  for (const op of ops) {
    const bad = kunai.K.check_op(op);
    if (bad) throw new Error(bad);
  }
  const kept = ops.map((op) => ({ id: crypto.randomUUID(), op }));
  await kvUpdate(QUEUE, (q) => [...(q || []), ...kept]);
  try {
    await inTurn(async () => {
      if (!account) return;
      await need(account, () => account.apply(ops));
      top = await look(account);
    });
  } catch (e) {
    if (/ at most /.test(e.message)) { // it does not fit: say so, and forget it
      const ids = new Set(kept.map((k) => k.id));
      await kvUpdate(QUEUE, (q) => (q || []).filter((x) => !ids.has(x.id)));
      throw e;
    }
    console.warn(e); // the next sync applies them again
  }
  changed();
  sync().catch((e) => console.warn(e));
}

let running = null;
let again = false;
let retry = null;

/// Bring this device and the instance's account pin together. `force` even
/// when it was just done.
export function sync(force = false) {
  if (running) { again = true; return running; }
  running = (async () => {
    do {
      again = false;
      await locked(() => together());
    } while (again || (force = false));
  })().then(() => {
    state.trouble = null;
    clearTimeout(retry);
  }, (e) => {
    state.trouble = e.message;
    clearTimeout(retry);
    retry = setTimeout(() => sync().catch(() => {}), 30_000);
    throw e;
  }).finally(() => {
    running = null;
    if (state.phase === 'rebuilding' || state.phase === 'opening') state.phase = account ? 'ready' : 'closed';
    settle();
    changed();
  });
  return running;
}

/// The files are wrong, and not only out of reach. A block the instance no
/// longer has is as good as broken; a newer kunai's files are not.
function broken(e) {
  if (/newer kunai/.test(e.message)) return false;
  return e.status ? e.status === 404 || e.status === 410 : !(e instanceof TypeError);
}

async function newest(seed, generation) {
  const pin = kunai.K.pin_id(seed, kunai.K.account_number(generation));
  try {
    return await kunai.fetchState(pin);
  } catch (e) {
    if (e.status !== 404 && e.status !== 410) throw e;
  }
  const r = await fetch(`/api/v1/pins/${pin}`, { cache: 'no-store', headers: { Accept: 'application/json' } });
  if (r.status === 404) return null;
  if (r.status === 410 || (r.ok && (await r.json()).removed)) return 'removed';
  throw new Error(`your list of pins could not be read (${r.status})`);
}

async function together() {
  const { K } = kunai;
  const seed = await kunai.getSeed();
  if (!seed) return;
  for (let tries = 0; tries < 6; tries++) {
    let generation = ((await kvGet(CACHE)) || {}).generation || 0;
    let s = await newest(seed, generation);
    while (s === 'removed') s = await newest(seed, ++generation);
    const a = s ? new K.Account(seed, generation, s.ipns, s.head, s.version, now()) : new K.Account(seed, generation, none, none, none, now());
    let lost = !s && !(await kvGet(FRESH));
    if (s) {
      try {
        const t = await need(a, () => a.top());
        // The files that were on show have to open as well.
        const shown = top ? t.shards.filter((x) => !files.has(x.cid) && top.shards.some((o) => o.shard === x.shard && o.read)) : [];
        if (shown.length) await need(a, () => a.rows(new Uint32Array(shown.map((x) => x.shard))));
      } catch (e) {
        if (!broken(e)) throw e;
        console.warn(e);
        lost = true;
      }
    }
    if (lost) {
      Object.assign(state, { phase: 'rebuilding', found: 0 });
      changed();
      const found = await scan(seed, (n) => { state.found = n; changed(); });
      await need(a, () => a.rebuild(found));
      if (!s && !a.changed()) await kvSet(FRESH, true); // a key without pins
      // Show them now: writing the list down again can wait, and can fail.
      await inTurn(async () => { top = await look(a); account = a; });
      settle();
    }
    const batch = (await kvGet(QUEUE)) || [];
    if (batch.length) for (const [i, why] of await need(a, () => a.apply_queue(batch.map((q) => q.op)))) console.warn(why, batch[i].op.op);
    if (a.changed()) {
      const full = a.is_full();
      if (full) {
        const n = await newest(seed, generation + 1);
        const r = n || { ipns: none, head: none, version: none };
        await need(a, () => a.move_on(r.ipns, r.head, r.version, now()));
      }
      a.collect();
      // Before its first version, so that no instance takes it for a pin
      // that nobody keeps.
      if (!a.versions()) await kunai.claim(a.index()).catch((e) => console.warn(e));
      await kunai.stage(a);
      const p = await need(a, () => a.publish(now()));
      try {
        if ((await kunai.upload(p)).unclaimed) await kunai.claim(a.index());
      } catch (e) {
        if (e.status === 409) { a.free(); continue; } // another device was first
        throw e;
      }
      kunai.recordSeq(p.pin, p.seq);
      await kvSet(CACHE, a.published(now()));
      if (full) await kunai.postCBOR('/api/v1/unpin', K.prepare_unpin(seed, K.account_number(generation), location.origin, undefined, now())).catch((e) => console.warn(e));
    } else if (s) {
      await kvSet(CACHE, { generation, ipns: s.ipns, head: s.head, version: s.version });
    }
    if (a.versions()) await kvSet(FRESH, null);
    const done = new Set(batch.map((q) => q.id));
    const left = await kvUpdate(QUEUE, (q) => (q || []).filter((x) => !done.has(x.id)));
    await kvSet(SYNCED, now());
    await inTurn(async () => {
      if (left.length) await need(a, () => a.apply_queue(left.map((q) => q.op)));
      top = await look(a);
      account = a;
    });
    if (left.length) again = true;
    state.phase = 'ready';
    settle();
    changed();
    await trim(seed, a).catch((e) => console.warn(e));
    return;
  }
  throw new Error('your list of pins kept changing on another device');
}

/// Only the newest versions stay: unpin the older ones.
const KEEP = 4;
async function trim(seed, a) {
  const n = a.versions();
  if (n <= KEEP) return;
  const { versions } = await kunai.getJSON(`/api/v1/pins/${a.pin()}`);
  for (const v of versions.filter((x) => !x.removed && x.n <= n - KEEP).slice(0, 8)) {
    await kunai.postCBOR('/api/v1/unpin', kunai.K.prepare_unpin(seed, a.index(), location.origin, v.cid, now()));
  }
}

// --- Finding pins without a list ------------------------------------------------------

/// Derive pins 0, 1, 2, ... and ask the instance for each, until GAP_LIMIT
/// in a row were never used. The instance sees these lookups.
async function scan(seed, progress) {
  const out = [];
  let live = 0;
  let gap = 0;
  for (let i = 0; gap < kunai.GAP_LIMIT; i += AT_ONCE) {
    const got = await Promise.all(Array.from({ length: AT_ONCE }, (_, j) => found(seed, i + j)));
    for (const op of got) {
      if (!op) { gap++; continue; }
      gap = 0;
      out.push(op);
      if (op.op === 'put') live++;
    }
    progress(live);
  }
  return out;
}

/// The change that puts pin `index` in the list as the instance has it, or
/// null when it was never used.
export async function found(seed, index) {
  const pin = kunai.K.pin_id(seed, index);
  const r = await fetch(`/api/v1/pins/${pin}`, { cache: 'no-store', headers: { Accept: 'application/json' } });
  if (r.status === 404) return null;
  if (r.status === 410) return { op: 'gone', i: index };
  const row = { i: index, name: '', kind: 'text', size: 0, n: 1, created: 0, updated: 0 };
  if (r.status === 451) return { op: 'put', row };
  if (!r.ok) throw new Error(`looking for your pins: the server answered ${r.status}`);
  const info = await r.json();
  if (info.removed) return { op: 'gone', i: index };
  Object.assign(row, { n: info.latest, created: info.created, updated: info.updated });
  try {
    // That of the default branch, or the newest that remains.
    const there = (info.versions || []).filter((x) => !x.removed && !x.denied);
    const v = there.find((x) => x.n === info.latest) || there[0];
    const version = new kunai.K.Version(kunai.K.Access.owner(seed, index), v.cid, await kunai.getBlock(v.cid));
    const m = version.meta();
    const { result } = await kunai.resolvePath(version, '');
    Object.assign(row, { name: m.title || '', kind: result.entries ? 'folder' : kunai.K.kind_of(m.title || '', m.lang), size: result.entry.size });
    if (result.entries) {
      const names = await kunai.namesOf(index, await kunai.fetchState(pin));
      Object.assign(row, { branches: names.branches.length, tags: names.tags.length });
    }
  } catch (e) { console.warn(e); } // it is listed without a name
  return { op: 'put', row };
}

// --- The plan's meter -------------------------------------------------------------------

/// What the pins read so far store, of those that count against the plan.
/// `ask(index)` is asked for at most `most` that are not known yet.
export async function stored(ask, most) {
  await reach(most);
  const known = (await kvGet(STORED)) || {};
  const { rows, total } = list();
  let bytes = 0;
  let asked = 0;
  let counted = 0;
  for (const r of rows) {
    let k = known[r.pin];
    if (!k || k.n !== r.n) {
      if (asked >= most) continue;
      asked++;
      k = { n: r.n, ...(await ask(r.index)) };
      known[r.pin] = k;
    }
    counted++;
    if (!k.linked) bytes += k.bytes;
  }
  await kvSet(STORED, known);
  return { bytes, missing: Math.max(0, total - counted) };
}
