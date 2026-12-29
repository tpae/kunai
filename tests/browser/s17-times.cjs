// Is a page readable as early as before? Two instances, one of the code before
// the change and one of the code after it, and the same page of each in turn,
// so that a machine that is busy for a while is busy for both. Each has two
// browsers, started in the order new, old, old, new: with one each, the same
// program against itself came out 8 ms apart.
//
// Usage: node s17-times.cjs <new-url> <old-url>
//   KUNAI_SMOOTH_TIMES=<n>  load each page n times on either (8)
//   KUNAI_SMOOTH_ONLY=<re>  only the loads whose name matches
//   KUNAI_SMOOTH_OUT=<file> write the numbers there, as JSON
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');

const TIMES = Number(process.env.KUNAI_SMOOTH_TIMES || 8);
const ONLY = new RegExp(process.env.KUNAI_SMOOTH_ONLY || 'warm');
/// The middle of a few loads still differs from run to run. What is later by
/// less than this is not told apart from that: one frame at 60 a second, or a
/// twentieth, whichever is more.
const slack = (old) => Math.max(17, old * 0.05);
/// The one page that is later on purpose: its owner's shape stands there until
/// this browser's key turned out not to open the pin (SPEC.md).
const LATER = "somebody else's pin";

function worker(url, dir) {
  const p = spawn(process.execPath, [path.join(__dirname, 's17-smooth.cjs'), url, 'worker'], { stdio: ['pipe', 'pipe', 'inherit'], env: { ...process.env, KUNAI_CONFIG_DIR: `${process.env.KUNAI_CONFIG_DIR || '/tmp/kunai-times'}-${dir}` } });
  const lines = readline.createInterface({ input: p.stdout })[Symbol.asyncIterator]();
  const next = async () => {
    for (;;) {
      const { value, done } = await lines.next();
      if (done) throw new Error(`the ${dir} one ended`);
      if (value.startsWith('{"') || value === 'null') return JSON.parse(value);
    }
  };
  return { ready: next(), ask: (o) => { p.stdin.write(`${JSON.stringify(o)}\n`); return next(); }, end: () => p.stdin.end() };
}
const median = (l) => [...l].sort((a, b) => a - b)[Math.floor((l.length - 1) / 2)];

(async () => {
  const [fresh, old] = process.argv.slice(2);
  const all = [['new', fresh], ['old', old], ['old', old], ['new', fresh]].map(([name, url], i) => ({ name, ...worker(url, `${name}${i}`) }));
  const { pages } = await all[0].ready;
  for (const w of all) await w.ready;
  const rows = [];
  // Dark and light are the same page with other colours: they are judged together.
  const both = new Map();
  for (const page of pages) for (const window of ['wide', 'phone']) for (const theme of ['dark', 'light']) for (const cold of [false, true]) {
    const what = `${page} | ${window} | ${theme} | ${cold ? 'cold' : 'warm'}`;
    if (!ONLY.test(what)) continue;
    const at = { page, window, theme, cold };
    const got = { new: [], old: [] };
    const more = async (n) => { for (let i = 0; i < n; i += 2) for (const w of i % 4 ? [...all].reverse() : all) got[w.name].push(await w.ask(at)); };
    await more(TIMES);
    const of = (name, k) => Math.round(median(got[name].map((x) => x?.[k] ?? 9999)));
    // What looks late is loaded twice as often again, and all the loads count.
    if (of('new', 'readable') - of('old', 'readable') > slack(of('old', 'readable'))) await more(2 * TIMES);
    const row = { ...at, loads: got.new.length, before: { paint: of('old', 'paint'), readable: of('old', 'readable') }, after: { paint: of('new', 'paint'), readable: of('new', 'readable') } };
    rows.push(row);
    console.log(`${what}: readable at ${row.before.readable} ms before, ${row.after.readable} ms after; painted at ${row.before.paint} and ${row.after.paint}`);
    const name = `${page} | ${window} | ${cold ? 'cold' : 'warm'}`;
    if (!both.has(name)) both.set(name, { page, new: [], old: [] });
    for (const k of ['new', 'old']) both.get(name)[k].push(...got[k].map((x) => x?.readable ?? 9999));
  }
  for (const w of all) w.end();
  if (process.env.KUNAI_SMOOTH_OUT) fs.writeFileSync(process.env.KUNAI_SMOOTH_OUT, `${JSON.stringify(rows)}\n`);
  const late = [];
  for (const [name, b] of both) {
    const [was, is] = [median(b.old), median(b.new)];
    console.log(`${name}: ${Math.round(is - was)} ms ${is > was ? 'later' : 'earlier'}`);
    if (b.page !== LATER && is - was > slack(was)) late.push(`${name}: ${Math.round(is - was)} ms later`);
  }
  if (late.length) { console.error(`FAIL readable later than before:\n  ${late.join('\n  ')}`); process.exit(1); }
  console.log(`ok   every page but ${LATER} is readable as early as before`);
})().catch((e) => { console.error(e); process.exit(1); });
