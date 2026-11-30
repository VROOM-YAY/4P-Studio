# 4P Studio

A fast, native digital audio workstation (DAW) written in Rust—featuring a step sequencer, piano roll, playlist, mixer, and built-in instruments and effects.

## Workspace Structure

- `crates/daw-core` — Project data model, MIDI, WAV, presets, templates, music theory, FLP support, and undo/redo
- `crates/daw-dsp` — Built-in synthesizers, sampler, drum synthesis, EQ, dynamics, delay, reverb, filter, and saturator
- `crates/daw-audio` — Real-time audio engine (`cpal`), clock, snapshots, and offline rendering
- `crates/daw-ui` — `egui` / `eframe` interface for the sequencer, piano roll, playlist, and mixer
- `crates/daw-app` — Desktop application binary (`fourp-studio`) using `wgpu` (DX12 on Windows, Metal on macOS, Vulkan/GLES on Linux)
- `crates/studio-setup` — Standalone installer binary

## Building & Testing

Run the test suite:

```sh
cargo test --release
```

Build the app:

```sh
cargo build --release -p daw-app
```

On Windows, `update.bat` builds the app and installer. Cross-platform installers (Windows `.exe`, Linux `.deb`/`.rpm`, macOS `.dmg`) are also built via `.github/workflows/build.yml`.
