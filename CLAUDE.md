# HexaVideo

HexaVideo is a video editor for Windows, Linux, macOS, Android and the web, written in Rust with egui/eframe.
It is one of the Hexa apps, which look and work alike. `README.md` says what it can do.

## Code
- `model.rs`, `edit.rs`: the project, and every timeline operation on it.
- `compose.rs`, `effects.rs`, `text.rs`, `shape.rs`, `path.rs`, `animate.rs`: the picture; preview and export share this code.
  `compose/gpu.rs` does the same on the graphics card.
- `decode.rs`, `ffmpeg.rs`, `audio.rs`, `engine.rs`, `jobs.rs`, `export.rs`: video, sound, preview, background work, output.
  Most have a `native.rs` and a `web.rs`. `ui/`: the interface. `web/`, `android/`: those versions.

## Checks
- Run `cargo test` before every commit and, after touching `#[cfg]` lines or web code, build the website.
- `tests/pipeline.rs` (accuracy, needs ffmpeg), `tests/ui.rs` (off-screen, pictures in `target/shots`), `tests/motion.rs`.
- Website: `node web/build.mjs` writes `web/dist`; needs `npm install` in `web` once.

## Rules
- The version is also in `android/app/build.gradle` (raise `versionCode` too).
- A new value that can be animated belongs in both `Clip::params_mut` and `Clip::named_params` (its keyframe lane).
- Its files end in `.hexavideo`. Older `.hexv` files must keep opening.
- The look comes from `vendor/hexa-ui`, a copy of the shared `Software\Shared\hexa-ui`. Never edit the copy: change the
  shared one and run `Software\Shared\sync.ps1`. Without that folder, leave the shared look as it is and say so.
- For colours use `hexa_ui::Palette` or this app's own theme constants. Dark is the default and greys stay neutral.
- Releases and the website are made only with `Software\release.ps1`. Raise the version in `Cargo.toml` first.
- Commit every finished change once its tests pass. Push and publish only when asked.
- The `target` folder holds only build output.
- The code is public, under 0BSD (`LICENSE`): commit no private data, addresses or keys. After changing a library or font, run
  `python -X utf8 Shared/licence/make.py <App>` in the `Software` folder, which renews `THIRD-PARTY.txt`.
