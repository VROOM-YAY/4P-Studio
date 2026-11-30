# Native Windows Build Toolchain & Workspace Report (`fl-clean-daw`)

**Target Workspace:** `C:\Users\VICTUS\.gemini\antigravity\scratch\fl-clean-daw`  
**Stack Policy:** 100% pure-Rust native Windows desktop GUI (`eframe`/`egui` + `glow` OpenGL) and low-latency audio (`cpal` WASAPI) — **zero Electron, zero Chromium, zero WebView2, zero MSVC `link.exe`, and zero external C/C++ compilers**.

---

## 1. Host Environment & Rust Toolchain Verification

| Tool / Component | Verified State |
|---|---|
| `rustc` | `1.100.0` (`0ef1bc386 2026-11-09`), LLVM `23.1.5` |
| `cargo` | `1.100.0` (`3acc79c0c 2026-11-05`) |
| Machine default toolchain | `stable-x86_64-pc-windows-msvc` |
| Workspace pinned toolchain | `stable-x86_64-pc-windows-gnu` (via `rust-toolchain.toml`) |
| Installed `gnu` components | `cargo`, `clippy`, `llvm-tools`, `rust-docs`, `rust-mingw`, `rust-std`, `rustc`, `rustfmt` |
| Target triple | `x86_64-pc-windows-gnu` |
| External `cl` / `link` / `gcc` / `clang` / `zig` | `NOT FOUND` on `PATH` (only rustup's bundled self-contained tools are used) |
| Other machine runtimes (unused by build) | `uv` (`C:\Users\VICTUS\.local\bin\uv.exe`), `node` (`C:\Program Files\nodejs\node.exe`), `dotnet` (`C:\Program Files\dotnet\dotnet.exe`) |

### Why `x86_64-pc-windows-msvc` and `x86_64-pc-windows-gnullvm` Were Rejected
1. **`x86_64-pc-windows-msvc`:** Fails immediately at link time (`error: linker 'link.exe' not found`) because Visual Studio / MSVC Build Tools are not installed.
2. **`x86_64-pc-windows-gnullvm` (`-Clinker=rust-lld.exe`):** Fails on missing UCRT / `libunwind.a` symbols (`__p___initenv`, `_crt_atexit` undefined when linking against GNU MSVCRT objects) because the `gnullvm` target sysroot lacks complete self-contained UCRT libraries.

---

## 2. Self-Contained `x86_64-pc-windows-gnu` Solution (`llvm-dlltool` + `ld.lld`)

Out of the box on Windows without MSYS2/MinGW on `PATH`, the `stable-x86_64-pc-windows-gnu` toolchain hits three subtle linker defects when building modern pure-Rust crates (`windows-link v0.2.1` `raw-dylib` + `eframe`/`egui`):

1. **Bundled `self-contained\dlltool.exe` fails on `raw-dylib`:**  
   Crates such as `parking_lot_core`, `libloading`, and `windows-sys` (`v0.61.2`) use `raw-dylib` imports via `windows-link v0.2.1`, causing `rustc` to invoke `dlltool.exe`. Rustup's `self-contained\dlltool.exe` fails with `CreateProcess` because `as.exe` is not shipped, whereas `llvm-tools`'s `llvm-ar.exe` (`67,044,952` bytes) implements `llvm-dlltool` when invoked as `dlltool.exe` alongside `libgcc_s_seh-1.dll` (`142,336` bytes) and `libwinpthread-1.dll` (`53,760` bytes).
2. **GNU `ld.exe` corrupts mixed `raw-dylib` + `libkernel32.a` IAT tables (`0xc0000005`):**  
   When `daw-ui` / `daw-app` binaries linked via rustup's default GNU `ld.exe`, both debug and `--release` executables crashed at process startup with `0xc0000005` (`STATUS_ACCESS_VIOLATION`) before reaching `main()` / test harness (`llvm-readobj --coff-imports` showed duplicate `kernel32.dll` raw-dylib import descriptors alongside `KERNEL32.dll`). Linking with LLVM `LLD 23.1.5` fixes the startup crash cleanly.
3. **Self-contained `x86_64-w64-mingw32-gcc.exe` ignores `-fuse-ld=lld` and `lld-wrapper` checks `argv[0]`:**  
   `self-contained\x86_64-w64-mingw32-gcc.exe` always searches `-B<dir>/` for `ld.exe` (ignoring `-fuse-ld=lld`), while toolchain `gcc-ld\ld.lld.exe` rejects invocation as `ld.exe` (`lld-wrapper: executable has unexpected name: Some("ld.exe")`).

### Implemented Workspace Configuration (Zero Disk Overhead Hardlinks + Tiny Shim)
- **`rust-toolchain.toml`:** Pins `channel = "stable-x86_64-pc-windows-gnu"` so `cargo` uses the `gnu` toolchain directory (`crt2.o` / `self-contained` lookup works automatically from any command prompt).
- **`.cargo\bin\` (NTFS hardlinks to toolchain binaries + 1 compiled Rust shim):**
  - `dlltool.exe` -> hardlink to `llvm-ar.exe` (`67,044,952` B)
  - `rust-lld.exe` -> hardlink to `rust-lld.exe` (`218,487,717` B)
  - `libgcc_s_seh-1.dll` (`142,336` B) & `libwinpthread-1.dll` (`53,760` B) -> hardlinks to toolchain runtime DLLs
  - `gcc-ld\ld.lld.exe` -> hardlink to `gcc-ld\ld.lld.exe` (`879,104` B)
  - `ld_shim.rs` (`717` B) -> compiled with `rustc` into `gcc-ld\ld.exe` (`5,058,436` B), which strips `-fuse-ld=lld` and spawns sibling `ld.lld.exe` (`LLD 23.1.5`) with `argv[0]` intact.
- **`.cargo\config.toml`:**
  ```toml
  [build]
  target = "x86_64-pc-windows-gnu"

  [target.x86_64-pc-windows-gnu]
  rustflags = [
      "-C", "dlltool=C:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/.cargo/bin/dlltool.exe",
      "-C", "link-arg=-BC:/Users/VICTUS/.gemini/antigravity/scratch/fl-clean-daw/.cargo/bin/gcc-ld/",
  ]
  ```

---

## 3. Verified Workspace Architecture & Crate Versions

`Cargo.toml` defines `resolver = "2"` and a 5-crate workspace with shared dependencies and release profile (`opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`):

| Crate | Path | Purpose & Key Stub Symbols |
|---|---|---|
| `daw-core` | `crates/daw-core` | Pure-Rust domain model, FL-compatible `DEFAULT_PPQ = 96`, `ColorRgba::from_bbggrr`, `Project`, `Channel`, `Pattern`, `Note`, `Step`, `PlaylistClip`, `Track`, `MixerBus`, `UndoStack`, JSON round-trip, `write_interleaved_wav` (`hound`). |
| `daw-dsp` | `crates/daw-dsp` | Pure-Rust zero-alloc DSP traits & primitives: `Waveform`, `Oscillator`, `midi_to_hz`, `AudioEffect`, `SoftSaturator`, plus module stubs (`eq::ParametricEq`, `dynamics::Limiter`, `delay::StereoDelay`, `reverb::AlgorithmicReverb`). |
| `daw-audio` | `crates/daw-audio` | Real-time WASAPI (`cpal`) scaffold & lock-free `ringbuf` transport: `EngineCommand`, `MeterSnapshot`, `TransportClock`, `AudioEngineHandle`, `probe_default_output_device`, `render_offline_preview_wav`. |
| `daw-ui` | `crates/daw-ui` | Clean dark BandLab-inspired desktop UI shell (`eframe` / `egui` / `glow`): `theme` palette tokens, `StudioTab` (`StepSequencer`, `PianoRoll`, `MixerConsole`, `InstrumentAndFxRack`), `DawStudioApp`, `pick_project_file` (`rfd`). |
| `daw-app` | `crates/daw-app` | Native Windows GUI binary (`[[bin]] name = "fl-clean-daw"`, `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`), `default_native_options()`, launching `eframe::run_native`. |

### Verified `Cargo.lock` Dependency Versions (`131` unique target crates in `daw-app`)
Verified `0` C compiler invocations (`cc` crate is not part of the `x86_64-pc-windows-gnu` graph for `daw-app`) and `0` WebView/Electron/Chromium crates (`webview`, `electron`, `cef`, `chromium`, `webkit`, `tauri`, `wry`):

| Role | Crate (`Cargo.lock`) | Direct / Transitive |
|---|---|---|
| GUI framework | `eframe` `0.31.1`, `egui` `0.31.1` | Direct (`default-features = false, features = ["default_fonts", "glow"]`) |
| Windowing & OpenGL | `egui_glow` `0.31.1`, `egui-winit` `0.31.1`, `glow` `0.16.0`, `glutin` `0.32.3`, `winit` `0.30.13` | Transitive (`eframe`) |
| Native file dialogs | `rfd` `0.15.4` | Direct (`daw-ui`) |
| WASAPI audio I/O | `cpal` `0.15.3` (`windows` `0.54.0`, `dasp_sample` `0.11.0`) | Direct (`daw-audio`) |
| Lock-free SPSC queues | `ringbuf` `0.4.8` | Direct (`daw-audio`) |
| WAV export / decode | `hound` `3.5.1` | Direct (`daw-core`, `daw-audio`) |
| Serialization | `serde` `1.0.229`, `serde_json` `1.0.154` | Direct (`daw-core`, `daw-dsp`) |

---

## 4. Verification Results, Build Timings & Binary Proof

All checks below ran directly in `C:\Users\VICTUS\.gemini\antigravity\scratch\fl-clean-daw` using only `rust-toolchain.toml` + `.cargo\config.toml` (no extra environment variables):

### `cargo test --workspace`
- **Command:** `cargo test --workspace`
- **Result:** Exit `0` (**8 unit tests passed; 0 failed** across all 5 crates; doc-tests: 0 run, 0 failed)
- **Wall-clock time:** **`261.27s`** (`Finished 'test' profile in 4m 01s`)
- **Per-crate test execution:**
  - `daw-app`: `1 passed` (`native_options_configure_title_and_viewport`)
  - `daw-audio`: `2 passed` (`offline_handle_accepts_commands`, `transport_clock_advances_accurately`)
  - `daw-core`: `2 passed` (`bbggrr_conversion_works`, `project_roundtrip_json`)
  - `daw-dsp`: `2 passed` (`midi_a4_is_440_hz`, `oscillator_stays_bounded`)
  - `daw-ui`: `1 passed` (`studio_app_initializes_with_expected_defaults`)

### `cargo build --release`
- **Command:** `cargo build --release`
- **Result:** Exit `0`
- **Wall-clock time:** **`269.63s`** (`Finished 'release' profile [optimized] target(s) in 4m 29s`)
- **Output binary:** `C:\Users\VICTUS\.gemini\antigravity\scratch\fl-clean-daw\target\x86_64-pc-windows-gnu\release\fl-clean-daw.exe`
- **Exact binary size:** **`4,308,480` bytes** (`4.11 MiB`)
- **PE Header (`llvm-objdump -p`):**
  - `MajorLinkerVersion`: `14` / `MinorLinkerVersion`: `0` (LLD `23.1.5`)
  - `MajorSubsystemVersion`: `6` / `MinorSubsystemVersion`: `0`
  - `Subsystem`: `00000002 (Windows GUI)`

### PE Import Audit (`llvm-readobj --coff-imports fl-clean-daw.exe`)
Only standard Windows system DLLs are imported — confirming a completely standalone single-file binary with zero Electron, zero WebView2, zero `VCRUNTIME140.dll`, and zero runtime MinGW DLL dependencies (`libgcc`/`libwinpthread` are statically linked):

`advapi32.dll`, `api-ms-win-core-synch-l1-2-0.dll`, `bcryptprimitives.dll`, `dwmapi.dll`, `gdi32.dll`, `imm32.dll`, `KERNEL32.dll`, `msvcrt.dll`, `ntdll.dll`, `ole32.dll`, `oleaut32.dll`, `opengl32.dll`, `shell32.dll`, `shlwapi.dll`, `user32.dll`, `uxtheme.dll`
