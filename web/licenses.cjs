// Prints the license text of every package that esbuild actually put into
// editor.js (from its metafile), for editor.js.licenses.txt.
// Usage: node licenses.cjs <metafile.json>
const fs = require('fs');
const path = require('path');
const meta = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const used = new Set();
for (const out of Object.values(meta.outputs)) {
  for (const [file, info] of Object.entries(out.inputs)) {
    const m = file.match(/node_modules\/((?:@[^/]+\/)?[^/]+)\//);
    if (m && info.bytesInOutput > 0) used.add(m[1]);
  }
}
const out = ['Third-party software bundled in editor.js', ''];
for (const name of [...used].sort()) {
  const dir = path.join(__dirname, 'node_modules', name);
  const pkg = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
  const file = fs.readdirSync(dir).find((f) => /^(license|licence|copying)(\.|$)/i.test(f));
  out.push('='.repeat(72), `${name} ${pkg.version} (${pkg.license || 'unknown'})`, '='.repeat(72));
  out.push(file ? fs.readFileSync(path.join(dir, file), 'utf8').trim() : `No license file in the package. Declared license: ${pkg.license || 'none'}.`, '');
}
process.stdout.write(out.join('\n') + '\n');
