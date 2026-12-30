// Forks in the app: a pin of one's own with what a share link shows, when the
// link allows it, and what a pin says it is a fork of. The instance sees a link
// that is read and a pin that is made; nothing it is sent names both.
import * as kunai from './kunai.js';
import { $, el, icon, size } from './ui.js';

/// Above this many bytes the terminal does it.
export const LIMIT = 64 * 1024 * 1024;
/// Versions looked at to tell whether git made any of them.
const LOOK = 400;

/// "Forked from", on every page of a fork. Its origin is asked about only when
/// somebody presses for it: two requests in a row from one address would tell
/// the instance that the two pins have to do with each other.
export function forkedFrom(version) {
  const from = version.forked();
  const box = $('#forked');
  if (!from || !box) return;
  box.hidden = false;
  const told = el('p', { class: 'told', id: 'forked-told', role: 'status' }, 'The author of this pin says so. ');
  const check = el('button', { type: 'button', class: 'linkish', id: 'forked-check' }, 'Check what can be checked');
  check.title = 'Asks this instance for the record of that version';
  told.append(check);
  check.addEventListener('click', async () => {
    check.disabled = true;
    told.textContent = 'Checking…';
    told.textContent = await originSays(from);
  });
  const whole = (id, words, value) => el('p', {}, words, el('span', { class: 'mono address', id, title: value }, value));
  box.replaceChildren(el('h2', { class: 'cap' }, 'Forked from'), whole('forked-pin', 'Pin ', from.pin), whole('forked-version', 'Version ', from.version), told);
}

const MORE = 'What it holds and when it existed cannot be checked without a link to it.';

async function originSays({ pin, version }) {
  let bytes;
  try { bytes = await kunai.getBlock(version); } catch (e) {
    return e.status === 404 || e.status === 410 || e.status === 451 ? `This instance does not have the record of that version. ${MORE}` : `It could not be asked for: ${e.message}`;
  }
  try { kunai.K.verify_version(pin, version, bytes); } catch (e) { return `The record of that version is not right: ${e.message}`; }
  return `The record of that version is there, and signed by that pin. ${MORE}`;
}

/// Whether git made one of the versions: then the history belongs to it, and
/// git is what copies that.
async function byGit(pin, { access, target, version }) {
  if (!version.meta()) return false; // a link to one path shows no history
  const line = kunai.history(pin, target);
  for (let seen = 0; !line.done;) {
    for (const x of await line.more(25)) {
      const v = new kunai.K.Version(access, x.cid, x.bytes);
      try { if (++seen > LOOK || v.meta().made === 'git') return true; } catch (_) { return true; } finally { v.free(); }
    }
  }
  return false;
}

/// "Fork", for a reader who has a key, at a link that allows it.
export async function offer(got, d) {
  const b = $('#fork');
  if (!b || !(await kunai.getSeed())) return; // the style sheet hides it
  if (!got.access.forks()) { b.hidden = true; return; }
  const words = $('span', b);
  const says = $('#fork-says');
  const terminal = (why) => {
    b.hidden = true;
    says.hidden = false;
    says.replaceChildren(`${why} In a terminal: `, el('code', { id: 'fork-command' }, 'kunai fork <this link>'));
  };
  b.addEventListener('click', async () => {
    if (b.disabled) return;
    b.disabled = true;
    says.hidden = true;
    words.textContent = 'Reading…';
    try {
      const { result } = await kunai.resolvePath(got.version, '');
      if (result.entry.size > LIMIT) { terminal(`This is ${size(result.entry.size)}, and the app forks up to ${size(LIMIT)}.`); return; }
      if (await byGit(d.pin, got)) { terminal('This is a repository, and a fork of it has its whole history.'); return; }
      const p = await kunai.fork(got.version, result.entry.size, (done, of) => { if (of) words.textContent = `Sealing ${done} of ${of}…`; });
      location.href = `/p/${p.pin}`;
    } catch (e) {
      words.textContent = 'Fork';
      says.hidden = false;
      says.replaceChildren(icon('alert', 16), `Not forked: ${e.message}`);
      b.disabled = false;
    }
  });
}
