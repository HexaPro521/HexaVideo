// Draws the PNG icons from icon.svg with an installed Chrome.
import * as fs from 'node:fs';
import puppeteer from 'puppeteer-core';
const b = await puppeteer.launch({ channel: 'chrome' });
const p = await b.newPage();
for (const n of [192, 512]) {
  await p.setViewport({ width: n, height: n });
  await p.setContent(`<body style="margin:0;background:#1a1c22;display:grid;place-items:center;height:100vh"><img style="width:72%" src="data:image/svg+xml;base64,${fs.readFileSync('src/icon.svg').toString('base64')}">`);
  await p.screenshot({ path: `src/icon-${n}.png` });
}
await b.close();
