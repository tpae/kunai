// An older version of a text with what came later drawn in its place. The
// two are compared the way versions always are, by lines: here each line
// stands for one paragraph, heading or list item, so that neither text is
// taken apart in the middle of its markup.
import * as kunai from './kunai.js';
import { el } from './ui.js';

const plain = (n) => n.textContent.replace(/\s+/g, ' ').trim() || n.outerHTML.replace(/\s+/g, ' ');

/// The blocks of a text, with the items of its lists one by one.
const blocks = (doc) => [...doc.children].flatMap((n) => (/^[UO]L$/.test(n.tagName)
  ? [...n.children].map((li) => ({ node: li, list: n, key: `${n.tagName} ${plain(li)}` })) : [{ node: n, list: null, key: `${n.tagName} ${plain(n)}` }]));

/// Put into `doc`, an older version, what `newest` has more, marked `+ v<n>`.
export function mergeLate(doc, newest, n) {
  const [old, late] = [blocks(doc), blocks(newest)];
  const lines = (l) => l.map((b) => `${b.key}\n`).join('');
  const diff = kunai.K.line_diff(lines(old), lines(late));
  if (!diff.some((l) => l.op === '+')) return;
  const out = document.createDocumentFragment();
  let [i, j] = [0, 0];
  let into = null; // the list being filled, and the one it is a copy of
  for (const { op } of diff) {
    const b = op === '+' ? late[j] : old[i];
    if (op !== '+') i++;
    if (op !== '-') j++;
    if (!b) continue;
    const node = op === '+' ? marked(b.node, n) : b.node;
    if (!b.list) { into = null; out.append(node); continue; }
    if (into?.tagName !== b.list.tagName) { into = b.list.cloneNode(false); out.append(into); }
    into.append(node);
  }
  doc.replaceChildren(out);
}

function marked(node, n) {
  const since = el('span', { class: 'since' }, `+ v${n}`);
  // What scrolls sideways would cut the mark off.
  const box = /^(PRE|TABLE|HR|BLOCKQUOTE)$/.test(node.tagName) ? el('div', {}, node) : node;
  box.classList.add('late');
  box.prepend(since);
  return box;
}
