# HexaVideo

A non-linear video editor for Windows, written in Rust.

## Run

    cargo run --release                                          # the editor
    target\release\hexavideo.exe export project.hexv out.mp4     # render without a window

FFmpeg does the decoding and encoding. It is looked for next to the program, on
`PATH` and in `C:\ffmpeg\bin`; otherwise `winget install Gyan.FFmpeg`.

Press F1 in the editor for the keyboard shortcuts.

## Layout

| File | Purpose |
| --- | --- |
| `model.rs`, `edit.rs` | Project document, and every timeline operation on it |
| `decode.rs`, `yuv.rs`, `ffmpeg.rs` | Frame-accurate video access through ffmpeg processes |
| `compose.rs`, `effects.rs`, `text.rs` | The picture; preview and export share this code |
| `audio.rs` | Sound cache, mixer, playback and the master clock |
| `engine.rs`, `jobs.rs` | Preview thread; imports, thumbnails and proxies |
| `export.rs`, `srt.rs` | Output files, subtitles |
| `ui/` | The interface (egui) |

Settings, the sound cache, proxies and autosaves live in `%LOCALAPPDATA%\HexaVideo`.
The cache and proxy folders can be deleted at any time.

## Tests

    cargo test

`tests/pipeline.rs` checks frame accuracy, colour and sync against generated
footage. `tests/ui.rs` operates the real interface and leaves pictures in `target/shots`.
`cargo run --release --example bench -- footage.mp4 out_folder` measures speed.

## Website and Android app

Both use the same Rust editor, compiled to WebAssembly; `web/src` holds the page and the WebCodecs media worker.

- Website: `cd web`, `npm install`, `node build.mjs` writes `web/dist`; `node serve.mjs` shows it at http://localhost:8080. Needs the `wasm32-unknown-unknown` Rust target and `wasm-bindgen-cli` 0.2.130. Host `web/dist` anywhere that serves https.
- Android: build the website first, then `cd android` and `./gradlew assembleRelease`. The APK is signed with the local debug key.
- Tests: `cd web`, `node test.mjs` (Chrome, ffmpeg and the desktop release build).

## Linux and macOS

The desktop program is the same on Windows, Linux and macOS, and needs FFmpeg on each. `packaging/linux.sh` makes a `.tar.gz` and a `.deb`; `packaging/macos.sh` makes an app for Apple and Intel processors. GitHub builds and tests both with `gh workflow run build.yml` (add `-f macos=false` for Linux only, as macOS minutes count ten times).

## Graphics card

The desktop program composes layers, effects and transitions on the graphics card, through Vulkan or DirectX 12 on Windows, Vulkan on Linux and Metal on macOS. Hold the mouse over the preview time at the bottom right to see what it uses. Without a suitable card, or if the card fails, it uses the processor and makes the same pictures.

To override the choice, set `WGPU_BACKEND` to `vulkan`, `dx12` or `metal`, or `HEXAVIDEO_GPU` to `off`. The shaders are in `src/compose/gpu.wgsl`; `cargo test graphics` compares them with the processor's version.
