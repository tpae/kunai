// Runs before the page is drawn: the chosen theme and which panels are open.
// Everything else waits for app.js.
(function () {
  var r = document.documentElement;
  r.classList.add('js');
  var wide = matchMedia('(min-width:1041px)').matches;
  r.dataset.side = wide ? 'open' : 'shut';
  try {
    var t = localStorage.getItem('kunai-theme');
    if (t === 'light' || t === 'dark') r.dataset.theme = t;
    var s = localStorage.getItem('kunai-side');
    if (s === 'open' || s === 'shut') r.dataset.side = s;
    if (localStorage.getItem('kunai-rail') === 'open' && wide) r.dataset.rail = 'open';
  } catch (e) { /* storage is off: follow the system and the width */ }
})();
