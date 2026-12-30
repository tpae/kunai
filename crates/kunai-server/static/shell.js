// What every page has: the theme, the way to a new pin, and whether this
// browser holds a key.
import * as kunai from './kunai.js';
import { $ } from './ui.js';

const root = document.documentElement;
const light = matchMedia('(prefers-color-scheme:light)');

function isLight() {
  const t = root.dataset.theme;
  return t === 'light' || (t !== 'dark' && light.matches);
}

function nameTheme() {
  const b = $('#theme');
  b.title = isLight() ? 'Switch to dark' : 'Switch to light';
  b.setAttribute('aria-label', b.title);
}

/// The first press leaves the system's setting; a press that lands on what
/// the system says goes back to following it.
function switchTheme() {
  const to = isLight() ? 'dark' : 'light';
  const system = light.matches ? 'light' : 'dark';
  try {
    if (to === system) localStorage.removeItem('kunai-theme'); else localStorage.setItem('kunai-theme', to);
  } catch (_) { /* storage is off: the choice lasts for this page */ }
  const change = () => { root.dataset.theme = to === system ? 'auto' : to; nameTheme(); };
  if (!document.startViewTransition || matchMedia('(prefers-reduced-motion:reduce)').matches) { change(); return; }
  root.dataset.moving = 'theme'; // the whole page as one picture
  const t = document.startViewTransition(change);
  // The page in its new colours is drawn first, whole, and the fade starts then.
  t.ready.then(() => {
    const fades = document.getAnimations().filter((a) => a.effect.pseudoElement?.startsWith('::view-transition'));
    for (const a of fades) a.pause();
    requestAnimationFrame(() => requestAnimationFrame(() => { for (const a of fades) a.play(); }));
  }, () => { /* the browser let it be: the colours change at once */ });
  t.finished.finally(() => { if (root.dataset.moving === 'theme') delete root.dataset.moving; });
}

function newPin() {
  if (document.body.dataset.page === 'editor') document.dispatchEvent(new Event('new-pin')); else location.href = '/';
}

/// The key decides which of the bar's icons there are.
async function whoIsHere() {
  const { state } = await kunai.ownership();
  if (state === 'none') delete root.dataset.key; else root.dataset.key = state === 'device' ? 'only' : 'kept';
}

export async function shell() {
  nameTheme();
  light.addEventListener('change', nameTheme);
  document.addEventListener('click', (ev) => {
    const what = ev.target.closest('[data-do]')?.dataset.do;
    if (what === 'theme') switchTheme();
    if (what === 'new' && document.body.dataset.page === 'editor' && !ev.ctrlKey && !ev.metaKey && !ev.shiftKey) { ev.preventDefault(); newPin(); }
  });
  // Browsers keep Ctrl+N and ⌘N for a new window and never tell the page.
  document.addEventListener('keydown', (ev) => {
    if (ev.code === 'KeyN' && ev.altKey && !ev.ctrlKey && !ev.metaKey && !ev.shiftKey) { ev.preventDefault(); newPin(); }
  });
  document.addEventListener('pins-changed', () => whoIsHere().catch(console.error));
  // Back to a page that the browser had kept: another tab may have signed in.
  window.addEventListener('pageshow', (ev) => {
    if (!ev.persisted) return;
    delete root.dataset.leaving;
    whoIsHere().catch(console.error);
  });
  await whoIsHere();
}
