// End-to-end check of web/dist in an installed Chrome: edits with real clicks,
// exports, and compares the file with the source and with the desktop exporter.
// Needs ffmpeg on PATH and target/release/hexavideo.exe, or another build named in HEXAVIDEO.
import { execFileSync, spawnSync } from 'node:child_process';
import * as fs from 'node:fs';
import path from 'node:path';
import puppeteer from 'puppeteer-core';
import { serve } from './serve.mjs';

const out = path.resolve(import.meta.dirname, '../target/web-test');
fs.rmSync(out, { recursive: true, force: true });
fs.mkdirSync(out, { recursive: true });
const ff = (...a) => execFileSync('ffmpeg', ['-v', 'error', '-y', ...a]);
const at = (f) => path.join(out, f);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let bad = 0;
const check = (name, ok, info = '') => {
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${name} ${info}`);
  if (!ok) bad++;
};

ff('-f', 'lavfi', '-i', 'testsrc2=s=640x360:r=30:d=4', '-f', 'lavfi', '-i', 'sine=440:r=44100:d=4', '-c:v', 'libx264',
  '-crf', '12', '-g', '60', '-pix_fmt', 'yuv420p', '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709', '-vf',
  'scale=out_color_matrix=bt709', '-c:a', 'aac', at('clip.mp4'));
ff('-f', 'lavfi', '-i', 'color=red:s=400x300', '-frames:v', '1', at('red.png'));

const server = await serve(0);
const url = process.env.TEST_URL ?? `http://localhost:${server.address().port}/`;
const browser = await puppeteer.launch({ channel: 'chrome', userDataDir: at('profile') });

async function visit(viewport) {
  const p = await browser.newPage();
  p.on('console', (m) => ['error', 'warn'].includes(m.type()) && !/getImageData/.test(m.text()) && console.log('  [page]', m.text().slice(0, 300)));
  p.on('pageerror', (e) => check('no page errors', false, String(e).slice(0, 300)));
  await p.setViewport(viewport);
  const cdp = await browser.target().createCDPSession();
  await cdp.send('Browser.setDownloadBehavior', { behavior: 'allow', downloadPath: out });
  await p.goto(url);
  await p.waitForFunction(() => !document.getElementById('loading'), { timeout: 20000 });
  await sleep(600);
  return p;
}
/** The project as last backed up by the editor. */
const state = async (p) => {
  await sleep(3600);
  return p.evaluate(() => new Promise((ok) => {
    const r = indexedDB.open('hexavideo', 1);
    r.onsuccess = () => {
      const q = r.result.transaction('files').objectStore('files').get('app/autosave.hexv');
      q.onsuccess = () => ok(q.result ? JSON.parse(new TextDecoder().decode(q.result)) : null);
    };
  }));
};
const clips = (s, kind) => s.tracks.filter((t) => t.kind === kind).flatMap((t) => t.clips);
const choose = async (p, click, files) => {
  const wait = p.waitForFileChooser({ timeout: 9000 });
  await sleep(300); // until Chrome reports choosers
  await click();
  const c = await wait;
  await c.accept(files);
};
async function download(name) {
  for (let i = 0; i < 200; i++) {
    if (fs.existsSync(at(name))) return at(name);
    await sleep(200);
  }
  throw new Error(`${name} was not downloaded`);
}
const psnr = (a, b, filter) => {
  const r = spawnSync('ffmpeg', ['-hide_banner', '-i', a, '-i', b, '-lavfi', filter, '-f', 'null', '-'], { encoding: 'utf8' });
  const m = /average:(\S+) min:(\S+)/.exec(r.stderr);
  return m ? { avg: m[1] === 'inf' ? 99 : +m[1], min: m[2] === 'inf' ? 99 : +m[2] } : { avg: 0, min: 0, err: r.stderr.slice(-400) };
};
const info = (f) => JSON.parse(execFileSync('ffprobe', ['-v', 'error', '-count_frames', '-show_streams', '-of', 'json', f], { encoding: 'utf8' })).streams;

// ------------------------------------------------------------------ desktop
let p = await visit({ width: 1400, height: 860 });
await choose(p, () => p.mouse.click(40, 86), [at('clip.mp4'), at('red.png')]);
// Loading the decoder can take a busy computer a while, and the picture may be first.
let ready = null;
for (let i = 0; i < 12 && ready?.media.length !== 2; i++) ready = await state(p);
const row = Math.max(0, ready?.media.findIndex((m) => m.name === 'clip.mp4') ?? 0);
await p.mouse.click(150, 130 + 61 * row, { count: 2 });
let s = await state(p);
check('import and place', s?.media.length === 2 && clips(s, 'Video').length === 1 && clips(s, 'Audio').length === 1);
check('project follows the first clip', s?.width === 640 && s?.height === 360 && clips(s, 'Video')[0].dur === 120);

await p.mouse.click(1373, 15); // Export
await sleep(500);
await p.screenshot({ path: at('export.png') });
const t = Date.now();
const exportButton = JSON.parse(process.env.EXPORT_AT ?? '[511,518]');
await p.mouse.click(...exportButton);
const mp4 = await download('video.mp4');
console.log(`     exported 120 frames in ${((Date.now() - t) / 1000).toFixed(1)} s`);
await sleep(500);
await p.screenshot({ path: at('done.png') });
let st = info(mp4);
check('exported streams', st.length === 2 && +st[0].nb_read_frames === 120, st.map((x) => `${x.codec_name} ${x.duration}`).join(', '));
const same = psnr(mp4, at('clip.mp4'), '[0:v]settb=1/30,setpts=N[a];[1:v]settb=1/30,setpts=N[b];[a][b]psnr');
const off = psnr(mp4, at('clip.mp4'), '[0:v]settb=1/30,setpts=N[a];[1:v]trim=start_frame=1,settb=1/30,setpts=N[b];[a][b]psnr');
check('every frame is the right one', same.min > 26 && same.avg > off.avg + 4, `avg ${same.avg} dB, worst ${same.min}, one frame off ${off.avg}`);
await p.keyboard.press('Escape');
await sleep(300);

// Play for two seconds, then split: the cut shows how far it got.
await p.mouse.click(700, 250);
await p.keyboard.press('Home');
await p.keyboard.press('Space');
const t1 = Date.now();
await sleep(2000);
await p.screenshot({ path: at('playing.png') });
await p.keyboard.press('Space');
const ran = (Date.now() - t1) / 1000;
await p.keyboard.press('s');
s = await state(p);
const cut = clips(s, 'Video')[0].dur / 30;
check('plays in real time', clips(s, 'Video').length === 2 && Math.abs(cut - ran) < 0.35, `reached ${cut.toFixed(2)} s after ${ran.toFixed(2)} s`);
await p.keyboard.press('t');
await p.keyboard.down('Control');
await p.keyboard.press('z');
await p.keyboard.press('y');
await p.keyboard.up('Control');
s = await state(p);
check('title, undo and redo', clips(s, 'Video').some((c) => c.kind.Text));

// A demanding project, rendered here and by the desktop program.
const v = clips(s, 'Video').filter((c) => c.kind.Video);
v[1].trans_in = { kind: 'Dissolve', dur: 20 };
v[1].anim_loop = { kind: 'Sway', dur: 40, phase: 0 };
v[1].anim_out = { kind: 'Spin', dur: 15 };
clips(s, 'Video').find((c) => c.kind.Text).anim_in = { kind: 'Bounce', dur: 30 };
v[0].x = { value: 0, keys: [{ frame: 0, value: 0, ease: 'Linear' }, { frame: 40, value: 120, ease: 'Linear' }] };
// A shape on a track of its own, above the rest.
const text = clips(s, 'Video').find((c) => c.kind.Text);
const shape = { kind: 'Star', points: 7, gradient: true, shadow: true, round: { value: 6 }, outline: { value: 5 }, width: { value: 150 }, height: { value: 120 } };
const over = s.tracks.filter((t) => t.kind === 'Video').length;
s.tracks.splice(over, 0, { ...s.tracks[0], id: 990001, name: 'Shapes', clips: [{ ...text, id: 990002, link: 0, name: 'Star', x: { value: -200 }, kind: { Shape: shape } }] });
// A border around the title, with stars along it that have appeared by then.
const thing = { what: { Shape: 'Star' }, count: 9, size: { value: 30 }, show_in: { kind: 'Pop', secs: 0.3, gap: 0.05, order: 'First' }, speed: 5 };
const border = { route: { Around: { clip: text.id, gap: { value: 16 } } }, width: { value: 6 }, elements: [thing] };
s.tracks.splice(over + 1, 0, { ...s.tracks[0], id: 990003, name: 'Paths', clips: [{ ...text, id: 990004, link: 0, name: 'Border', x: { value: 0 }, y: { value: 0 }, anim_in: undefined, kind: { Path: border } }] });
fs.writeFileSync(at('hard.hexv'), JSON.stringify(s));
await p.mouse.click(17, 15);
await sleep(300);
await p.screenshot({ path: at('menu.png') });
await choose(p, () => p.mouse.click(60, 102), [at('hard.hexv')]);
await sleep(700);
await p.screenshot({ path: at('unsaved.png') });
await p.mouse.click(...JSON.parse(process.env.DONT_AT ?? '[610,457]')); // Don't save
await sleep(1200);
await p.screenshot({ path: at('hard.png') });
s = await state(p);
check('opens a project file and finds its media', s && !!clips(s, 'Video').find((c) => c.trans_in), s && s.media.map((m) => m.path).join(' '));
fs.renameSync(mp4, at('first.mp4'));
await p.mouse.click(1373, 15);
await sleep(500);
await p.mouse.click(...exportButton);
fs.renameSync(await download('video.mp4'), at('web.mp4'));
execFileSync(process.env.HEXAVIDEO ?? path.resolve(import.meta.dirname, '../target/release/hexavideo.exe'), ['export', at('hard.hexv'), at('desk.mp4')]);
const both = psnr(at('web.mp4'), at('desk.mp4'), '[0:v]settb=1/30,setpts=N[a];[1:v]settb=1/30,setpts=N[b];[a][b]psnr');
check('same picture as the desktop program', both.min > 26, `avg ${both.avg} dB, worst ${both.min}`);
const loud = (f) => +/mean_volume: (\S+)/.exec(spawnSync('ffmpeg', ['-i', f, '-af', 'volumedetect', '-vn', '-f', 'null', '-'], { encoding: 'utf8' }).stderr)?.[1];
check('same loudness', Math.abs(loud(at('web.mp4')) - loud(at('desk.mp4'))) < 0.5, `${loud(at('web.mp4'))} and ${loud(at('desk.mp4'))} dB`);

// Leaving without saving loses nothing.
await sleep(1500);
await p.close();
p = await visit({ width: 1400, height: 860 });
await sleep(1500);
await p.screenshot({ path: at('back.png') });
s = await state(p);
check('work and media survive a reload', s && clips(s, 'Video').length === 5);
await p.close();

// -------------------------------------------------------------------- phone
p = await visit({ width: 412, height: 860, deviceScaleFactor: 1, hasTouch: true, isMobile: true });
await sleep(800);
const c = await p.createCDPSession();
const fingers = (type, ...pts) => c.send('Input.dispatchTouchEvent', { type, touchPoints: pts.map(([x, y], id) => ({ x, y, id })) });
const tap = async (x, y, hold = 40) => {
  await fingers('touchStart', [x, y]);
  await sleep(hold);
  await fingers('touchEnd');
  await sleep(500);
};
const drag = async (from, to) => {
  await fingers('touchStart', from);
  for (let i = 1; i <= 8; i++) {
    await fingers('touchMove', [from[0] + (to[0] - from[0]) * i / 8, from[1] + (to[1] - from[1]) * i / 8]);
    await sleep(25);
  }
  await fingers('touchEnd');
  await sleep(500);
};
const shot = (n) => p.screenshot({ path: at(`phone-${n}.png`) });
await shot(0);
await tap(42, 838); // Media
await shot(1);
let before = await state(p);
await tap(150, 525); // red.png goes to the end
let after = await state(p);
const image = clips(after, 'Video').find((x) => x.kind.Image);
const endOf = (q) => Math.max(...clips(q, 'Video').map((x) => x.start + x.dur));
check('phone: tapping media appends it', image && image.start === endOf(before), image && `at ${image.start}`);
await shot(2);
await tap(750 / 2 * 1.98, 415); // Fit, if visible
await tap(120, 415 + 135); // select the first clip
await shot(3);
await drag([330, 640], [230, 640]); // empty space: pans
await fingers('touchStart', [200, 560], [260, 560]);
for (let i = 1; i <= 8; i++) {
  await fingers('touchMove', [200 - 6 * i, 560], [260 + 6 * i, 560]);
  await sleep(25);
}
await fingers('touchEnd');
await sleep(500);
await shot(4);
s = await state(p);
check('phone: panning and pinching change nothing', JSON.stringify(s.tracks) === JSON.stringify(after.tracks));
await tap(200, 560, 900); // long press
await shot(5);
await tap(200, 150);
await tap(370, 838); // Adjust
await shot(6);
await tap(250, 838); // Animate
await shot('animate');
await tap(...JSON.parse(process.env.RISE_AT ?? '[300,477]'));
await sleep(1500);
await shot('animated');
s = await state(p);
check('phone: tapping an animation adds it', clips(s, 'Video').filter((x) => x.anim_in?.kind === 'Rise').length === 1);
await tap(312, 838); // Create
await shot('create');
await tap(...JSON.parse(process.env.CIRCLE_AT ?? '[110,563]'));
await sleep(1500);
await shot('shape');
s = await state(p);
check('phone: tapping a shape adds it', clips(s, 'Video').filter((x) => x.kind.Shape?.kind === 'Ellipse').length === 1);
await p.setViewport({ width: 860, height: 400, deviceScaleFactor: 1, hasTouch: true, isMobile: true });
await sleep(1000);
await shot(7);
await p.close();

await browser.close();
server.close();
console.log(bad ? `${bad} FAILED` : 'all passed');
process.exit(bad ? 1 : 0);
