// Every page is complete when it arrives. This adds what needs a browser:
// the shell on all of them, then what the page itself needs.
import * as kunai from './kunai.js';
import { shell } from './shell.js';

kunai.setRollbackHandler((question) => confirm(question));

const pages = {
  editor: () => import('./compose.js').then((m) => m.editorPage()),
  pin: () => import('./pin.js').then((m) => m.pinPage()),
  own: () => import('./pin.js').then((m) => m.ownPage()),
  me: () => import('./account.js').then((m) => m.mePage()),
  signin: () => import('./account.js').then((m) => m.signinPage()),
  notice: () => (document.querySelector('#removed') ? import('./pin.js').then((m) => m.offTheList()) : import('./account.js').then((m) => m.deadPage())),
  pins: () => import('./account.js').then((m) => m.pinsPage()),
};

const page = pages[document.body.dataset.page];
Promise.allSettled([shell(), page ? page() : null]).then((all) => {
  for (const r of all) if (r.status === 'rejected') console.error(r.reason);
  document.documentElement.dataset.ready = 'true';
});
