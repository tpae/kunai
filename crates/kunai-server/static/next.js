// Every page is complete when it arrives. This adds what needs a browser:
// the line on all of them, then what the page itself needs.
import * as kunai from './kunai.js';
import * as book from './book.js';
import { wireLine, rest, resting } from './line.js';
import { $, el, copy, flash } from './ui.js';

kunai.setRollbackHandler((question) => confirm(question));

const pages = {
  editor: () => kunai.part('write.js').then((m) => m.editorPage()),
  pin: () => kunai.part('read.js').then((m) => m.pinPage()),
  own: () => kunai.part('read.js').then((m) => m.ownPage()),
  me: () => kunai.part('you.js').then((m) => m.mePage()),
  signin: () => kunai.part('you.js').then((m) => m.signinPage()),
  notice: () => ($('#removed') ? kunai.part('read.js').then((m) => m.offTheList()) : kunai.part('you.js').then((m) => m.deadPage())),
  pins: () => kunai.part('you.js').then((m) => m.pinsPage()),
  guide: async () => {
    const b = $('#copy-install');
    if (b) b.run = async () => flash(b, (await copy(document.body.dataset.install)) ? 'Copied' : 'Copy failed');
  },
};

wireLine();
const page = pages[document.body.dataset.page];
Promise.allSettled([kunai.getSeed().then((s) => s && book.isOpen()), page ? page() : null]).then((all) => {
  for (const r of all) if (r.status === 'rejected') console.error(r.reason);
  // A page that lacks a part, or the key, cannot do its work, and says so.
  const broken = all.find((r) => r.reason?.tell)?.reason;
  if (broken) {
    $('#main').prepend(el('div', { class: 'alert broken', role: 'alert' }, `${broken.message}.`));
    if (broken.locked) rest({ ...resting(), icon: 'alert', text: 'This key cannot be opened', acts: [{ id: 'forget-key', label: 'Sign out', main: true, run: async () => { await kunai.signOut(); location.href = '/signin'; } }] });
  }
  document.documentElement.dataset.ready = 'true';
});
