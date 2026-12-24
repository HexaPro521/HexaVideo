// Builds the website into web/dist. Needs: rustup target wasm32-unknown-unknown,
// and wasm-bindgen of the version in Cargo.lock (in web/tools/bin or on PATH).
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import * as fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import * as esbuild from 'esbuild';

const web = path.dirname(fileURLToPath(import.meta.url));
const root = path.dirname(web);
const dist = path.join(web, 'dist');
const pkg = path.join(web, 'src', 'pkg');
const quick = process.argv.includes('--quick'); // skip shrinking the program
const run = (cmd, args) => execFileSync(cmd, args, { cwd: root, stdio: 'inherit' });

// Keep the builder's home folder out of the program.
const remap = `target.wasm32-unknown-unknown.rustflags=['--remap-path-prefix=${os.homedir()}=~']`;
run('cargo', ['--config', remap, 'rustc', '--lib', '--crate-type', 'cdylib', '--target', 'wasm32-unknown-unknown', '--profile', 'web']);
const local = path.join(web, 'tools', 'bin', process.platform === 'win32' ? 'wasm-bindgen.exe' : 'wasm-bindgen');
run(fs.existsSync(local) ? local : 'wasm-bindgen', [
  '--target', 'web', '--no-typescript', '--out-dir', pkg, 'target/wasm32-unknown-unknown/web/hexavideo.wasm',
]);

fs.rmSync(dist, { recursive: true, force: true });
fs.mkdirSync(dist, { recursive: true });
const wasm = path.join(dist, 'hexavideo_bg.wasm');
if (quick) fs.copyFileSync(path.join(pkg, 'hexavideo_bg.wasm'), wasm);
else {
  run(process.execPath, [
    path.join(web, 'node_modules', 'binaryen', 'bin', 'wasm-opt'), path.join(pkg, 'hexavideo_bg.wasm'), '-o', wasm,
    '-O3', '--enable-simd', '--enable-bulk-memory', '--enable-nontrapping-float-to-int', '--enable-sign-ext',
    '--enable-mutable-globals', '--enable-reference-types', '--enable-multivalue',
  ]);
}
await esbuild.build({
  entryPoints: [path.join(web, 'src', 'main.js'), path.join(web, 'src', 'worker.js')],
  outdir: dist, bundle: true, format: 'esm', target: 'es2022', minify: !quick, legalComments: 'linked', logLevel: 'warning',
});
for (const f of ['index.html', 'icon.svg', 'icon-192.png', 'icon-512.png', 'manifest.webmanifest']) {
  fs.copyFileSync(path.join(web, 'src', f), path.join(dist, f));
}
const fonts = path.join(root, 'assets', 'fonts');
const licences = fs.readdirSync(fonts).filter((f) => f.endsWith('.txt'));
fs.writeFileSync(path.join(dist, 'font-licences.txt'),
  licences.map((f) => `===== ${f}\n\n${fs.readFileSync(path.join(fonts, f), 'utf8')}`).join('\n\n'));
const hash = createHash('sha256');
for (const f of fs.readdirSync(dist).sort()) hash.update(fs.readFileSync(path.join(dist, f)));
const sw = fs.readFileSync(path.join(web, 'src', 'sw.js'), 'utf8').replace("-BUILD'", `-${hash.digest('hex').slice(0, 12)}'`);
fs.writeFileSync(path.join(dist, 'sw.js'), sw);
for (const f of fs.readdirSync(dist)) console.log(`${(fs.statSync(path.join(dist, f)).size / 1024).toFixed(0).padStart(7)} KB  ${f}`);
