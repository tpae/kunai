// The recovery phrase: this browser's key as 24 words, shown once, and a few
// of them asked for, so that they are on paper before anybody counts on them.
import * as kunai from './kunai.js';
import { $, $$, el, icon } from './ui.js';

/// How many words are asked for.
const ASKED = 3;

/// `n` different places in the phrase, in order.
function some(n, of) {
  const all = new Set();
  while (all.size < n) {
    const x = crypto.getRandomValues(new Uint32Array(1))[0];
    if (x < Math.floor(2 ** 32 / of) * of) all.add(x % of);
  }
  return [...all].sort((a, b) => a - b);
}

/// Nothing of what is typed here goes to a spelling service or a list of
/// earlier entries.
export const quietly = { autocomplete: 'off', autocapitalize: 'none', autocorrect: 'off', spellcheck: 'false' };

/// Show the phrase in `box` and check that it was written down. `done` is
/// told whether it was.
export async function phraseIn(box, done) {
  const words = (await kunai.phrase()).split(' ');
  const end = (kept) => { box.replaceChildren(); box.hidden = true; done(kept); };
  const button = (id, text, solid, onclick) => el('button', { type: 'button', id, class: solid ? 'solid wide-text' : 'ghost strong', onclick }, text);

  function show() {
    const h = el('h3', { tabindex: '-1' }, 'Your recovery phrase');
    box.replaceChildren(h,
      el('p', {}, 'These 24 words are your key itself, the one this browser holds, written another way. They are not a second password. Whoever has them controls every pin you made, on any instance.'),
      el('ol', { class: 'phrase', id: 'phrase-words' }, ...words.map((w) => el('li', {}, w))),
      el('p', {}, 'Write them on paper, in this order. Do not take a picture of them or keep them where others can read. They are shown this once, and then you are asked for three of them.'),
      el('div', { class: 'two' }, button('phrase-written', 'I have written them down', true, ask), button('phrase-later', 'Not now', false, () => end(false))));
    h.focus();
  }

  function ask() {
    const places = some(ASKED, words.length);
    const wrong = el('p', { class: 'strong', role: 'alert', id: 'phrase-wrong' });
    const form = el('form', { id: 'phrase-check' },
      el('p', {}, 'Look at your paper, and type these words.'),
      ...places.map((n) => el('label', {}, el('span', {}, `Word ${n + 1}`), el('input', { type: 'text', 'data-word': String(n + 1), required: '', maxlength: '20', ...quietly }))),
      wrong,
      el('div', { class: 'two' }, el('button', { type: 'submit', class: 'solid wide-text', id: 'phrase-try' }, 'Check'), button('phrase-again', 'Show the words again', false, show)));
    form.addEventListener('submit', async (ev) => {
      ev.preventDefault();
      const bad = $$('input', form).filter((i, k) => i.value.trim().toLowerCase() !== words[places[k]]);
      if (bad.length) {
        wrong.textContent = `Word ${bad[0].dataset.word} is not right. Look at what you wrote, or see the words again.`;
        bad[0].focus();
        return;
      }
      await kunai.phraseKept();
      end(true);
    });
    box.replaceChildren(el('h3', {}, 'Is it on paper?'), form);
    $('input', form).focus();
  }

  box.hidden = false;
  show();
}

/// Ask for a phrase in `box`, and hand what was typed to `use`.
export function phraseFrom(box, use) {
  const text = el('textarea', { id: 'phrase-text', rows: '4', 'aria-label': 'The 24 words of your recovery phrase', placeholder: 'The 24 words, in order', ...quietly });
  const form = el('form', { id: 'phrase-form' }, text,
    el('button', { type: 'submit', class: 'solid wide-text', id: 'phrase-use' }, icon('key', 18), 'Sign in with these words'));
  form.addEventListener('submit', (ev) => { ev.preventDefault(); if (text.value.trim()) use(text.value, $('button', form)); });
  box.replaceChildren(form);
  box.hidden = false;
  text.focus();
}
