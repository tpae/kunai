// Every page is complete when it arrives. This adds what needs a browser:
// the shell on all of them, then what the page itself needs.
import * as kunai from './kunai.js';
import { shell } from './shell.js';
import { $, el, icon } from './ui.js';

kunai.setRollbackHandler((question) => confirm(question));

const pages = {
  editor: () => kunai.part('compose.js').then((m) => m.editorPage()),
  pin: () => kunai.part('pin.js').then((m) => m.pinPage()),
  own: () => kunai.part('pin.js').then((m) => m.ownPage()),
  me: () => kunai.part('account.js').then((m) => m.mePage()),
  signin: () => kunai.part('account.js').then((m) => m.signinPage()),
  notice: () => (document.querySelector('#removed') ? kunai.part('pin.js').then((m) => m.offTheList()) : kunai.part('account.js').then((m) => m.deadPage())),
  pins: () => kunai.part('account.js').then((m) => m.pinsPage()),
};

const page = pages[document.body.dataset.page];
Promise.allSettled([shell(), page ? page() : null]).then((all) => {
  for (const r of all) if (r.status === 'rejected') console.error(r.reason);
  // A page that lacks a part, or the key, cannot do its work, and says so.
  const broken = all.find((r) => r.reason?.tell)?.reason;
  if (broken) $('#main').prepend(el('div', { class: 'alert broken', role: 'alert' }, icon('alert', 20), el('span', { class: 'said' }, `${broken.message}.`),
    broken.locked ? el('button', { type: 'button', class: 'ghost strong', id: 'forget-key', onclick: async () => { await kunai.signOut(); location.href = '/signin'; } }, 'Sign out') : null));
  // Whatever is still an outline has nothing to wait for any more.
  const root = document.documentElement;
  if (root.dataset.own === 'wait') delete root.dataset.own;
  delete root.dataset.wait;
  root.dataset.ready = 'true';
});
