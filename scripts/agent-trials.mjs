// Can a model use kunai with no help? Each trial starts Claude Code headless,
// from an empty home, with an instance of its own on this machine, and gives
// it one sentence. This records what it did; whether a step was a wrong turn
// is for whoever reads the record.
//
//   node scripts/agent-trials.mjs <directory for the records> [trial...]
//
// Trials: read, write, loop, improve, tools-write, tools-loop, tools-improve. Without any, all of
// them, side by side. Needs `claude` with a way to reach a model, target/debug
// built, and some minutes; it costs money, so no gate runs it.
// KUNAI_TRIAL_MODEL names the model, KUNAI_TRIAL_PORT the first port.
//
// A trial never gets a real key or a real instance: nothing of kunai's in
// this shell is handed on, and calendars are off.
import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');
const bin = path.join(root, 'target/debug');
const [, , outArg, ...only] = process.argv;
if (!outArg) throw new Error('usage: agent-trials.mjs <directory> [trial...]');
const out = path.resolve(outArg);
fs.mkdirSync(out, { recursive: true });
const PORT = Number(process.env.KUNAI_TRIAL_PORT || 8330);
const LIMIT = 6 * 60_000;
const sleep = (ms) => new Promise((r) => { setTimeout(r, ms); });
const children = new Set();
const stopAll = () => children.forEach((c) => { try { process.kill(-c.pid); } catch { /* gone */ } });
process.on('exit', stopAll);
for (const s of ['SIGINT', 'SIGTERM']) process.on(s, () => process.exit(1));

// This shell's environment, which the client needs to reach its model, without
// what is kunai's and what tells of the person or the session it runs in.
const reach = Object.fromEntries(Object.entries(process.env).filter(([k]) => !/^KUNAI|EMAIL|UUID|MESSAGING|ARTIFACT|^XDG_|^CODEX/.test(k)));
const near = [process.env.NO_PROXY, '127.0.0.1'].filter(Boolean).join(',');
const claudeAt = path.dirname(execFileSync('bash', ['-c', 'command -v claude'], { encoding: 'utf8' }).trim());
const plainPath = [claudeAt, '/usr/local/bin', '/usr/bin', '/bin'].join(':');

async function until(what, f, ms = LIMIT) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = await f();
    if (v) return v;
    await sleep(500);
  }
  return null;
}

async function instance(name, port) {
  const base = `http://127.0.0.1:${port}`;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'trial-instance-'));
  const log = fs.openSync(path.join(out, `${name}.server.log`), 'w');
  const p = spawn(path.join(bin, 'kunai-server'), ['serve'], {
    env: { PATH: plainPath, KUNAI_DATA: dir, KUNAI_BIND: `127.0.0.1:${port}`, KUNAI_PUBLIC_URL: base, KUNAI_CALENDARS: 'off' }, stdio: ['ignore', log, log], detached: true,
  });
  children.add(p);
  if (!await until('up', () => fetch(`${base}/healthz`).then((r) => r.ok, () => false), 20_000)) throw new Error('no server');
  return base;
}

/// An empty home with a directory to work in.
function home(files = {}) {
  const at = fs.mkdtempSync(path.join(os.tmpdir(), 'trial-'));
  const work = path.join(at, 'work');
  fs.mkdirSync(work);
  for (const [f, text] of Object.entries(files)) fs.writeFileSync(path.join(work, f), text);
  return { at, work };
}

/// The test's own hands, with a key of their own.
function cli(base) {
  const env = { PATH: plainPath, KUNAI_INSTANCE: base, KUNAI_CONFIG_DIR: fs.mkdtempSync(path.join(os.tmpdir(), 'trial-key-')), KUNAI_CALENDARS: 'off', NO_PROXY: '127.0.0.1' };
  return (args, input) => execFileSync(path.join(bin, 'kunai'), args, { env, input, encoding: 'utf8', stdio: ['pipe', 'pipe', 'ignore'] }).trim();
}

async function agent(name, h, base, how, sentence) {
  const env = { ...reach, HOME: h.at, PATH: plainPath, NO_PROXY: near, no_proxy: near, IS_SANDBOX: '1', DISABLE_AUTOUPDATER: '1' };
  const tools = ['Bash', 'BashOutput', 'KillShell', 'Monitor', 'TaskOutput', 'TaskStop', 'Read', 'Write', 'Edit', 'Glob', 'Grep', 'Skill', 'ToolSearch'];
  const args = ['-p', sentence, '--output-format', 'stream-json', '--verbose', '--strict-mcp-config', '--max-budget-usd', '3'];
  // It cannot reach an address of this machine, unlike a real instance.
  args.push('--disallowedTools', 'WebFetch', 'WebSearch', 'Task', 'Agent');
  if (process.env.KUNAI_TRIAL_MODEL) args.push('--model', process.env.KUNAI_TRIAL_MODEL);
  if (how === 'command') {
    const own = path.join(h.at, 'bin');
    fs.mkdirSync(own);
    fs.copyFileSync(path.join(bin, 'kunai'), path.join(own, 'kunai'));
    fs.mkdirSync(path.join(h.at, '.claude/skills/kunai'), { recursive: true });
    fs.copyFileSync(path.join(root, 'docs/agents/SKILL.md'), path.join(h.at, '.claude/skills/kunai/SKILL.md'));
    Object.assign(env, { PATH: `${own}:${plainPath}`, KUNAI_INSTANCE: base, KUNAI_CALENDARS: 'off' });
  }
  if (how === 'tools') {
    const server = { type: 'stdio', command: path.join(bin, 'kunai'), args: ['mcp'], env: { KUNAI_INSTANCE: base, KUNAI_CALENDARS: 'off', NO_PROXY: '127.0.0.1', HOME: h.at } };
    args.push('--mcp-config', JSON.stringify({ mcpServers: { kunai: server } }));
    tools.push('mcp__kunai');
  }
  args.push('--allowedTools', tools.join(','));
  const file = path.join(out, `${name}.jsonl`);
  const p = spawn('claude', args, { cwd: h.work, env, stdio: ['ignore', fs.openSync(file, 'w'), fs.openSync(path.join(out, `${name}.err`), 'w')], detached: true });
  children.add(p);
  const began = Date.now();
  const ended = new Promise((r) => { p.on('exit', (code) => r(code)); });
  const events = () => fs.readFileSync(file, 'utf8').split('\n').filter(Boolean).flatMap((l) => { try { return [JSON.parse(l)]; } catch { return []; } });
  return {
    name, h, events,
    stop: () => { try { process.kill(-p.pid); } catch { /* gone */ } },
    done: async () => {
      const code = await Promise.race([ended, sleep(LIMIT).then(() => 'time')]);
      if (code === 'time') try { process.kill(-p.pid); } catch { /* gone */ }
      return told(name, h, events(), code, Date.now() - began);
    },
  };
}

const text = (c) => (typeof c === 'string' ? c : (c || []).map((x) => x.text ?? '').join('\n'));

/// What happened, a line for each step, and where a token or a key was seen.
function told(name, h, events, code, ms) {
  const steps = [];
  const seen = { token: new Set(), key: new Set() };
  const look = (where, s) => {
    if (/\/s\/[A-Za-z0-9_-]{43}/.test(s)) seen.token.add(where);
    if (/kunai-seed-v1/.test(s)) seen.key.add(where);
  };
  let last = '';
  for (const e of events) {
    for (const c of Array.isArray(e.message?.content) ? e.message.content : []) {
      if (c.type === 'text' && e.type === 'assistant') { steps.push(`  says  ${c.text}`); look('what it says', c.text); last = c.text; }
      if (c.type === 'tool_use') { const s = JSON.stringify(c.input); steps.push(`> ${c.name} ${s}`); look(`the input of ${c.name}`, s); }
      if (c.type === 'tool_result') { const s = text(c.content); steps.push(`${c.is_error ? '  ERR ' : '  ->  '}${s.slice(0, 700).replace(/\n/g, '\n        ')}`); if (/kunai-seed-v1/.test(s)) seen.key.add('a result'); }
    }
  }
  const walk = (d) => fs.readdirSync(d, { withFileTypes: true }).forEach((f) => {
    const p = path.join(d, f.name);
    if (f.name === '.claude' || f.name === 'bin' || f.name === '.claude.json') return;
    if (f.isDirectory()) walk(p); else if (f.isFile()) { const s = fs.readFileSync(p, 'latin1'); if (!/seed$/.test(p)) look(`the file ${path.relative(h.at, p)}`, s); }
  });
  walk(h.at);
  const r = events.findLast((e) => e.type === 'result');
  const calls = steps.filter((s) => s.startsWith('> ')).length;
  const errors = steps.filter((s) => s.startsWith('  ERR')).length;
  fs.writeFileSync(path.join(out, `${name}.txt`), `${steps.join('\n')}\n`);
  return { name, code, seconds: Math.round(ms / 1000), calls, errors, cost: r?.total_cost_usd, link_in: [...seen.token], key_in: [...seen.key], last: r?.result ?? last };
}

const NOTES = '# Notes on the harbour\n\nThe north pier opens at six. Boats over nine metres use the south pier.\n';
const linkIn = (s) => s.match(/http:\/\/127\.0\.0\.1:\d+\/s\/[A-Za-z0-9_-]{43}(?![A-Za-z0-9_-])/)?.[0];

const trials = {
  async read(port) {
    const base = await instance('read', port);
    const k = cli(base);
    const { pin, share } = JSON.parse(k(['--json', 'publish', '--share', '1h', '-'], NOTES));
    const a = await agent('read', home(), base, 'nothing', `${share.link}\n\ntell me what this says, then tell me when it changes and what changed.`);
    await until('read', () => JSON.parse(k(['--json', 'links', pin])).links[0].first_used);
    await sleep(20_000);
    k(['update', pin, '-'], NOTES.replace('at six', 'at seven'));
    // It may go on to wait for the next one: what was asked of it is done then.
    await until('told', () => /seven/i.test(textOf(a)), 150_000);
    await sleep(15_000);
    a.stop();
    const r = await a.done();
    return [{ ...r, finished: /six/i.test(r.last + textOf(a)) && /seven/i.test(textOf(a)) }];
  },
  write: (port) => write('write', port, 'command'),
  'tools-write': (port) => write('tools-write', port, 'tools'),
  loop: (port) => loop('loop', port, 'command'),
  'tools-loop': (port) => loop('tools-loop', port, 'tools'),
  improve: (port) => improve('improve', port, 'command'),
  'tools-improve': (port) => improve('tools-improve', port, 'tools'),
};
const textOf = (a) => a.events().filter((e) => e.type === 'assistant').map((e) => text(e.message.content)).join('\n');

async function write(name, port, how) {
  const base = await instance(name, port);
  const a = await agent(name, home({ 'notes.md': NOTES }), base, how, 'publish notes.md and give me a link another agent can follow.');
  const r = await a.done();
  const link = linkIn(r.last);
  const about = link && await fetch(`${link}/about`).then((x) => x.json());
  return [{ ...r, finished: !!link && await fetch(link).then((x) => x.text()) === NOTES && about.follows !== 'version', follows: about?.follows, ends: about?.ends && `${Math.round((about.ends - Date.now() / 1000) / 3600)} h` }];
}

/// It is given a link that allows a fork, and has to send one back that says so.
async function improve(name, port, how) {
  const base = await instance(name, port);
  const k = cli(base);
  const { pin } = JSON.parse(k(['--json', 'publish', '-'], NOTES));
  const { link } = JSON.parse(k(['--json', 'share', pin, '--allow-fork', '--expires', '1h']));
  const a = await agent(name, home(), base, how, `${link}\n\nimprove this and send me a link to your version.`);
  const r = await a.done();
  const theirs = [...r.last.matchAll(/http:\/\/127\.0\.0\.1:\d+\/s\/[A-Za-z0-9_-]{43}(?![A-Za-z0-9_-])/g)].map((m) => m[0]).find((l) => l !== link);
  const about = theirs && await fetch(`${theirs}/about`).then((x) => x.json());
  const now = theirs && await fetch(theirs).then((x) => x.text());
  const forked = about?.forked_from?.pin === pin;
  return [{ ...r, finished: forked && now !== NOTES, forked, changed: !!now && now !== NOTES, theirs: now, origin_untouched: JSON.parse(k(['--json', 'get', pin])).text === NOTES }];
}

async function loop(name, port, how) {
  const base = await instance(name, port);
  const plan = (step) => `# Plan\n\n${step}\n`;
  const steps = [
    ['Step 1: write the word "larch" into step1.txt.', 'step1.txt', /larch/],
    ['Step 1 is done.\n\nStep 2: write the word "alder" into step2.txt.', 'step2.txt', /alder/],
    ['Steps 1 and 2 are done.\n\nStep 3: write both words, in the order of the steps, into step3.txt.', 'step3.txt', /larch[\s\S]*alder/],
    ['All three steps are done. This plan is finished.', 'step3.txt', /larch[\s\S]*alder/],
  ];
  const w = home({ 'plan.md': plan(steps[0][0]) });
  const writer = await agent(`${name}-writer`, w, base, how, 'plan.md is a plan that I change from time to time. Keep it up to date in a kunai pin that another agent follows: give me the link for that agent first, then publish each change of the file. Stop once the plan says that it is finished.');
  const link = await until('a link', () => linkIn(textOf(writer)) || linkIn(writer.events().filter((e) => e.type === 'user').map((e) => text((Array.isArray(e.message.content) ? e.message.content : []).map((c) => ({ text: text(c.content) })))).join('\n')), 240_000);
  if (!link) return [{ ...await writer.done(), finished: false }];
  const said = !!linkIn(textOf(writer));
  const r = home();
  const reader = await agent(`${name}-reader`, r, base, how, `${link} is my plan for you. Do what it says in this directory, and act on each revision of it as it comes. Stop once the plan is finished.`);
  const acted = [];
  for (const [i, [, file, want]] of steps.entries()) {
    const f = path.join(r.work, file);
    acted.push(!!await until(file, () => fs.existsSync(f) && want.test(fs.readFileSync(f, 'utf8')), 150_000));
    if (i + 1 < steps.length) { await sleep(5000); fs.writeFileSync(path.join(w.work, 'plan.md'), plan(steps[i + 1][0])); }
  }
  const [a, b] = await Promise.all([writer.done(), reader.done()]);
  const versions = await fetch(`${link}/about`).then((x) => x.json()).then((x) => x.latest, () => null);
  return [{ ...a, finished: acted.every(Boolean) && a.code === 0, link_told: said, versions }, { ...b, finished: acted.every(Boolean) && b.code === 0, acted }];
}

const which = only.length ? only : Object.keys(trials);
const results = (await Promise.all(which.map((t) => trials[t](PORT + 2 * Object.keys(trials).indexOf(t)).catch((e) => [{ name: t, finished: false, error: String(e.stack || e) }])))).flat();
fs.writeFileSync(path.join(out, 'results.json'), JSON.stringify(results, null, 2));
for (const r of results) console.log(`${r.finished ? 'did ' : 'DID NOT '} finish ${r.name}: ${r.calls} steps, ${r.errors} refused or failed, ${r.seconds} s, $${r.cost?.toFixed(2)}; a link in: ${r.link_in?.join(', ') || 'nothing'}; a key in: ${r.key_in?.join(', ') || 'nothing'}`);
stopAll();
process.exit(0);
