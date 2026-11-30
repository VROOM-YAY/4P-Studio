# 4P Studio

A fast, native digital audio workstation (DAW) for Windows, macOS and Linux, written in Rust.
It has a step sequencer, piano roll, playlist, mixer, and built-in instruments and effects.

## What it looks like

4P Studio is one dark window built around the **4P Violet** palette: a near-black canvas, violet
accents, cream highlights, and level meters that go green → amber → red. A transport bar runs across
the top with play, stop, tempo, the song position and the master level. The main area switches
between four views:

| View | Key | What is there |
| --- | --- | --- |
| **Beats** | `F6` | Step sequencer for drums and short patterns |
| **Piano Roll** | `F7` | Note editing with velocity, length and zoom |
| **Mixer** | `F9` | Channel strips, sends, levels and the effect chain |
| **Instrument & Effects** | `F10` | Sound design for the selected instrument and its effects |

A browser on the left lists instruments and effects. The playlist arranges patterns and audio clips
on a timeline. Everything is drawn with `egui` on `wgpu`, so it uses DX12 on Windows, Metal on macOS,
and Vulkan or OpenGL ES on Linux. There is no Electron and no embedded browser.

## Features

- Step sequencer, piano roll, playlist and mixer
- Built-in synthesizers, sampler, drum synthesis, EQ, dynamics, delay, reverb, filter and saturator
- Project model with MIDI, WAV, presets, templates, music theory and undo/redo
- FL Studio `.flp` project import
- Real-time audio engine (`cpal`) with offline rendering
- Imported FL Studio `.flstheme` colour palettes
- Native single binary, small compared with Electron-based DAWs

## Install

The app is built from source; the build produces a normal installer for each system.

### Windows

Requires [Rust](https://rustup.rs) and the Visual Studio C++ Build Tools.

```powershell
git clone https://github.com/VROOM-YAY/4P-Studio.git
cd 4P-Studio
.\update.bat
```

`update.bat` builds the app and the installer into `dist\`. Then run:

```powershell
.\dist\4P Studio Setup.exe
```

To build without the batch file:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\package.ps1
```

### macOS

Requires the Xcode command line tools (`xcode-select --install`) and Rust.

```bash
git clone https://github.com/VROOM-YAY/4P-Studio.git
cd 4P-Studio
sh packaging/macos/make-dmg.sh
open dist/4P-Studio-*-macos.dmg
```

Drag **4P Studio** onto **Applications**. The build is ad-hoc signed, not notarised by Apple, so the
first launch is blocked by Gatekeeper. Either right-click the app and choose **Open**, or clear the
quarantine flag once:

```bash
xattr -dr com.apple.quarantine "/Applications/4P Studio.app"
```

### Linux

Requires Rust and the usual audio and window libraries.

```bash
git clone https://github.com/VROOM-YAY/4P-Studio.git
cd 4P-Studio
sudo apt install -y pkg-config libasound2-dev libx11-dev libxkbcommon-dev libwayland-dev libgl1-mesa-dev
cargo install --locked cargo-deb cargo-generate-rpm
cargo build --release -p daw-app
cargo deb -p daw-app
cargo generate-rpm -p crates/daw-app
```

Install the package you just built:

```bash
sudo apt install ./target/debian/4p-studio_*_amd64.deb
# or, on Fedora/RHEL
sudo dnf install ./target/generate-rpm/4p-studio-*.x86_64.rpm
```

You can also run the binary directly without packaging:

```bash
cargo run --release -p daw-app
```

## Run from source

```bash
cargo run --release -p daw-app
```

## Test

```bash
cargo test --release
```

## Project layout

| Path | What it holds |
| --- | --- |
| `crates/daw-core` | Project data model, MIDI, WAV, presets, templates, music theory, FLP support, undo/redo |
| `crates/daw-dsp` | Synthesizers, sampler, drum synthesis, EQ, dynamics, delay, reverb, filter, saturator |
| `crates/daw-audio` | Real-time audio engine (`cpal`), clock, snapshots, offline rendering |
| `crates/daw-ui` | `egui`/`eframe` interface: sequencer, piano roll, playlist, mixer |
| `crates/daw-app` | Desktop application binary (`fourp-studio`) |
| `crates/studio-setup` | Standalone installer binary |
| `packaging/` | Linux and macOS packaging scripts |

`rust-toolchain.toml` pins the local Windows GNU toolchain; CI builds with plain stable.

## License

4P Studio is not yet licensed. Choose a licence before distributing it.
