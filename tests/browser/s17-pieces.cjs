// A page that can be read before all of it has come: it is sent in two pieces,
// cut before each of its elements in turn, and nothing that was painted from
// the first piece may move when the second one is there. A slow line does
// this now and then; here it is done every time. scripts/smooth.sh runs it.
const http = require('http');
const { base, person, publish, folder, run, assert } = require('./lib.cjs');

const HOST = new URL(base);
const LATER = 40;

/// The instance through a server that holds back a page from `cut.at` on.
async function pieces(cut) {
  const server = http.createServer((q, r) => {
    const ask = http.request({ host: '127.0.0.1', port: HOST.port, path: q.url, method: q.method, headers: { ...q.headers, host: HOST.host, 'accept-encoding': 'identity' } }, (a) => {
      const all = [];
      a.on('data', (d) => all.push(d));
      a.on('end', () => {
        const body = Buffer.concat(all);
        const at = /text\/html/.test(a.headers['content-type']) && cut.at ? body.indexOf(cut.at, body.indexOf('<body')) : -1;
        r.writeHead(a.statusCode, a.headers);
        if (at < 0) return r.end(body);
        r.write(body.subarray(0, at));
        setTimeout(() => r.end(body.subarray(at)), LATER);
      });
    });
    q.pipe(ask);
  });
  await new Promise((up) => server.listen(0, up));
  return server;
}

/// Runs in the page: what moved, by how much, from where to where.
function watch() {
  window.moved = [];
  const at = (r) => `${Math.round(r.x)},${Math.round(r.y)}`;
  new PerformanceObserver((l) => { for (const e of l.getEntries()) window.moved.push(`${e.value.toFixed(4)} ${e.sources.map((x) => `${x.node?.id || x.node?.className || x.node?.nodeName}: ${at(x.previousRect)} > ${at(x.currentRect)}`).join('; ')}`); }).observe({ type: 'layout-shift', buffered: true });
  // The browser's own number leaves out a box that only gets less tall.
  let was = null;
  const look = () => {
    const tall = document.querySelector('#text')?.getBoundingClientRect().height;
    if (was && tall !== was) window.moved.push(`#text: ${was} > ${tall} tall`);
    was = tall;
    requestAnimationFrame(look);
  };
  requestAnimationFrame(look);
}

run('s17-pieces', async (browser, ok) => {
  const text = publish('-', '# A letter\n\nThe harbour is quiet in winter, and the boats are up on the slip.\n').link;
  const dir = publish(folder('boat', { 'README.md': '# Tools\n\nSmall scripts.\n', 'src/main.rs': 'fn main() {}\n', 'plan.md': '# Plan\n' })).link;
  for (const [name, to, looks] of [
    ['a text by its link', new URL(text).pathname, [1440, 1000, 390]],
    ['a folder by its link', new URL(dir).pathname, [1440, 390]],
    ['home', '/', [1440, 390]],
  ]) {
    const html = await (await fetch(base + to, { headers: { accept: 'text/html' } })).text();
    const cuts = [...new Set([...html.slice(html.indexOf('<body')).matchAll(/<(?:div|main|aside|nav|header|h1|p|ul|section|button|textarea|svg\b[^>]*><use)\b[^>]*>/g)].map((m) => m[0]))];
    // And between an icon and the word beside it.
    cuts.push(...new Set([...html.matchAll(/<\/svg>(\w[^<]*<\/a>)/g)].map((m) => m[1])));
    assert(cuts.length > 10, `${name}: only ${cuts.length} places to cut`);
    const bad = [];
    await Promise.all(looks.map(async (width) => {
      const me = await person(browser, { viewport: { width, height: 844 }, bodies: false });
      const { page } = me;
      const mine = { at: null };
      const own = await pieces(mine);
      await page.goto(`http://localhost:${own.address().port}${to}`);
      await page.addInitScript(watch);
      for (const c of cuts) {
        mine.at = c;
        await page.reload();
        await page.waitForTimeout(90);
        for (const m of await page.evaluate(() => window.moved)) bad.push(`${width}, cut before ${c.slice(0, 60)}: ${m}`);
      }
      own.close();
      own.closeAllConnections();
      await me.ctx.close();
    }));
    assert.deepStrictEqual(bad, [], `${name}: something moves when the rest of the page comes`);
    ok(`${name}, cut in ${cuts.length} places: what is painted first does not move when the rest comes`);
  }
});
