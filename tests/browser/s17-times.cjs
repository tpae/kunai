// Is a page readable as early as before? Two instances, one of the code before
// the change and one of the code after it, and the same page of each in turn,
// so that a machine that is busy for a while is busy for both.
//
// Usage: node s17-times.cjs <new-url> <old-url>
//   KUNAI_SMOOTH_TIMES=<n>  load each page n times on either (9)
//   KUNAI_SMOOTH_ONLY=<re>  only the loads whose name matches
//   KUNAI_SMOOTH_OUT=<file> write the numbers there, as JSON
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');

const TIMES = Number(process.env.KUNAI_SMOOTH_TIMES || 9);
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
  const [now, before] = [worker(process.argv[2], 'new'), worker(process.argv[3], 'old')];
  const { pages } = await now.ready;
  await before.ready;
  const rows = [];
  const late = [];
  for (const page of pages) for (const window of ['wide', 'phone']) for (const theme of ['dark', 'light']) for (const cold of [false, true]) {
    const what = `${page} | ${window} | ${theme} | ${cold ? 'cold' : 'warm'}`;
    if (!ONLY.test(what)) continue;
    const at = { page, window, theme, cold };
    const got = { new: [], old: [] };
    for (let i = 0; i < TIMES; i++) for (const [name, w] of i % 2 ? [['old', before], ['new', now]] : [['new', now], ['old', before]]) got[name].push(await w.ask(at));
    const of = (name, k) => Math.round(median(got[name].map((x) => x?.[k] ?? 9999)));
    const row = { ...at, before: { paint: of('old', 'paint'), readable: of('old', 'readable') }, after: { paint: of('new', 'paint'), readable: of('new', 'readable') } };
    rows.push(row);
    const by = row.after.readable - row.before.readable;
    console.log(`${what}: readable at ${row.before.readable} ms before, ${row.after.readable} ms after; painted at ${row.before.paint} and ${row.after.paint}`);
    if (page !== LATER && by > slack(row.before.readable)) late.push(`${what}: ${by} ms later`);
  }
  now.end();
  before.end();
  if (process.env.KUNAI_SMOOTH_OUT) fs.writeFileSync(process.env.KUNAI_SMOOTH_OUT, `${JSON.stringify(rows)}\n`);
  if (late.length) { console.error(`FAIL readable later than before:\n  ${late.join('\n  ')}`); process.exit(1); }
  console.log(`ok   every page but ${LATER} is readable as early as before`);
})().catch((e) => { console.error(e); process.exit(1); });
