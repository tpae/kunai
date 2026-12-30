// Runs before the page is drawn: the chosen theme, and whether this browser holds a key. The server cannot know that, so its page is
// for nobody; with a key the page starts in its owner's shape, with an outline
// where the content will be, and never shows the other. Nothing here says whose
// key it is. Everything else waits for app.js.
(function () {
  var r = document.documentElement;
  var d = r.dataset;
  r.classList.add('js');
  var key = null;
  try {
    var t = localStorage.getItem('kunai-theme');
    if (t === 'light' || t === 'dark') d.theme = t;
    key = localStorage.getItem('kunai-key');
    var rows = localStorage.getItem('kunai-rows'); // how many the list of pins had
  } catch (e) { /* storage is off: follow the system */ }
  var own = /^\/[pv]\//.test(location.pathname);
  var change = /^#new-version=./.test(location.hash) && location.pathname === '/';
  if (change) d.change = 'wait'; // until its text is there
  if (key === 'kept' || key === 'only') {
    d.key = key;
    // What is still an outline, until its script takes the word out.
    if (own || /^\/(pins|me)$/.test(location.pathname)) d.wait = 'main';
    if (/^\d$/.test(rows)) d.rows = rows;
    if (own) d.own = 'wait';
  }

  /// Give up on the outlines: the page as the server sent it is right for
  /// whoever cannot run the rest.
  function giveUp() { if (d.wait) { delete d.wait; delete d.own; } }
  addEventListener('error', function (ev) { if (ev.target && ev.target.localName === 'script') giveUp(); }, true);

  // From page to page. The style sheet says what moves; this drops the sizes
  // that browsers would animate too, and holds the title of before in its place
  // until this page has its own.
  // The browser may drop a move between pages at any time, on either page. Then
  // the page changes as it did before there were any, and nothing went wrong.
  function drops(v) { [v.ready, v.finished, v.updateCallbackDone].forEach(function (p) { if (p) p.catch(function () {}); }); }
  addEventListener('pageswap', function (ev) { if (ev.viewTransition) drops(ev.viewTransition); });
  addEventListener('pagereveal', function (ev) {
    var v = ev.viewTransition;
    if (!v) return;
    drops(v);
    v.ready.then(function () {
      document.getAnimations().forEach(function (a) {
        var of = (a.effect && a.effect.pseudoElement) || '';
        if (/^::view-transition-group/.test(of)) {
          a.effect.setKeyframes(a.effect.getKeyframes().map(function (k) { return { offset: k.offset, easing: k.easing, transform: k.transform }; }));
        }
        if (of !== '::view-transition-old(pin-title)' || !d.wait) return;
        a.pause();
        var go = function () { watch.disconnect(); clearTimeout(late); a.play(); };
        var watch = new MutationObserver(function () { if (!d.wait) go(); });
        watch.observe(r, { attributes: true, attributeFilter: ['data-wait'] });
        var late = setTimeout(go, 1000);
      });
    }).catch(function () { /* the browser let it be: the page changes as it did */ });
  });
})();
