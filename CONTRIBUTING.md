# Contributing to FLAC VERIFIER

Thanks for taking the time to look at this project. It is an open-source forensic audio
tool built for the international audiophile and archival community, so contributions are
welcome as long as they keep the two things the project cares about: **honest results**
and **documented limits**.

This guide covers what you need to build, test, lint, and package the v4 Rust
workspace, and what is expected of a change before it becomes a pull request.

---

## Language of the project

- Everything is in **English**: the Desktop UI, CLI help/output, PDF reports, engine
  messages, JSON protocol values, documentation (`README.md`, this file, `CHANGELOG.md`,
  `docs/`), workflows, and code comments/docstrings.
- Rust and JavaScript identifiers are **English**. The only Spanish names left are the
  **public JSON NDJSON protocol keys** (`tipo`, `archivo`, `veredicto`,
  `coherencia_album`, `esp`, `bdi`, …): they are the stable contract shared across the
  engine, CLI, Desktop UI, and Web app, and must not be renamed.
- `crates/flac-verifier-core/tests/architecture_and_hygiene.rs` enforces both the
  English-only Rust source rule and the UI separation rule.

---

## Requirements

- **Rust stable toolchain** (1.82+ recommended; CI uses `dtolnay/rust-toolchain@stable`)
  with `clippy` and the `wasm32-unknown-unknown` target for Web builds:

  ```bash
  rustup component add clippy
  rustup target add wasm32-unknown-unknown
  ```

- **Linux desktop builds only (Tauri v2 / WebKit2GTK 4.1):**

  ```bash
  sudo apt-get update && sudo apt-get install -y \
    libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev \
    libayatana-appindicator3-dev patchelf pkg-config
  ```

- **Windows installer builds (optional):** [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`ISCC.exe`).
- **Web unit/WASM tests (optional):** Node.js 20+ (`npm --prefix web test`).

No Python runtime, `ffmpeg`, or external C DSP libraries are required to build or test.

---

## Running tests & linters

```bash
# 1. Full native Rust test suite (276 tests on Windows / 275 on Unix)
cargo test --workspace --release

# 2. Strict Clippy across all workspace targets (must exit 0)
cargo clippy --workspace --all-targets -- -D warnings

# 3. Verify wasm32 SIMD128 compilation with zero warnings
RUSTFLAGS="-C target-feature=+simd128 -D warnings" \
  cargo check -p flac-verifier-wasm --target wasm32-unknown-unknown --release

# 4. Run Web Node & WASM integration tests (63 tests + 1 skipped optional corpus parity)
npm --prefix web test
```

All tests are deterministic and self-contained: synthetic 16-bit, 24-bit, and 32-bit
FLAC fixtures are synthesized at run time, so no audio files are committed.

---

## Workspace architecture

One rule keeps the architecture clean across Desktop, CLI, and Web:

> **All forensic analysis logic lives in `crates/flac-verifier-core`.** Presentation
> layers (`crates/flac-verifier-desktop/ui_v3/`, `web/`, and the desktop shell) must not
> reimplement measurements, thresholds, or verdicts.

| Crate / Folder | Responsibility |
|---|---|
| `crates/flac-verifier-core` | Pure-Rust Engine `18.0`: planar RFC 9639 8/16/24/32-bit FLAC, WAV/RF64, AIFF/AIFC, ALAC `.m4a` (with AAC-in-`.m4a` detection), and pure-Rust WavPack `.wv`/`.wvc` streaming, MD5/AccurateRip, clipping, DR, 24/32-bit algebraic lattice, runtime AVX2 / ARM64 NEON / WASM SIMD128 FFT/STFT/DCT4, filterbank/SBR/neural/Hi-Res/DSD detectors, numerical hardening, scoring, album coherence, work-stealing LPT parallel batching, `cache_rs`, pure-Rust PDF 1.4 & PNG spectrograms |
| `crates/flac-verifier-cli` | Thin Multi-OS CLI (`flac-verifier-rs`) implementing `--path` NDJSON streaming, `--analyze`, `--batch`, `--pdf`, `--png`, and `--version` |
| `crates/flac-verifier-wasm` | `cdylib` `wasm32-unknown-unknown` SIMD128 binding for in-browser analysis, album coherence, and spectrogram grids |
| `crates/flac-verifier-desktop` | Tri-OS Tauri v2 desktop app: SQLite WAL `library_db.rs`, `.jpg`/`.webp` `covers.rs`, `scan_manager.rs`, `spectrogram_bridge.rs`, WinHTTP + SHA-256 `updater.rs`, and `ui_v3/` frontend |
| `web/` | 100% static GitHub Pages frontend hosting `flac_verifier_wasm.wasm` + Web Workers + Magma Canvas spectrograms |
| `installer/` | Inno Setup 6 per-user Windows installer script (`flac_verifier.iss`) |

### Key invariants

- **`ENGINE_VERSION`** in `crates/flac-verifier-core/src/lib.rs` (currently `"18.0"`) must
  be bumped whenever any forensic formula, detector, or threshold changes.
- **`flac-verifier-core`** must remain `wasm32-unknown-unknown`-clean (OS/filesystem
  modules are gated with `#[cfg(not(target_arch = "wasm32"))]`) and free of C/DSP
  runtime dependencies.
- **Streaming bounded memory:** decoding and spectral accumulation run in a single pass
  with `MAX_FLAC_FRAME_BYTES = 16 MiB` frame guarding; never materialize a full PCM track
  in RAM.
- **Cross-platform updater safety:** `offline_mode = true` must be checked first on every
  OS; Windows installer/portable asset names in `updater.rs`, `installer/flac_verifier.iss`,
  and `.github/workflows/release.yml` must match exactly.

---

## Building release deliverables locally

```bash
# Desktop binary (target/release/flac-verifier-desktop[.exe])
cargo build --release -p flac-verifier-desktop

# Standalone CLI (target/release/flac-verifier-rs[.exe])
cargo build --release -p flac-verifier-cli

# Static Linux musl CLI (for Docker Debian/Alpine, NAS, Raspberry Pi)
RUSTFLAGS="-C target-feature=+crt-static" \
  cargo build --release --locked -p flac-verifier-cli --target x86_64-unknown-linux-musl
RUSTFLAGS="-C target-feature=+crt-static" \
  cargo build --release --locked -p flac-verifier-cli --target aarch64-unknown-linux-musl

# WebAssembly SIMD128 release binary (~469 KB gzip)
RUSTFLAGS="-C target-feature=+simd128" \
  cargo build -p flac-verifier-wasm --target wasm32-unknown-unknown --profile wasm-release
```

On Windows with Inno Setup 6 installed:

```powershell
New-Item -ItemType Directory -Force -Path dist\FLAC_Verifier | Out-Null
Copy-Item target\release\flac-verifier-desktop.exe dist\FLAC_Verifier\FLAC_Verifier.exe -Force
ISCC.exe /DMyAppVersion=4.4.1 installer\flac_verifier.iss
```

---

## What to check before opening a PR

1. `cargo test --workspace --release` passes with 0 warnings (update the test count in
   `README.md` and `AGENTS.md` if you add tests).
2. `cargo clippy --workspace --all-targets -- -D warnings` exits 0.
3. `RUSTFLAGS="-C target-feature=+simd128 -D warnings" cargo check -p flac-verifier-wasm --target wasm32-unknown-unknown --release` exits 0.
4. `npm --prefix web test` passes if you touched `web/` or `flac-verifier-wasm`.
5. If you changed any scoring, threshold, or spectral detector: `ENGINE_VERSION` is bumped
   and justified with before/after measurements on real or synthetic corpora.
6. Documentation (`README.md`, `CHANGELOG.md`, `docs/`) is updated in English in the same
   PR, and no build artifacts (`target/`, `dist/`, `*.exe`, `*.db`) or private audio files
   are committed.
