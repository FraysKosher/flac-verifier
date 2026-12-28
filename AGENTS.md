# AGENTS.md

Orientation for coding agents working in this repository. `README.md` and
`CONTRIBUTING.md` are the authoritative documentation; this file is the short version of
what an agent gets wrong when it starts cold.

Chat language is the user's (Spanish is fine). Every text that lands in the repository -
code, comments, docstrings, docs, workflows, commit messages - is **English**.

## Project

FLAC VERIFIER (`v4.4.0`, `ENGINE_VERSION = "18.0"`): a pure-Rust forensic audio tool
(core engine + Tri-OS Tauri v2 desktop studio + multi-OS CLI + WebAssembly SIMD128 web
app) that decides whether a lossless audio file (FLAC, WAV/RF64, AIFF/AIFC, ALAC `.m4a`,
or WavPack `.wv`/`.wvc`) is genuine lossless or a lossy transcode / fake Hi-Res / fake
24-bit container.

The legacy Python `v3.0.2` codebase is archived untouched on the `v3-python-legacy` branch.

| Crate / Directory | Responsibility |
|---|---|
| `crates/flac-verifier-core` | Pure-Rust Engine `18.0` library (zero C/DSP deps, native 8/16/24/32-bit planar RFC 9639 FLAC, WAV/RF64, AIFF/AIFC, ALAC `.m4a` with AAC-in-`.m4a` detection, and pure-Rust WavPack `.wv`/`.wvc` with native MD5 streaming, runtime AVX2 / ARM64 NEON / WASM SIMD128 FFT/STFT/DCT4, filterbank/SBR/neural/Hi-Res/DSD detectors with `H02.1` Stage 0.1/0.2 V1 protection and `NH1.1` non-finite hardening, scoring, album coherence, LPT work-stealing parallel pool, `cache_rs` per-track cache, pure-Rust PDF 1.4 & Magma PNG generators) |
| `crates/flac-verifier-cli` | Multi-OS standalone CLI (`flac-verifier-rs`, ~2.7 MB) implementing the `motor_flac.py`-compatible NDJSON protocol (`--path`, `--analyze`, `--batch`, `--pdf`, `--png`, `--version`) |
| `crates/flac-verifier-wasm` | `wasm32-unknown-unknown` SIMD128 engine binding (~469 KB gzip) over in-memory byte slices for `web/` |
| `crates/flac-verifier-desktop` | Tri-OS Tauri v2 desktop studio (`ui_v3/` presentation, SQLite WAL `library_db.rs`, `.jpg`/`.webp` `covers.rs`, `scan_manager.rs`, `spectrogram_bridge.rs`, strict WinHTTP + SHA-256 `updater.rs`) |
| `fuzz/` | Cargo-fuzz targets covering bitstream, bits, FFT, Hi-Res, and diagnostic/PDF paths |
| `web/` | 100% static GitHub Pages frontend hosting `flac_verifier_wasm.wasm` (SIMD128), Web Workers, Canvas Magma spectrograms, and SEO metadata |
| `installer/` | Inno Setup 6 per-user Windows installer (`flac_verifier.iss`) packaging the single `FLAC_Verifier.exe` binary |

## Commands

```bash
cargo test --workspace --release                          # 266 native Rust tests on Windows / 265 on Unix (run first)
cargo test -p flac-verifier-core --features lab-telemetry --release # 215 core tests with opt-in telemetry
cargo clippy --workspace --all-targets -- -D warnings     # strict zero-warning lint gate
RUSTFLAGS="-C target-feature=+simd128" cargo check -p flac-verifier-wasm --target wasm32-unknown-unknown --release
RUSTFLAGS="-C target-feature=+simd128" cargo build -p flac-verifier-wasm --target wasm32-unknown-unknown --profile wasm-release
npm --prefix web test                                     # 61 Node & WASM integration tests (plus 1 optional corpus parity test)
```

Native Rust tests need no external audio files or `ffmpeg`; synthetic FLAC fixtures are
generated in memory or temporary directories. CI runs on `windows-latest`, `ubuntu-22.04`,
and `macos-latest`, plus a dedicated `wasm32` SIMD128 job.

## Invariants (tests fail if you break these)

1. **Analysis logic lives only in `crates/flac-verifier-core`.** Never reimplement a
   measurement, score, or threshold in `ui_v3/`, `web/`, or the desktop shell.
   `crates/flac-verifier-core/tests/architecture_and_hygiene.rs` catches it.
2. **Raise `ENGINE_VERSION`** (currently `"18.0"` in `crates/flac-verifier-core/src/lib.rs`)
   whenever any forensic calculation changes: it is what invalidates existing caches and
   triggers library re-verification prompts.
3. **Zero heavy external C/DSP dependencies.** `flac-verifier-core` must compile cleanly
   for native Tri-OS targets AND `wasm32-unknown-unknown`.
4. **Single bounded-memory streaming pass.** Materialising a whole track in RAM is a
   regression (`MAX_FLAC_FRAME_BYTES = 16 MiB` guards frame memory; Mega-Arena peak RSS
   is `1,991 MiB` on Debian 12 / `1,833 MiB` on Ubuntu 22.04 across 30 threads).
5. **Updater & asset contract alignment.** `updater::windows_installer_filename`
   (`FLAC_Verifier_Setup_<ver>-win64.exe`), `updater::windows_portable_filename`
   (`FLAC_Verifier_<ver>-win64-portable.zip`), `installer/flac_verifier.iss`, and
   `.github/workflows/release.yml` must match character-for-character, and `offline_mode = true`
   must short-circuit before any platform/network code on every OS.
6. Any change to scoring, thresholds, or spectral analysis needs a measurement (fixture,
   real corpus, before/after table) in the same change.

## Style & Language

- Match surrounding Rust idioms (`cargo clippy --workspace --all-targets -- -D warnings`
  must exit 0).
- **All code, identifiers, comments, docstrings, docs, and commit messages are English.**
  The only Spanish identifiers kept are the **public JSON NDJSON protocol keys** (`tipo`,
  `veredicto`, `archivo`, `coherencia_album`, `esp`, `bdi`, …); they are the public
  contract and must not be renamed. `architecture_and_hygiene.rs` enforces English-only
  production Rust sources.
- Honest wording over marketing: document limitations and clean-control trade-offs plainly.
- **Never use em dashes (U+2014)** in new prose, docs, release notes, GitHub comments, commit messages, UI copy, or chat drafts. Use normal hyphens (` - `), colons (`:`), parentheses, or separate sentences instead so writing stays natural, human, and direct.

## Git

- Conventional Commits in English, with scope when helpful:
  `feat(desktop): …`, `fix(updater): …`, `ci(release): …`, `docs: …`, `chore: …`.
- One topic per commit. Never commit `target/`, `dist/`, `build/`, `*.exe`, `*.db`,
  `portable.flag`, `_spectrograms/`, PDFs, or private audio.

## Local Backlog & Planning

- Future ideas, UX improvements, and follow-ups are tracked in `ROADMAP.local.md` at the
  repository root (gitignored, local-only), ordered from easiest to hardest.
- **Never implement items from `ROADMAP.local.md` unprompted.** Only read or edit it when
  the user asks to review, add, reprioritize, plan, or ship a roadmap item.
- When the user selects an item to work on, always present a concise surgical plan first
  and wait for explicit approval before changing code. Once implemented and shipped, mark
  the item `[x]` or remove it so the checklist stays up to date.

## Known state

- App version is **`4.4.0`**, `ENGINE_VERSION = "18.0"`, native Rust test suite is
  **266 tests** on Windows / **265 tests** on Unix (`cargo test --workspace --release`,
  plus **215 core tests** with `--features lab-telemetry`), and the Web test suite is
  **61 passing Node/WASM tests** (`55` core/WASM/scheduler/UI/i18n + `6` guide/SEO, plus
  `1` optional skipped corpus parity test via `npm --prefix web test`).
