// The address of a branch, a tag or a path in an own pin. The names are
// sealed: they are opened in this browser and stand behind the # of the
// address, which no browser sends. Nothing in the app leads to a branch any
// more, and the addresses that name one still open.

const BRANCHES = 'refs/heads/';
const TAGS = 'refs/tags/';
const isTag = (full) => full.startsWith(TAGS);
/// As it is said to a person.
const said = (full) => (isTag(full) ? full.slice(TAGS.length) : full.replace(BRANCHES, ''));
/// `branch dev`, `tag v1.0`.
export const kindly = (full) => `${isTag(full) ? 'tag' : 'branch'} ${said(full)}`;

const encodePath = (p) => p.split('/').filter(Boolean).map(encodeURIComponent).join('/');

/// The one segment that stands for a name in an address: `@dev`,
/// `@feature%2Fx`, `@tags%2Fv1.0`.
function segment(full) {
  const n = said(full);
  if (isTag(full)) return `@${encodeURIComponent(`tags/${n}`)}`;
  return `@${encodeURIComponent(/^(tags|heads)\//.test(n) ? `heads/${n}` : n)}`;
}

function named(seg) {
  const n = decodeURIComponent(seg.slice(1));
  return n.startsWith('tags/') ? TAGS + n.slice(5) : BRANCHES + n.replace(/^heads\//, '');
}

/// What an address says behind the #: `{ref, path}` with the full name of a
/// branch or tag, or null for the default branch.
export function where(hash) {
  try {
    const segs = hash.replace(/^#/, '').split('/');
    const ref = segs[0].startsWith('@') && segs[0].length > 1 ? named(segs[0]) : null;
    return { ref, path: ref || segs[0] === '' ? segs.slice(1).filter(Boolean).map(decodeURIComponent).join('/') : '' };
  } catch (_) { return { ref: null, path: '' }; } // not percent-encoded
}

/// What to put behind the # for a path of a branch; '' for the top of the
/// default branch.
export function hashOf(ref, main, path) {
  const at = ref && ref !== main ? segment(ref) : '';
  return at || path ? `#${at}/${encodePath(path)}` : '';
}

/// The branch or tag in an address, or what is shown without one.
export function pick(names, ref) {
  const all = [...names.branches, ...names.tags];
  if (ref) return all.find((r) => r.full === ref) || null;
  return all.find((r) => r.full === names.default) || all[0] || null;
}
