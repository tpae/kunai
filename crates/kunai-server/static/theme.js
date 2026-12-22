// Runs before the page is drawn: the chosen theme and which panels are open.
// Everything else waits for app.js.
(function () {
  var r = document.documentElement;
  r.classList.add('js');
  try {
    var t = localStorage.getItem('kunai-theme');
    if (t === 'light' || t === 'dark') r.dataset.theme = t;
    if (localStorage.getItem('kunai-side') === 'open') r.dataset.side = 'open';
    if (localStorage.getItem('kunai-rail') === 'open' && matchMedia('(min-width:1041px)').matches) r.dataset.rail = 'open';
  } catch (e) { /* storage is off: follow the system, panels shut */ }
})();
