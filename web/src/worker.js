// Everything that touches media: probing, decoding, encoding and disk copies.
// It runs beside the page so that the interface stays responsive.
import {
  ALL_FORMATS, AudioSample, AudioSampleSink, AudioSampleSource, BlobSource, BufferTarget, Input, Mp4OutputFormat,
  Output, StreamTarget, VideoSample, VideoSampleSink, VideoSampleSource, WavOutputFormat, WebMOutputFormat,
  canEncodeAudio, canEncodeVideo,
} from 'mediabunny';

const files = new Map(); // path -> File
const inputs = new Map(); // path -> promise of { video, audio, t0, duration }
const streams = new Map();

const isImage = (f) => f.type ? f.type.startsWith('image/') : /\.(png|jpe?g|webp|gif|bmp|avif)$/i.test(f.name);

function open(path) {
  if (!inputs.has(path)) {
    const p = (async () => {
      const file = files.get(path);
      if (!file) throw new Error('The file is missing.');
      const input = new Input({ source: new BlobSource(file), formats: ALL_FORMATS });
      if (!(await input.canRead())) throw new Error('This file type is not supported here.');
      const video = await input.getPrimaryVideoTrack();
      const audio = await input.getPrimaryAudioTrack();
      const tracks = [video, audio].filter(Boolean);
      if (!tracks.length) throw new Error('No picture or sound was found in this file.');
      // Compressed sound often begins with a few samples before zero that only
      // warm up the decoder. They must not shift the picture.
      let t0 = await input.getFirstTimestamp(tracks);
      if (t0 < 0) t0 = video ? Math.min(0, await input.getFirstTimestamp([video])) : 0;
      return { input, video, audio, t0, tracks };
    })();
    p.catch(() => inputs.delete(path));
    inputs.set(path, p);
  }
  return inputs.get(path);
}

async function probe(path) {
  const file = files.get(path);
  const out = {
    path, kind: 'video', duration: 0, width: 0, height: 0, fps: 30, has_audio: false, vcodec: '', acodec: '', alpha: false,
  };
  if (isImage(file)) {
    const b = await createImageBitmap(file);
    Object.assign(out, { kind: 'image', width: b.width, height: b.height, alpha: true });
    b.close();
    return out;
  }
  const m = await open(path);
  let { video, audio } = m;
  if (video && !(await video.canDecode())) {
    const c = String(await video.getCodec() ?? 'an unknown codec').toUpperCase();
    throw new Error(`This browser cannot play ${c} video. Convert it to H.264, or use the Windows version.`);
  }
  if (audio && !(await audio.canDecode())) {
    if (!video) throw new Error('This browser cannot play the sound format of this file.');
    audio = null;
  }
  out.duration = (await m.input.computeDuration([video, audio].filter(Boolean))) - m.t0;
  if (video) {
    out.width = await video.getDisplayWidth();
    out.height = await video.getDisplayHeight();
    out.fps = (await video.computePacketStats(300)).averagePacketRate || 30;
    out.vcodec = String(await video.getCodec());
    out.alpha = await video.canBeTransparent();
  } else {
    out.kind = 'audio';
  }
  out.has_audio = !!audio;
  if (audio) out.acodec = String(await audio.getCodec());
  return out;
}

const canvases = new Map();
function context(w, h) {
  const k = `${w}x${h}`;
  if (!canvases.has(k)) {
    if (canvases.size > 6) canvases.clear();
    const c = new OffscreenCanvas(w, h).getContext('2d', { willReadFrequently: true });
    c.imageSmoothingQuality = 'medium';
    canvases.set(k, c);
  }
  return canvases.get(k);
}

/** RGBA pixels of a decoded sample or bitmap at the wanted size. */
function pixels(img, w, h) {
  const c = context(w, h);
  c.clearRect(0, 0, w, h);
  if (img instanceof VideoSample) img.draw(c, 0, 0, w, h);
  else c.drawImage(img, 0, 0, w, h);
  return c.getImageData(0, 0, w, h).data;
}

// ------------------------------------------------------------- frame streams

async function runStream(s) {
  const m = await open(s.path);
  if (!m.video) throw new Error('No picture');
  const lead = Math.max(3, Math.min(12, Math.floor(64e6 / (s.w * s.h * 4))));
  let first = true;
  let late = null; // newest sample that was skipped to catch up
  const emit = (sample, idx, skipped = false) => {
    const px = pixels(sample, s.w, s.h);
    postMessage({ t: 'frame', id: s.id, idx, px, skipped }, [px.buffer]);
  };
  try {
    for await (const sample of new VideoSampleSink(m.video).samples(m.t0 + s.first / s.fps + 1e-4)) {
      let idx = Math.round((sample.timestamp - m.t0) * s.fps);
      if (first) idx = Math.min(idx, s.first);
      first = false;
      if (s.closed) {
        sample.close();
        break;
      }
      if (s.want - idx > 12) {
        late?.sample.close();
        late = { sample, idx };
        continue;
      }
      if (late) {
        emit(late.sample, late.idx, true);
        late.sample.close();
        late = null;
      }
      emit(sample, idx);
      sample.close();
      while (!s.closed && idx >= s.want + lead) await new Promise((r) => (s.wake = r));
      if (s.closed) break;
    }
    if (late && !s.closed) emit(late.sample, late.idx, true);
  } finally {
    late?.sample.close();
  }
}

// -------------------------------------------------------------------- sound

/** Interleaved stereo from any channel layout. */
function stereo(sample) {
  const n = sample.numberOfFrames;
  const ch = Array.from({ length: sample.numberOfChannels }, (_, planeIndex) => {
    const d = new Float32Array(n);
    sample.copyTo(d, { planeIndex, format: 'f32-planar' });
    return d;
  });
  const out = new Float32Array(n * 2);
  const surround = ch.length >= 6;
  for (let i = 0; i < n; i++) {
    let l = ch[0][i];
    let r = (ch[1] ?? ch[0])[i];
    if (surround) {
      const c = ch[2][i] * 0.7071;
      l = (l + c + ch[4][i] * 0.7071) / 2.4142;
      r = (r + c + ch[5][i] * 0.7071) / 2.4142;
    }
    out[2 * i] = l;
    out[2 * i + 1] = r;
  }
  return out;
}

async function loadAudio(path) {
  let ok = false;
  try {
    const m = await open(path);
    if (m.audio && (await m.audio.canDecode())) {
      let parts = [];
      let size = 0;
      let at = 0;
      let rate = 48000;
      const flush = () => {
        if (!size) return;
        const all = new Float32Array(size);
        let o = 0;
        for (const p of parts) {
          all.set(p, o);
          o += p.length;
        }
        postMessage({ t: 'audio', path, rate, at, data: all }, [all.buffer]);
        parts = [];
        size = 0;
      };
      for await (const s of new AudioSampleSink(m.audio).samples()) {
        const start = s.timestamp - m.t0;
        rate = s.sampleRate;
        // Start a new block after a hole in the sound.
        if (size && Math.abs(start - (at + size / 2 / rate)) > 0.002) flush();
        if (!size) at = start;
        const d = stereo(s);
        s.close();
        parts.push(d);
        size += d.length;
        if (size > rate * 4) flush();
      }
      flush();
      ok = true;
    }
  } catch (e) {
    console.warn('sound', path, e);
  }
  postMessage({ t: 'audioEnd', path, ok });
}

// --------------------------------------------------------------- thumbnails

async function thumbs({ path, w, h, count, secsPer }) {
  let data = new Uint8ClampedArray(0);
  let alpha = false;
  try {
    if (isImage(files.get(path))) {
      const b = await createImageBitmap(files.get(path));
      data = pixels(b, w, h);
      b.close();
      alpha = true;
    } else {
      const m = await open(path);
      alpha = await m.video.canBeTransparent();
      const times = Array.from({ length: count }, (_, i) => m.t0 + (i + 0.5) * secsPer);
      const all = new Uint8ClampedArray(w * h * 4 * count);
      const size = w * h * 4;
      let i = 0;
      for await (const s of new VideoSampleSink(m.video).samplesAtTimestamps(times)) {
        if (s) {
          all.set(pixels(s, w, h), i * size);
          s.close();
        } else if (i > 0) {
          all.copyWithin(i * size, (i - 1) * size, i * size);
        }
        i++;
      }
      data = all;
    }
  } catch (e) {
    console.warn('thumbnails', path, e);
  }
  postMessage({ t: 'thumbs', path, w, h, secsPer, alpha, data }, [data.buffer]);
}

// ----------------------------------------------------------- private storage

async function dir(path, create = true) {
  let d = await navigator.storage.getDirectory();
  for (const p of path) d = await d.getDirectoryHandle(p, { create });
  return d;
}

let copies = Promise.resolve();
/** Keep a copy, so the project still works on the next visit. */
function keep(path, file) {
  copies = copies.then(async () => {
    while (out) await new Promise((r) => setTimeout(r, 1000)); // not during an export
    const { quota = 0, usage = 0 } = await navigator.storage.estimate();
    if (file.size > (quota - usage) * 0.9) throw new Error('storage is full');
    const [, id, name] = path.split('/');
    const h = await (await dir(['media', id])).getFileHandle(name, { create: true });
    const a = await h.createSyncAccessHandle();
    try {
      let at = 0;
      const reader = file.stream().getReader();
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        at += a.write(value, { at });
      }
      a.truncate(at);
      a.flush();
    } finally {
      a.close();
    }
  }).catch((e) => {
    console.warn('keep', path, e);
    postMessage({ t: 'error', text: `${file.name} can be edited now, but was too big to keep here. You will be asked for it next time.` });
  });
}

// ------------------------------------------------------------------- export

let out = null;
const VIDEO = { H264: 'avc', Hevc: 'hevc', Av1: 'av1', Vp9: 'vp9' };

async function exportStart(s) {
  const bitsPerPixel = 0.03 * 2 ** (s.quality / 24) * (s.format === 'H264' ? 1 : 0.6);
  const videoCfg = { codec: VIDEO[s.format], bitrate: Math.max(2e5, Math.round(s.w * s.h * s.fps * bitsPerPixel)) };
  if (s.video && !(await canEncodeVideo(videoCfg.codec, { width: s.w, height: s.h, bitrate: videoCfg.bitrate }))) {
    throw new Error(`This device cannot encode this format at ${s.w} x ${s.h}. Choose a smaller size or another format.`);
  }
  const format = s.format === 'Wav' ? new WavOutputFormat()
    : s.format === 'Vp9' ? new WebMOutputFormat()
    : new Mp4OutputFormat({ fastStart: false });
  let audioCfg = null;
  if (s.audio) {
    if (s.format === 'Wav') audioCfg = { codec: 'pcm-s16' };
    else {
      const bitrate = s.kbps * 1000;
      for (const codec of s.format === 'Vp9' ? ['opus'] : ['aac', 'opus']) {
        if (await canEncodeAudio(codec, { numberOfChannels: 2, sampleRate: 48000, bitrate })) {
          audioCfg = { codec, bitrate };
          break;
        }
      }
      if (!audioCfg) throw new Error('This browser cannot encode sound in this format.');
    }
  }
  // Write to private storage when possible, so length is not limited by memory.
  let handle = null;
  let access = null;
  let target;
  try {
    handle = await (await dir(['export'])).getFileHandle(`${Date.now()}`, { create: true });
    access = await handle.createSyncAccessHandle();
    target = new StreamTarget(new WritableStream({
      write(c) {
        if (access.write(c.data, { at: c.position }) !== c.data.length) throw new Error('The storage is full.');
      },
    }));
  } catch {
    handle = null;
    target = new BufferTarget();
  }
  const output = new Output({ format, target });
  out = { s, output, handle, access, target };
  if (s.video) {
    out.video = new VideoSampleSource({ ...videoCfg, keyFrameInterval: 2 });
    output.addVideoTrack(out.video, { frameRate: s.fps });
  }
  if (audioCfg) {
    out.audio = new AudioSampleSource(audioCfg);
    output.addAudioTrack(out.audio);
  }
  await output.start();
}

async function exportFrame({ data, index }) {
  const { w, h, fps } = out.s;
  const v = new VideoSample(data, {
    format: 'I420', codedWidth: w, codedHeight: h, timestamp: index / fps, duration: 1 / fps,
    colorSpace: { primaries: 'bt709', transfer: 'bt709', matrix: 'bt709', fullRange: false },
  });
  await out.video.add(v);
  v.close();
}

async function exportAudio({ data, at }) {
  const a = new AudioSample({ data, format: 'f32', numberOfChannels: 2, sampleRate: 48000, timestamp: at });
  await out.audio.add(a);
  a.close();
}

async function exportFinish() {
  const o = out;
  await o.output.finalize();
  out = null;
  o.access?.close();
  return { file: o.handle ? await o.handle.getFile() : new Blob([o.target.buffer]), type: o.output.format.mimeType };
}

async function exportAbort() {
  const o = out;
  out = null;
  try {
    await o?.output.cancel();
  } catch {}
  o?.access?.close();
  if (o?.handle) await (await dir(['export'])).removeEntry(o.handle.name).catch(() => {});
}

async function formats() {
  const size = { width: 1280, height: 720 };
  const names = [];
  for (const [n, c] of Object.entries(VIDEO)) if (await canEncodeVideo(c, size).catch(() => false)) names.push(n);
  names.push('Wav');
  if (await canEncodeAudio('aac', { numberOfChannels: 2, sampleRate: 48000 }).catch(() => false)) names.push('Aac');
  return names;
}

const calls = { exportStart, exportFrame, exportAudio, exportFinish, exportAbort, formats };

onmessage = async ({ data: m }) => {
  switch (m.t) {
    case 'have':
      files.set(m.path, m.file);
      break;
    case 'import':
      files.set(m.path, m.file);
      try {
        postMessage({ t: 'imported', json: JSON.stringify(await probe(m.path)) });
        keep(m.path, m.file);
      } catch (e) {
        postMessage({ t: 'error', text: `${m.file.name}: ${e.message}` });
      }
      break;
    case 'open': {
      const s = { ...m, closed: false, wake: null };
      streams.set(m.id, s);
      try {
        await runStream(s);
      } catch (e) {
        if (!s.closed) postMessage({ t: 'error', text: `A video could not be read: ${e.message}` });
      }
      if (!s.closed) postMessage({ t: 'end', id: m.id });
      break;
    }
    case 'want': {
      const s = streams.get(m.id);
      if (s) {
        s.want = Math.max(s.want, m.idx);
        s.wake?.();
      }
      break;
    }
    case 'close': {
      const s = streams.get(m.id);
      if (s) {
        s.closed = true;
        s.wake?.();
        streams.delete(m.id);
      }
      break;
    }
    case 'image':
      try {
        const b = await createImageBitmap(files.get(m.path), { resizeWidth: m.w, resizeHeight: m.h, resizeQuality: 'high' });
        const px = pixels(b, m.w, m.h);
        b.close();
        postMessage({ t: 'image', path: m.path, w: m.w, h: m.h, px }, [px.buffer]);
      } catch (e) {
        console.warn('image', m.path, e);
        postMessage({ t: 'image', path: m.path, w: 0, h: 0, px: new Uint8ClampedArray(0) });
      }
      break;
    case 'loadAudio':
      loadAudio(m.path);
      break;
    case 'thumbs':
      thumbs(m);
      break;
    case 'call':
      try {
        postMessage({ t: 'done', n: m.n, value: await calls[m.name](m.arg) });
      } catch (e) {
        postMessage({ t: 'done', n: m.n, error: e?.message ?? String(e) });
      }
      break;
  }
};
