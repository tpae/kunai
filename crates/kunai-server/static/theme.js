// Runs before the page is drawn: the chosen theme, which panels are open, and
// whether this browser holds a key. The server cannot know that, so its page is
// for nobody; with a key the page starts in its owner's shape, with an outline
// where the content will be, and never shows the other. Nothing here says whose
// key it is. Everything else waits for app.js.
(function () {
  var r = document.documentElement;
  var d = r.dataset;
  r.classList.add('js');
  var wide = matchMedia('(min-width:1041px)').matches;
  d.side = wide ? 'open' : 'shut';
  if (/Mac|iPhone|iPad/.test(navigator.platform || '')) d.mac = '';
  var key = null;
  try {
    var t = localStorage.getItem('kunai-theme');
    if (t === 'light' || t === 'dark') d.theme = t;
    var s = localStorage.getItem('kunai-side');
    if (s === 'open' || s === 'shut') d.side = s;
    if (localStorage.getItem('kunai-rail') === 'open' && wide) d.rail = 'open';
    key = localStorage.getItem('kunai-key');
    // How many rows each list had: beside every page, favorites, saved links, pins.
    var rows = (localStorage.getItem('kunai-rows') || '').split(' ');
  } catch (e) { /* storage is off: follow the system and the width */ }
  var own = /^\/[pv]\//.test(location.pathname);
  var change = /^#new-version=./.test(location.hash) && location.pathname === '/';
  if (change) d.change = 'wait'; // until its text is there
  if (key === 'kept' || key === 'only') {
    d.key = key;
    // What is still an outline. Each part takes its word out when it is there.
    d.wait = own ? 'side who main rail' : /^\/(pins|me)$/.test(location.pathname) ? 'side who main' : 'side who';
    ['side', 'stars', 'saved', 'pins', 'chars'].forEach(function (n, i) { if (/^\d$/.test(rows[i])) d['n' + n[0].toUpperCase() + n.slice(1)] = rows[i]; });
    if (own) d.own = 'wait';
  }

  /// Give up on the outlines: the page as the server sent it is right for
  /// whoever cannot run the rest.
  function giveUp() { if (d.wait) { delete d.wait; delete d.own; } }
  addEventListener('error', function (ev) { if (ev.target && ev.target.localName === 'script') giveUp(); }, true);

  // From page to page. The style sheet says what moves; this drops the sizes
  // that browsers would animate too, and holds the sidebar and the title of
  // before in their places until this page has its own.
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
        var part = of === '::view-transition-old(side)' ? 'side' : of === '::view-transition-old(pin-title)' ? 'main' : null;
        if (!part || !d.wait || d.wait.split(' ').indexOf(part) < 0) return;
        a.pause();
        var go = function () { watch.disconnect(); clearTimeout(late); a.play(); };
        var watch = new MutationObserver(function () { if (!d.wait || d.wait.split(' ').indexOf(part) < 0) go(); });
        watch.observe(r, { attributes: true, attributeFilter: ['data-wait'] });
        var late = setTimeout(go, 1000);
      });
    }).catch(function () { /* the browser let it be: the page changes as it did */ });
  });
})();
