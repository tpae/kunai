// A folder pinned from the browser: choose what goes in, then build, lock
// and send it. The blocks and the tree come from kunai-core in WebAssembly;
// this reads one file at a time, moves the finished streams to the server
// and says how far it is. Neither side ever holds the whole folder.
import * as kunai from './kunai.js';
import { $, $$, el, icon, bar, fill, size, human, count, limits, planName, fileIcon, trusted } from './ui.js';

/// Bytes of blocks in one stream, and streams on their way at once.
const STREAM = 6 * 1024 * 1024;
const AT_ONCE = 2;
const STREAM_BLOCKS = 2000;
/// How long one stream may be told to wait, in all.
const PATIENCE = 5 * 60 * 1000;
/// What the worker runs: kunai_wasm.js and seal.js as one script. No browser
/// checks the hash of what a worker's address leads to, and the worker is given
/// the seed. So the two files are fetched here, where the hash is checked, and
/// the worker gets those bytes.
let made = null;
const script = () => (made ||= Promise.all(['kunai_wasm.js', 'seal.js'].map((f) => kunai.own(f).then((r) => r.text())))
  .then((files) => trusted.createScriptURL(URL.createObjectURL(new Blob([files.join('\n')], { type: 'text/javascript' })))));

/// The worker in seal.js: `ask('add', path, file)` answers with a promise.
/// Closing it ends whatever it is doing at once, and frees its memory.
function sealer() {
  let w = null;
  let closed = false;
  const started = Promise.all([script(), kunai.core()]).then(([url, code]) => {
    if (closed) return;
    w = new Worker(url, { type: 'module' });
    w.addEventListener('message', heard);
    w.addEventListener('error', () => end(Object.assign(new Error('The folder could not be prepared in this browser'), { fatal: true })));
    w.postMessage(code);
  });
  const open = new Map();
  let n = 0;
  const end = (e) => { for (const [, no] of open.values()) no(e); open.clear(); };
  const heard = (ev) => {
    const [id, problem, value] = ev.data;
    const [yes, no] = open.get(id);
    open.delete(id);
    if (problem) no(Object.assign(new Error(problem), { fatal: true })); else yes(value);
  };
  started.catch((e) => end(Object.assign(e, { fatal: true })));
  return {
    ask: (what, ...args) => new Promise((yes, no) => {
      const id = ++n;
      open.set(id, [yes, no]);
      started.then(() => w?.postMessage([id, what, args]), () => no(new Error('The folder could not be prepared in this browser')));
    }),
    close: () => { closed = true; w?.terminate(); end(new DOMException('cancelled', 'AbortError')); },
  };
}

// --- The chooser -----------------------------------------------------------------------------

const isGit = (p) => /(^|\/)\.git(\/|$)/i.test(p);

/// Order files as the folder page will: folders first, then by name.
const byName = (a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);

export async function chooser(list, ui) {
  await kunai.ready;
  const K = kunai.K;
  const box = $('#folder');
  const max = limits();

  // One folder picked: its name is the pin's, and paths start inside it.
  const tops = new Set(list.map((f) => (f.path.includes('/') ? f.path.slice(0, f.path.indexOf('/')) : null)));
  const one = tops.size === 1 && !tops.has(null) ? [...tops][0] : null;
  const files = list.map((f) => ({ path: one ? f.path.slice(one.length + 1) : f.path, file: f.file, bytes: f.file.size }));
  const name = one || (files.length === 1 ? files[0].path : 'files');

  const ignores = files.filter((f) => /(^|\/)\.gitignore$/.test(f.path) && f.bytes < 1 << 20);
  const rules = await Promise.all(ignores.map((f) => f.file.text()));
  const why = (await kunai.picker()).left_out(files.map((f) => f.path), ignores.map((f) => f.path), rules);
  const skipped = new Map();
  files.forEach((f, i) => {
    f.on = !why[i];
    f.never = isGit(f.path);
    if (!why[i]) return;
    const s = skipped.get(why[i].at) || { name: why[i].at, why: why[i].why, files: [], bytes: 0, dir: f.path !== why[i].at, never: f.never };
    s.files.push(f);
    s.bytes += f.bytes;
    skipped.set(why[i].at, s);
  });

  const tree = { name: '', path: '', dirs: new Map(), files: [] };
  for (const f of files.filter((x, i) => !why[i])) {
    const segs = f.path.split('/');
    f.name = segs.pop();
    let at = tree;
    for (const s of segs) {
      if (!at.dirs.has(s)) at.dirs.set(s, { name: s, path: at.path ? `${at.path}/${s}` : s, dirs: new Map(), files: [] });
      at = at.dirs.get(s);
    }
    at.files.push(f);
  }
  const under = (d) => [...d.dirs.values()].flatMap(under).concat(d.files);
  const all = under(tree);
  const open = new Set();
  let job = null;
  let warned = null; // the selection with something like a key in it
  let accepted = null; // the one that goes up all the same
  let shown = false; // the row of what is left out is open
  let state = 'pick';

  const chosen = () => files.filter((f) => f.on && !f.never);
  const total = (fs) => fs.reduce((n, f) => n + f.bytes, 0);
  const tooBig = (f) => max.file_size && f.bytes > max.file_size;

  function tick(some, label, disabled) {
    const on = some.filter((f) => f.on).length;
    const checked = on === 0 ? 'false' : on === some.length ? 'true' : 'mixed';
    return el('button', { type: 'button', class: 'tick', role: 'checkbox', 'aria-checked': checked, 'aria-label': label, title: label, disabled, onclick: (ev) => {
      const b = ev.currentTarget;
      const to = checked !== 'true';
      for (const f of some) f.on = to;
      const at = $$('.tick', box).indexOf(b);
      draw();
      $$('.tick', box)[at]?.focus();
    } }, el('span', { class: 'boxed' }, marked('check', 'on'), marked('minus', 'part')));
  }
  function marked(which, cls) {
    const i = icon(which, 13);
    i.classList.add(cls);
    return i;
  }

  function dirRow(d, depth) {
    const some = under(d);
    const on = some.filter((f) => f.on).length;
    const b = el('button', { type: 'button', class: 'what dir', 'aria-expanded': String(open.has(d.path)), onclick: () => {
      if (open.has(d.path)) open.delete(d.path); else open.add(d.path);
      const at = $$('.what.dir', box).findIndex((x) => x.dataset.path === d.path);
      draw();
      $$('.what.dir', box)[at]?.focus();
    } }, icon('folderf', 18), el('span', { class: 'fname' }, d.name), marked('chev', 'turn'), el('span', { class: 'tag' }, `${on} of ${some.length}`));
    b.dataset.path = d.path;
    const li = el('li', { 'data-depth': Math.min(depth, 4), class: on ? null : 'off' }, tick(some, `Include the folder ${d.path}`), b, el('span', { class: 'bytes' }, size(total(some.filter((f) => f.on)))));
    return open.has(d.path) ? [li, ...rowsOf(d, depth + 1)] : [li];
  }
  const fileRow = (f, depth) => el('li', { 'data-depth': Math.min(depth, 4), class: f.on ? null : 'off' }, tick([f], `Include ${f.path}`),
    el('span', { class: 'what' }, icon(fileIcon(f.name), 18), el('span', { class: 'fname' }, f.name), tooBig(f) ? el('span', { class: 'tag' }, `over ${human(max.file_size)}`) : null), el('span', { class: 'bytes' }, size(f.bytes)));
  const rowsOf = (d, depth) => [...d.dirs.values()].sort(byName).flatMap((x) => dirRow(x, depth)).concat([...d.files].sort(byName).map((f) => fileRow(f, depth)));

  function skipRow(s) {
    const on = s.files.some((f) => f.on);
    const t = s.never ? el('span', { class: 'state' }) : tick(s.files, `Include ${s.name}`);
    return el('li', { class: on ? null : 'off', 'data-skip': s.name }, t,
      el('span', { class: 'what' }, icon(s.dir ? 'folderf' : fileIcon(s.name), 18), el('span', { class: 'fname' }, s.name), el('span', { class: 'tag' }, s.never ? `${s.why}, never pinned` : s.why)), el('span', { class: 'bytes' }, size(s.bytes)));
  }

  function draw() {
    const some = chosen();
    const at = $('.picks', box)?.scrollTop || 0;
    const over = overLimit(some);
    const left = [...skipped.values()].sort(byName);
    box.replaceChildren(
      el('div', { class: 'folderbar' }, tick(all, 'Every file'), icon('doc', 16), el('span', { class: 'count', role: 'status' }, String(some.length), el('span', { class: 'vh' }, ' files')), el('span', { class: 'bytes' }, size(total(some)))),
      el('ul', { class: 'picks', 'aria-label': 'Files' }, ...rowsOf(tree, 0),
        left.length ? el('li', {}, el('details', { id: 'left-out', open: shown, ontoggle: (ev) => { shown = ev.target.open; } },
          el('summary', {}, icon('minus', 18), `Left out: ${left.reduce((n, s) => n + s.files.length, 0).toLocaleString('en-US')}`, marked('chev', 'turn')), el('ul', {}, ...left.map(skipRow)))) : null));
    $('.picks', box).scrollTop = at;
    if (over) ui.say('limit', `Over the ${planName().toLowerCase()} limit`, over, [ui.plans()]); else ui.quiet('limit');
    if (warned !== signature(some)) { warned = null; accepted = null; ui.quiet('secret'); }
    ui.publish.disabled = !some.length || !!over || warned !== accepted;
    ui.idle();
  }
  const signature = (some) => some.map((f) => f.path).join('\n');

  /// What of the plan the selection breaks, in words, or nothing. Shown
  /// before anything is read or sent.
  function overLimit(some) {
    const big = some.filter(tooBig);
    const plan = `the ${planName().toLowerCase()} plan`;
    if (big.length) {
      return `${big[0].path} is ${size(big[0].bytes)}${big.length > 1 ? ` and ${count(big.length - 1, 'more file')} ${big.length === 2 ? 'is' : 'are'} too large` : ''}: ${plan} holds files up to ${human(max.file_size)}. Leave it out.`;
    }
    if (max.files_per_version && some.length > max.files_per_version) return `You picked ${count(some.length, 'file')} and ${plan} holds ${max.files_per_version.toLocaleString('en-US')} in a pin. Leave some out.`;
    const bytes = total(some);
    if (max.bytes_per_version && bytes > max.bytes_per_version) return `This pin is ${size(bytes)} and ${plan} holds ${human(max.bytes_per_version)}. Leave something out.`;
    return null;
  }

  /// Read every chosen file once, looking for keys and passwords.
  async function warnings(some) {
    const found = [];
    const w = sealer();
    try {
      for (let i = 0; i < some.length; i++) {
        const f = some[i];
        if (!f.found) f.found = await w.ask('scan', f.path, f.file);
        found.push(...f.found);
      }
    } finally {
      w.close();
    }
    return found;
  }

  // --- The upload -------------------------------------------------------------------------------

  /// `anyway`: the warning was read, and answered.
  async function submit(title, anyway = false) {
    if (state === 'up') { cancel(); return; }
    if (state !== 'pick') return;
    const some = chosen();
    if (!some.length || overLimit(some)) return;
    if (anyway) accepted = signature(some);
    if (!job) {
      state = 'check';
      ui.setBusy(true);
      ui.go('Checking', 'link', true);
      ui.publish.disabled = true;
      let found;
      try { found = await warnings(some); } catch (e) {
        state = 'pick';
        ui.setBusy(false);
        draw();
        ui.say('failed', 'Not uploaded', `${e.message}.`, [], 'failed');
        return;
      }
      state = 'pick';
      ui.setBusy(false);
      if (found.length && accepted !== signature(some)) {
        const first = found[0];
        ui.say('secret', found.length === 1 ? `${first.path}, line ${first.line} looks like a secret key` : `${found.length} lines look like secret keys`,
          [el('ul', {}, ...found.slice(0, 5).map((h) => el('li', {}, `${h.path}, line ${h.line}: ${h.kind}`))),
            'Whoever has the link can read it and keep a copy.'], [ui.button('Share anyway', () => submit(title, true), 'anyway')]);
        warned = signature(some);
        ui.publish.disabled = true;
        return;
      }
    }
    ui.quiet();
    state = 'up';
    ui.setBusy(true);
    ui.go('Cancel', 'x');
    ui.publish.disabled = false;
    addEventListener('beforeunload', stay);
    try {
      if (!job) {
        const at = await kunai.takeIndex();
        job = { at, title, files: some, total: total(some), seal: sealer(), i: 0, waiting: { bytes: 0, blocks: 0 }, whole: false, pause: 0, streams: [], sent: 0, flying: new Set(), stop: new AbortController() };
        job.seal.ask('open', at.seed, at.index).catch(() => {}); // a failure shows at the first file
      }
      job.stop = new AbortController();
      job.failed = null;
      progress();
      const p = await run(job);
      state = 'done';
      await ui.landed(p);
      job.seal.close();
      job = null;
    } catch (e) {
      if (!job) { if (e.name !== 'AbortError') console.error(e); return; }
      state = 'pick';
      ui.setBusy(false);
      if (e.fatal) {
        await drop();
        draw();
        ui.say('failed', 'Not uploaded', `${e.message}.`, [], 'failed');
      } else {
        ui.say('failed', 'The upload stopped', `${e.message}. What has arrived is kept for now: try again to go on from there.`, [ui.button('Start over', async () => { await drop(); ui.quiet(); draw(); })], 'failed');
        ui.go('Try again');
      }
    } finally {
      removeEventListener('beforeunload', stay);
    }
  }
  const stay = (ev) => ev.preventDefault();

  /// Forget the upload. Blocks already sent expire on the server.
  async function drop() {
    const j = job;
    job = null;
    if (!j) return;
    j.stop.abort();
    j.seal.close();
    await Promise.allSettled([...j.flying]);
    await kunai.returnIndex(j.at.index);
  }

  async function cancel() {
    state = 'stopping';
    ui.publish.disabled = true;
    await drop();
    state = 'pick';
    ui.setBusy(false);
    draw();
  }

  async function run(j) {
    // Streams a failed attempt left behind go first.
    for (const s of j.streams.filter((x) => !x.done)) await send(j, s);
    while (j.i < j.files.length) {
      const f = j.files[j.i];
      j.waiting = await j.seal.ask('add', f.path, f.file);
      j.i++;
      while (j.waiting.bytes >= STREAM || j.waiting.blocks >= STREAM_BLOCKS) await pack(j);
    }
    if (!j.whole) { j.waiting = await j.seal.ask('finish'); j.whole = true; }
    while (j.waiting.blocks) await pack(j);
    await Promise.all([...j.flying]);
    if (j.failed) throw j.failed;
    return kunai.publishFolder((title, now) => j.seal.ask('publish', title, now), j.at, j.title, j.total, { onRetry: (n) => ui.say('failed', 'Not up yet', `Everything has arrived. Trying again (${n})…`, [], 'unpublished') });
  }

  async function pack(j) {
    const { id, bytes, waiting } = await j.seal.ask('pack', STREAM);
    j.waiting = waiting;
    const s = { id, bytes, done: false };
    j.streams.push(s);
    await send(j, s);
  }

  /// Start a stream once there is room for it; stop at the first that fails.
  async function send(j, s) {
    while (j.flying.size >= AT_ONCE) await Promise.race(j.flying);
    if (j.failed) { await Promise.all([...j.flying]); throw j.failed; }
    const p = post(j, s).then(() => {
      s.done = true;
      j.sent += s.bytes;
      if (job === j) { j.seal.ask('arrived', s.id).catch(() => {}); progress(); }
    }, (e) => { j.failed = j.failed || e; }).finally(() => j.flying.delete(p));
    j.flying.add(p);
  }

  /// What the folder adds up to, for the server to hold against the plan
  /// before it takes a stream.
  const declared = (j) => `files=${j.files.length}; bytes=${j.files.reduce((n, f) => n + f.file.size, 0)}; largest=${j.files.reduce((n, f) => Math.max(n, f.file.size), 0)}`;

  async function post(j, s) {
    const quits = Date.now() + PATIENCE;
    for (let failures = 0; ;) {
      await sleep(j, j.pause - Date.now());
      let r = null;
      let problem;
      try {
        const { command, body } = await j.seal.ask('stream', s.id, location.origin, kunai.now());
        r = await kunai.send('/api/v1/stage/car', { method: 'POST', body, signal: j.stop.signal, headers: { 'Content-Type': 'application/vnd.ipld.car', 'Kunai-Command': command, 'Kunai-Upload': declared(j) } });
        if (r.ok) { await r.arrayBuffer(); return; } // read out, so the browser lets go of what was sent
        problem = new Error((await r.json().catch(() => ({}))).message || `the server answered ${r.status}`);
      } catch (e) {
        if (e.name === 'AbortError' || e.fatal) throw e;
        problem = new Error('The connection broke off');
      }
      // Asked to slow down: every stream waits as long as the server says.
      // That is no failure, unless it is longer than anyone would sit here.
      const asked = r && r.status === 429 ? 1000 * Number(r.headers.get('Retry-After') || 1) : 0;
      if (asked) {
        if (Date.now() + asked > quits) throw problem;
        j.pause = Math.max(j.pause, Date.now() + asked);
        continue;
      }
      if ((r && r.status < 500 && r.status !== 408) || failures >= 3) throw problem;
      await sleep(j, 1000 * 2 ** failures++);
    }
  }

  function sleep(j, ms) {
    if (!(ms > 0)) return Promise.resolve();
    return new Promise((resolve, reject) => {
      const stop = () => { clearTimeout(t); reject(new DOMException('cancelled', 'AbortError')); };
      const t = setTimeout(() => { j.stop.signal.removeEventListener('abort', stop); if (job === j) progress(); resolve(); }, ms);
      j.stop.signal.addEventListener('abort', stop, { once: true });
      if (job === j) progress();
    });
  }

  /// How far it is.
  function progress() {
    const j = job;
    // The blocks are a little more than the files: it is done when the rest is.
    const bytes = j.whole && j.streams.every((s) => s.done) && !j.waiting.blocks ? j.total : Math.min(j.total, j.sent);
    const pct = j.total ? Math.floor((bytes / j.total) * 100) : 0;
    if (!$('.upload', box)) {
      box.replaceChildren(el('div', { class: 'upload' }, el('span', { class: 'mono pct' }),
        el('div', { class: 'track', role: 'progressbar', 'aria-label': 'Upload', 'aria-valuemin': 0, 'aria-valuemax': 100 }, bar()), el('span', { class: 'mono bytes' })));
    }
    $('.upload', box).classList.toggle('paused', j.pause > Date.now() + 1500); // the server asked for it, and it goes on by itself
    $('.upload .bytes', box).textContent = `${size(bytes)} / ${size(j.total)}`;
    $('.upload .pct', box).textContent = `${pct}%`;
    $('.track', box).setAttribute('aria-valuenow', pct);
    fill($('.track', box), pct / 100);
  }

  return { name, submit, draw };
}
