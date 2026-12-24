// Serves web/dist for trying it out: node serve.mjs [port]
import * as fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const TYPES = { html: 'text/html', js: 'text/javascript', wasm: 'application/wasm', svg: 'image/svg+xml', png: 'image/png',
  webmanifest: 'application/manifest+json', txt: 'text/plain' };
const dist = path.join(path.dirname(fileURLToPath(import.meta.url)), 'dist');

export function serve(port) {
  const s = http.createServer((q, r) => {
    const name = path.normalize(decodeURIComponent(new URL(q.url, 'http://x').pathname)).replace(/^[\\/]+/, '') || 'index.html';
    const f = path.join(dist, name);
    if (!f.startsWith(dist + path.sep) || !fs.existsSync(f)) return r.writeHead(404).end();
    r.writeHead(200, { 'content-type': TYPES[name.split('.').pop()] ?? 'application/octet-stream', 'cache-control': 'no-store' });
    fs.createReadStream(f).pipe(r);
  });
  return new Promise((ok) => s.listen(port, '127.0.0.1', () => ok(s)));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const port = Number(process.argv[2] ?? 8080);
  await serve(port);
  console.log(`HexaVideo: http://localhost:${port}`);
}
