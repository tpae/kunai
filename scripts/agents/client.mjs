// A client made with the MCP authors' own library: starts `kunai mcp` over
// stdio for two parties, each with a key directory of its own, and lets one
// publish, share and update while the other reads the link and waits.
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';
import { strict as assert } from 'node:assert';
const [, , modules, kunai, instance, work] = process.argv;
const from = createRequire(`${modules}/x.js`);
const load = (p) => import(pathToFileURL(from.resolve(p)));
const { Client } = await load('@modelcontextprotocol/sdk/client/index.js');
const { StdioClientTransport } = await load('@modelcontextprotocol/sdk/client/stdio.js');

async function party(name) {
  const env = { PATH: process.env.PATH, HOME: `${work}/${name}`, KUNAI_CONFIG_DIR: `${work}/${name}`, KUNAI_INSTANCE: instance, NO_PROXY: '127.0.0.1' };
  const c = new Client({ name, version: '1' });
  await c.connect(new StdioClientTransport({ command: kunai, args: ['mcp'], env }));
  c.use = async (tool, args) => {
    const r = await c.callTool({ name: tool, arguments: args });
    const text = r.content.map((p) => p.text).join('\n');
    assert(!r.isError, `${tool}: ${text}`);
    return text;
  };
  return c;
}
const json = (t) => JSON.parse(t.slice(0, t.lastIndexOf('\n}') + 2));

const [writer, reader] = [await party('writer'), await party('reader')];
const { tools } = await writer.listTools();
assert.deepEqual(tools.map((t) => t.name).sort(), ['compare', 'fork', 'get', 'history', 'links', 'proof', 'publish', 'share', 'stamp', 'unshare', 'update', 'verify', 'wait']);
console.log(`ok   ${writer.getServerVersion().name}: ${tools.length} tools`);
const { pin } = json(await writer.use('publish', { text: 'version one\n', title: 'From a client' }));
const { link } = json(await writer.use('share', { pin, expires: '1h' }));
assert.match(await reader.use('get', { link }), /data from another party[\s\S]*version one/);
console.log('ok   published, shared and read by another party, marked as data');
const { link: open } = json(await writer.use('share', { pin, expires: '1h', allow_fork: true }));
assert.equal(json(await reader.use('fork', { link: open })).forked_from.pin, pin);
console.log('ok   forked by another party');
const waits = reader.use('wait', { link, after: 1 });
await new Promise((r) => setTimeout(r, 700));
await writer.use('update', { pin, text: 'version two\n' });
const at = Date.now();
assert.match(await waits, /^Version 2\.[\s\S]*version two/);
console.log(`ok   wait saw the update ${Date.now() - at} ms after the tool that made it answered`);
await writer.use('unshare', { pin, link });
const gone = await reader.callTool({ name: 'get', arguments: { link } });
assert(gone.isError && /does not work/.test(gone.content[0].text));
console.log('ok   the link was turned off');
await Promise.all([writer.close(), reader.close()]);
