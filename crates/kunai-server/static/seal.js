// Building and locking a folder, off the page's own thread, so that the
// page answers while megabytes are hashed and sealed. All byte work is
// kunai-core's; this reads the files and hands over finished streams.
import init, * as K from './kunai_wasm.js';

const ready = init({ module_or_path: new URL('./kunai_wasm_bg.wasm', import.meta.url) });
let folder = null;

const waiting = () => ({ bytes: folder.waiting(), blocks: folder.waiting_blocks() });

async function read(path, file) {
  let bytes;
  try {
    bytes = new Uint8Array(await file.arrayBuffer());
  } catch (_) {
    throw new Error(`${path} could not be read. It may have changed since you picked it. Pick the folder again`);
  }
  if (bytes.length !== file.size) throw new Error(`${path} changed since you picked it. Pick the folder again`);
  return bytes;
}

/// Give megabytes back now, not when the browser next tidies up. Where
/// buffers cannot be let go of by hand, that is when.
function spent(bytes) {
  if (bytes.buffer.transfer) bytes.buffer.transfer(0);
}

/// Read a file, use its bytes, let go of them.
async function using(path, file, use) {
  const bytes = await read(path, file);
  try { return use(bytes); } finally { spent(bytes); }
}

function stream(id, origin, now) {
  const bytes = folder.body(id);
  const body = new Blob([bytes]);
  spent(bytes);
  return { command: folder.command(id, origin, now), body };
}

const DO = {
  scan: (path, file) => using(path, file, (bytes) => K.scan_file(path, bytes)),
  open: (seed, index, priv) => { folder = new K.Folder(seed, index, priv); },
  add: (path, file) => using(path, file, (bytes) => { folder.add(path, bytes); return waiting(); }),
  finish: () => { folder.finish(); return waiting(); },
  pack: (max) => { const [id, bytes] = folder.pack(max); return { id, bytes, waiting: waiting() }; },
  stream,
  arrived: (id) => { folder.arrived(id); },
  publish: (title, now) => folder.publish(title, now),
};

// One thing at a time, in the order asked.
let last = ready;
addEventListener('message', (ev) => {
  const [n, what, args] = ev.data;
  last = last.then(async () => {
    try {
      postMessage([n, null, await DO[what](...args)]);
    } catch (e) {
      postMessage([n, e.message || String(e)]);
    }
  });
});
