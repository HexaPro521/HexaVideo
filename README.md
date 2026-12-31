# HexaVideo

A non-linear video editor for Windows, written in Rust.

## Run

    cargo run --release                                          # the editor
    target\release\hexavideo.exe export project.hexavideo out.mp4     # render without a window

FFmpeg does the decoding and encoding. It is looked for next to the program, on
`PATH` and in `C:\ffmpeg\bin`; otherwise `winget install Gyan.FFmpeg`.

Press F1 in the editor for the keyboard shortcuts.

Right-click a clip and choose **Cut out silence** to remove its pauses of half a second or more. The picture linked to the
sound is cut with it. The time closes up only where no other track has something there.

Right-click music and choose **Quieter while others sound** to turn it down wherever a voice or another sound plays on the other
tracks. This makes keyframes for the volume, which you can change afterwards.

**Timeline > Markers and chapters...** names the markers and copies them as a list of chapters for video sites.

## Paths

**Create** has ready-made paths, and the **Path** tool (P) draws one: click for corners, drag for curves, click the first point to close it.

- **Border path** follows the outline of the selected title, shape, picture or video, and moves with it. For videos it is their frame.
- **Ring** and **Coil on an axis** go around the selected clip, and their far side passes behind it.
- **Trajectory:** drag the points of a drawn path; double-click the line to add one. **Keyframe trajectory** remembers where they are,
  so the path can change over time. **Change to points** makes a drawn path out of a border or ring.
- **Line start** and **Line end** choose which part is drawn. **Draw in**, **Draw out** and **Run** animate them.
- **Along the path** puts shapes, pictures or the letters of a text on it. They appear and disappear one after another, or with the line.
- **Follow** (in the settings of any other clip with a picture) moves that clip along a path.

**Keyframes** above the timeline shows those of the selected clip, one lane per value. Drag them, double-click a lane to add one, press
Del to remove them, and right-click for the motion between them.

## Layout

| File | Purpose |
| --- | --- |
| `model.rs`, `edit.rs` | Project document, and every timeline operation on it |
| `decode.rs`, `yuv.rs`, `ffmpeg.rs` | Frame-accurate video access through ffmpeg processes |
| `compose.rs`, `effects.rs`, `text.rs` | The picture; preview and export share this code |
| `shape.rs` | Drawn shapes: settings, outlines and rendering |
| `path.rs` | Paths: geometry, outlines of pictures, things along them, drawing |
| `animate.rs` | Ready-made In, Out and Loop animations; plain functions of time |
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
`tests/paths.rs` does the same for paths and keyframe lanes.
`tests/motion.rs` checks that the interface moves, ends up in the right place and then stops drawing.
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

## 32-bit systems

- **Windows 10, 32-bit:** `cargo build --release --target i686-pc-windows-msvc`. The usual FFmpeg is 64-bit only; `winget install Defisym.FFmpeg.GPL.8.1` has a 32-bit one. The window uses Vulkan or OpenGL, because wgpu 30 can't draw with DirectX 12 there.
- **Android and the website:** the same files work on 32-bit and 64-bit devices.
- **Linux:** `i686-unknown-linux-gnu` and `armv7-unknown-linux-gnueabihf` pass `cargo check`, but have not been built or run.

A 32-bit program can address 2 to 4 GB, so it keeps smaller caches (`mem::TIGHT`) and reads sound from disk in pages.

## Releases

`release.ps1` in the folder above this one makes the downloads of every Hexa app in the same way:

    ..\release.ps1 HexaVideo

They go to `Releases\HexaVideo\<version>` there, as `HexaVideo-<version>-<system>`, with their checksums.
The look (colours, fonts, the gradient, icons) is shared too: change it in `Shared\hexa-ui`, then run
`Shared\sync.ps1`, which updates the copy in `vendor/hexa-ui`.

## Licence

HexaVideo is free and open source under the [BSD Zero Clause License](LICENSE): use it, change it, share it or sell it, for any
purpose. Naming the author is welcome, but not needed. Libraries and fonts by other people keep their own licences, which are
in [THIRD-PARTY.txt](THIRD-PARTY.txt); pass that file on with the app.
