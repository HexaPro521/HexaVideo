// The page around the editor: files, storage, sound output and start-up.
// The editor itself is Rust (../../src); it calls `hexa.*` and is called back.
import init, * as editor from './pkg/hexavideo.js';

const app = globalThis.HexaAndroid ?? null; // set by the Android app
const worker = new Worker('worker.js', { type: 'module' });
const files = new Map();
const bytes = (a) => new Uint8Array(a.buffer, a.byteOffset, a.byteLength);

// ------------------------------------------------------------------ worker

let waiting = [];
const pending = new Map();
let calls = 0;
const call = (name, arg, transfer = []) => new Promise((resolve, reject) => {
  pending.set(++calls, { resolve, reject });
  worker.postMessage({ t: 'call', n: calls, name, arg }, transfer);
});

worker.onmessage = ({ data: m }) => {
  switch (m.t) {
    case 'frame': editor.on_frame(m.id, m.idx, m.skipped, bytes(m.px)); break;
    case 'end': editor.on_stream_end(m.id); break;
    case 'image': editor.on_image(m.path, m.w, m.h, bytes(m.px)); break;
    case 'audio': editor.on_audio(m.path, m.rate, m.at, m.data); break;
    case 'audioEnd': editor.on_audio_end(m.path, m.ok); break;
    case 'thumbs': editor.on_thumbs(m.path, m.w, m.h, m.secsPer, m.alpha, bytes(m.data)); break;
    case 'imported': editor.on_import(m.json); break;
    case 'error': editor.on_error(m.text); break;
    case 'done': {
      const p = pending.get(m.n);
      pending.delete(m.n);
      m.error === undefined ? p.resolve(m.value) : p.reject(new Error(m.error));
      break;
    }
  }
  const w = waiting;
  waiting = [];
  w.forEach((f) => f());
};
worker.onerror = (e) => crash(e.message);

// ----------------------------------------------------------------- storage

let db = null;
const openDb = () => new Promise((resolve, reject) => {
  const r = indexedDB.open('hexavideo', 1);
  r.onupgradeneeded = () => r.result.createObjectStore('files');
  r.onsuccess = () => resolve(r.result);
  r.onerror = () => reject(r.error);
});
const table = (mode) => db.transaction('files', mode).objectStore('files');
const all = (what) => new Promise((resolve, reject) => {
  const r = table('readonly')[what]();
  r.onsuccess = () => resolve(r.result);
  r.onerror = () => reject(r.error);
});

/** Hand everything kept from earlier visits to the editor. */
async function restore() {
  try {
    db = await openDb();
  } catch (e) {
    console.warn('storage', e);
    return editor.on_error('This browser window does not keep data. Download your project file before you leave.');
  }
  const [names, values] = [await all('getAllKeys'), await all('getAll')];
  const used = new Set();
  names.forEach((n, i) => {
    editor.on_file(n, values[i]);
    if (n.endsWith('.hexv')) {
      try {
        JSON.parse(new TextDecoder().decode(values[i])).media.forEach((m) => used.add(m.path));
      } catch {}
    }
  });
  // Only tidy up when no other tab could be using the files.
  navigator.locks?.request('hexavideo', { mode: 'shared' }, () => new Promise(() => {}));
  const held = (await navigator.locks?.query())?.held ?? [];
  const alone = held.filter((l) => l.name === 'hexavideo').length <= 1 && !!navigator.locks;
  try {
    const root = await navigator.storage.getDirectory();
    if (alone) await root.removeEntry('export', { recursive: true }).catch(() => {});
    const media = await root.getDirectoryHandle('media', { create: true });
    for await (const [id, d] of media.entries()) {
      let good = false;
      for await (const [name, h] of d.entries()) {
        const path = `media/${id}/${name}`;
        const f = await h.getFile();
        // The folder name records the size, which exposes unfinished copies.
        if (used.has(path) && parseInt(id, 36) === f.size) {
          good = true;
          have(path, f);
          editor.on_media(path);
        }
      }
      if (!good && alone) await media.removeEntry(id, { recursive: true }).catch(() => {});
    }
  } catch (e) {
    console.warn('media storage', e);
  }
}

function have(path, file) {
  files.set(path, file);
  worker.postMessage({ t: 'have', path, file });
}

// ------------------------------------------------------------ files in, out

/** Take files from a dialog or a drop. */
async function take(kind, list) {
  for (const f of list) {
    const ext = f.name.split('.').pop().toLowerCase();
    const k = kind === 'media' && (ext === 'hexavideo' || ext === 'hexv') ? 'project' : kind === 'media' && ext === 'srt' ? 'srt' : kind;
    if (k === 'media' || k.startsWith('relink')) {
      if (k !== 'media') editor.on_picked(k, []);
      const path = `media/${f.size.toString(36)}-${(f.lastModified || 0).toString(36)}/${f.name}`;
      files.set(path, f);
      worker.postMessage({ t: 'import', path, file: f });
      navigator.storage?.persist?.();
    } else {
      const data = new Uint8Array(await f.arrayBuffer());
      const path = `${k.startsWith('lut') ? 'lut' : 'picked'}/${f.name}`;
      editor.on_file(path, data);
      if (k.startsWith('lut')) hexa.store(path, data);
      editor.on_picked(k, [path]);
    }
  }
}

const MIME = { mp4: 'video/mp4', webm: 'video/webm', m4a: 'audio/mp4', wav: 'audio/wav', png: 'image/png' };

async function save(name, blob) {
  const type = MIME[name.split('.').pop()] ?? 'application/octet-stream';
  if (app) {
    if (!app.saveStart(name, type)) throw new Error('The file could not be created.');
    const size = 3 << 18;
    for (let at = 0; at < blob.size; at += size) {
      const b = new Uint8Array(await blob.slice(at, at + size).arrayBuffer());
      let s = '';
      for (let i = 0; i < b.length; i += 8192) s += String.fromCharCode.apply(null, b.subarray(i, i + 8192));
      if (!app.saveChunk(btoa(s))) throw new Error('The storage is full.');
    }
    if (!app.saveEnd()) throw new Error('The file could not be saved.');
    return;
  }
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob.slice(0, blob.size, type));
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 600_000);
}
const saveSmall = (name, blob) => save(name, blob).then(
  () => app && editor.on_error(`Saved ${name} to Downloads or Pictures, under HexaVideo.`),
  (e) => editor.on_error(e.message),
);

// ------------------------------------------------------------------- sound

let audio = null;
let voices = null;
function sound() {
  audio ??= new AudioContext({ sampleRate: 48000, latencyHint: 'interactive' });
  if (audio.state !== 'running') audio.resume();
  return audio;
}
// Browsers allow sound only after a gesture.
for (const e of ['mousedown', 'pointerup', 'touchend', 'keydown']) addEventListener(e, sound, { capture: true });

let exporting = [];
let failed = null;
let exportName = '';
/** Let a few pieces queue up so that rendering and encoding overlap. */
async function queue(promise) {
  promise.catch((e) => (failed ??= e));
  exporting.push(promise);
  if (exporting.length > 4) await exporting.shift().catch(() => {});
  if (failed) throw failed;
}
let lock = null;
async function awake(on) {
  app?.keepAwake(on);
  try {
    if (on) lock = await navigator.wakeLock?.request('screen');
    else await lock?.release();
  } catch {}
}

const hexa = {
  store(path, data) {
    // The view belongs to the editor's memory, so copy it.
    try {
      const r = db && table('readwrite').put(data.slice(), path);
      if (r) r.onerror = () => editor.on_error('The project could not be stored: the browser storage is full.');
    } catch (e) {
      console.warn('store', e);
    }
  },
  unstore: (path) => db && table('readwrite').delete(path),
  deliver: (name, data) => saveSmall(name, new Blob([data.slice()])),
  deliver_png(name, w, h, rgba) {
    const c = new OffscreenCanvas(w, h);
    c.getContext('2d').putImageData(new ImageData(new Uint8ClampedArray(rgba), w, h), 0, 0);
    c.convertToBlob().then((b) => saveSmall(name, b));
  },
  pick(kind, accept, multiple) {
    const i = document.createElement('input');
    i.type = 'file';
    i.multiple = multiple;
    // Phones do not know our own extensions and would grey everything out.
    if (accept.includes('/') || !matchMedia('(pointer: coarse)').matches) i.accept = accept;
    i.style.display = 'none';
    document.body.append(i);
    i.onchange = () => take(kind, [...i.files]).finally(() => i.remove());
    i.oncancel = () => i.remove();
    i.click();
  },
  fullscreen(on) {
    if (app) return app.fullscreen(on);
    if (on) document.documentElement.requestFullscreen?.().catch(() => {});
    else if (document.fullscreenElement) document.exitFullscreen();
  },
  title: (t) => (document.title = t),
  is_app: () => !!app,
  leave: () => app?.leave(),

  thumbs: (path, w, h, count, secsPer) => worker.postMessage({ t: 'thumbs', path, w, h, count, secsPer }),
  open_stream: (id, path, w, h, first, fps) => worker.postMessage({ t: 'open', id, path, w, h, first, fps, want: first }),
  want: (id, idx) => worker.postMessage({ t: 'want', id, idx }),
  close_stream: (id) => worker.postMessage({ t: 'close', id }),
  load_image: (path, w, h) => worker.postMessage({ t: 'image', path, w, h }),
  load_audio: (path) => worker.postMessage({ t: 'loadAudio', path }),

  audio_start() {
    const a = sound();
    voices = a.createGain();
    voices.connect(a.destination);
    return a.currentTime + 0.06;
  },
  audio_push(samples, when) {
    const n = samples.length / 2;
    const b = audio.createBuffer(2, n, 48000);
    for (let c = 0; c < 2; c++) {
      const d = b.getChannelData(c);
      for (let i = 0; i < n; i++) d[i] = samples[2 * i + c];
    }
    const s = audio.createBufferSource();
    s.buffer = b;
    s.connect(voices);
    s.start(when);
  },
  /** Clock of what is being heard, not of what is being computed. */
  audio_time: () => (audio ? audio.currentTime - (audio.outputLatency || audio.baseLatency || 0) : 0),
  audio_stop() {
    voices?.disconnect();
    voices = null;
  },

  arrival: () => new Promise((r) => {
    waiting.push(r);
    setTimeout(r, 250);
  }),
  breathe: () => new Promise((r) => {
    const c = new MessageChannel();
    c.port1.onmessage = () => {
      c.port1.close();
      r();
    };
    c.port2.postMessage(0);
  }),

  async export_start(json) {
    const s = JSON.parse(json);
    exportName = s.name;
    exporting = [];
    failed = null;
    awake(true);
    await call('exportStart', s);
  },
  export_frame: (data, index) => queue(call('exportFrame', { data, index }, [data.buffer])),
  export_audio: (data, at) => queue(call('exportAudio', { data, at }, [data.buffer])),
  async export_finish() {
    await Promise.allSettled(exporting);
    if (failed) throw failed;
    const { file } = await call('exportFinish');
    await save(exportName, file);
    awake(false);
  },
  async export_abort() {
    await Promise.allSettled(exporting);
    await call('exportAbort').catch(() => {});
    awake(false);
  },
};
globalThis.hexa = hexa;
globalThis.hexaBack = () => editor.on_back();

// -------------------------------------------------------------------- page

function crash(text) {
  console.error(text);
  document.getElementById('crash').hidden = false;
  document.getElementById('why').textContent = String(text).slice(0, 300);
}

addEventListener('dragover', (e) => {
  e.preventDefault();
  e.stopImmediatePropagation();
}, { capture: true });
addEventListener('drop', (e) => {
  e.preventDefault();
  e.stopImmediatePropagation();
  take('media', [...(e.dataTransfer?.files ?? [])]);
}, { capture: true });
// The browser's own shortcuts for these would get in the way.
addEventListener('keydown', (e) => {
  if ((e.ctrlKey || e.metaKey) && !e.altKey && 'soedkl'.includes(e.key.toLowerCase())) e.preventDefault();
  if (e.key === 'F1') e.preventDefault();
}, { capture: true });
document.getElementById('reload').onclick = () => location.reload();

try {
  if (!globalThis.VideoDecoder || !globalThis.OffscreenCanvas) {
    throw new Error('This browser is too old for HexaVideo. It needs WebCodecs: use a current Chrome, Edge, Firefox or Safari over https.');
  }
  await init({ module_or_path: 'hexavideo_bg.wasm' });
  await restore();
  addEventListener('error', (e) => e.error instanceof WebAssembly.RuntimeError && crash(e.message));
  addEventListener('unhandledrejection', (e) => e.reason instanceof WebAssembly.RuntimeError && crash(e.reason.message));
  call('formats').then((f) => editor.on_formats(f));
  await editor.start(document.getElementById('editor'));
  document.getElementById('loading').remove();
} catch (e) {
  document.getElementById('loading').remove();
  crash(e?.message ?? e);
}
if (!app && 'serviceWorker' in navigator && location.protocol === 'https:') navigator.serviceWorker.register('sw.js');
