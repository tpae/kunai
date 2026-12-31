// Draws the icon of the browser's tab, the one for a phone's home screen and the
// card that a preview of a link shows, from the mark in icons.svg and the app's
// own font. What it writes is committed. Usage, at the top of the repository:
//   NODE_PATH=$(npm root -g) node scripts/brand-images.cjs
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright');

const dir = path.join(__dirname, '../crates/kunai-server/static');
const sprite = fs.readFileSync(`${dir}/icons.svg`, 'utf8');
const symbol = (id) => sprite.match(new RegExp(`<symbol id="${id}" viewBox="([^"]+)">(.*?)</symbol>`, 's')).slice(1);
const [, mark] = symbol('i-mk');
const [wide, logo] = symbol('i-lk');

// The mark in the middle of a black square, which shows on a light and on a dark tab.
// The symbol has room around it: these are the bounds of what is drawn.
const [x, y, w, h] = [9, 6, 43.5, 50.5];
const icon = (part) => {
  const side = Math.max(w, h) / part;
  const at = [x + w / 2 - side / 2, y + h / 2 - side / 2, side, side].map((n) => +n.toFixed(2));
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${at.join(' ')}"><rect x="${at[0]}" y="${at[1]}" width="${side}" height="${side}" fill="#000"/><g color="#fff">${mark}</g></svg>\n`;
};
const font = (f) => `url(data:font/woff2;base64,${fs.readFileSync(`${dir}/fonts/${f}`).toString('base64')}) format("woff2")`;
const card = `<!doctype html><meta charset="utf-8"><style>
@font-face{font-family:G;font-weight:300 700;src:${font('space-grotesk-latin-wght-normal.woff2')}}
@font-face{font-family:M;font-weight:100 800;src:${font('jetbrains-mono-latin-wght-normal.woff2')}}
*{box-sizing:border-box;margin:0}
body{width:1200px;height:630px;background:#000;color:#fff;font-family:G;padding:72px 80px;display:flex;flex-direction:column}
h1{margin:auto 0;font-size:84px;font-weight:500;line-height:1.08;letter-spacing:-.03em}
p{border:1px solid #3a3a3a;display:flex;align-items:center;font:30px M;color:#d0d0d0}
p span{flex:1;padding:0 32px}
p b{width:112px;height:88px;background:#fff;color:#000;display:flex;align-items:center;justify-content:center}
</style><svg width="250" height="62" viewBox="${wide}">${logo}</svg>
<h1>Private links for<br>people and AI agents</h1>
<p><span>Text, files and whole repos</span><b><svg width="44" height="44" viewBox="${symbol('i-link')[0]}">${symbol('i-link')[1]}</svg></b></p>`;

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage();
  const shot = async (html, width, height) => {
    await page.setViewportSize({ width, height });
    await page.setContent(html);
    await page.evaluate(() => document.fonts.ready);
    return page.screenshot();
  };
  const square = (part, side) => shot(`<style>*{margin:0}svg{display:block;width:${side}px;height:${side}px}</style>${icon(part)}`, side, side);

  fs.writeFileSync(`${dir}/favicon.svg`, icon(0.82));
  fs.writeFileSync(`${dir}/apple-touch-icon.png`, await square(0.62, 180));
  fs.writeFileSync(`${dir}/og.png`, await shot(card, 1200, 630));
  // An .ico is a list of pictures: here PNGs, for a tab and for denser screens.
  const pictures = [[16, await square(0.94, 16)], [32, await square(0.84, 32)], [48, await square(0.8, 48)]];
  const head = Buffer.alloc(6 + 16 * pictures.length);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(pictures.length, 4);
  let at = head.length;
  pictures.forEach(([side, png], i) => {
    const o = 6 + 16 * i;
    head.writeUInt8(side, o);
    head.writeUInt8(side, o + 1);
    head.writeUInt16LE(1, o + 4);
    head.writeUInt16LE(32, o + 6);
    head.writeUInt32LE(png.length, o + 8);
    head.writeUInt32LE(at, o + 12);
    at += png.length;
  });
  fs.writeFileSync(`${dir}/favicon.ico`, Buffer.concat([head, ...pictures.map((p) => p[1])]));
  await browser.close();
})();
