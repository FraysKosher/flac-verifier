<p align="center">
  <img src="Logo/logo_flac_verifier.png" alt="FLAC VERIFIER" width="120">
</p>

# FLAC VERIFIER

[![CI](https://github.com/FraysKosher/flac-verifier/actions/workflows/ci.yml/badge.svg)](https://github.com/FraysKosher/flac-verifier/actions/workflows/ci.yml)
[![Version: 4.1.4](https://img.shields.io/badge/version-4.1.4-blue)](CHANGELOG.md)
[![Engine: 17.6 Rust](https://img.shields.io/badge/engine-17.6_pure_Rust-orange)](docs/REFERENCE.md)
[![License: AGPL v3+](https://img.shields.io/badge/license-AGPL_v3%2B-blue)](LICENSE)
[![Tests: 111 Rust + 25 Web](https://img.shields.io/badge/tests-111_Rust_%2B_25_Web-brightgreen)](#tests--building)

**FLAC VERIFIER v4.1.4** is a free, open-source **fake FLAC detector** and lossless
audio verifier rewritten in **pure Rust** (**Engine 17.6**, zero external DSP/C
dependencies, native **RFC 9639 32-bit FLAC** decoding without `ffmpeg`, runtime
**AVX2 + FMA** acceleration). It ships as a **Tri-OS Tauri v2 Desktop Studio**
(Windows, macOS Universal, Linux — ~14 MB single executable vs ~32.5 MB in v3),
a **~2 MB Multi-OS CLI**, and a **~301 KB gzip WebAssembly SIMD128 [browser web app](https://frayskosher.github.io/flac-verifier/)**
(down from ~33 MB Pyodide).

It verifies whether a FLAC file is **genuinely lossless** or a fake: a lossy
transcode (MP3 128–320 kbps fullband, AAC, Vorbis, Opus, WMA, AC-3, Musepack,
HE-AAC SBR), an AI/neural bandwidth-extended file, or an inflated
bit-depth/sample-rate container (16-in-24/32 zero-padding, dithered/gain-scaled
16-in-24, or 44.1/48 kHz upscaled to 96/192 kHz).

<p align="center">
  <img src="docs/screenshots/library_albums.png" alt="FLAC Verifier persistent desktop library" width="900">
</p>

---

## What's new in v4.0.0

- **Pure-Rust Engine 17.3 (zero external C/DSP dependencies):** 1:1 forensic parity
  with Python Engine 17.3 (**340/340** exact validation verdicts; **99.92%–100.00%**
  track-by-track parity across 11,508 real FLACs), native **8/16/24/32-bit RFC 9639
  FLAC** decoding without `ffmpeg`, runtime **AVX2 + FMA** acceleration, and bounded
  single-pass streaming memory (`3.09 GB` peak RSS at 30 threads, `0` OOMs).
- **2.37×–4.66× faster than v3 Python (5.78× faster than FLAC Detective):**
  **19.73 min** on the 11,508-file Mega-Arena vs **46.81 min** Python and
  **114.07 min** FLAC Detective; **24.26 s** vs **113.01 s** (**4.66×**) on the
  local 340-track benchmark.
- **Tri-OS Tauri v2 Desktop Studio (~14 MB single binary):** eliminates PyInstaller
  (`~32.5 MB`), Python runtime, and `flac_motor.exe`, while adding pure-Rust
  **PDF 1.4** archival reports and **Magma PNG** spectrogram generation.
- **WebAssembly SIMD128 Web App (~301 KB gzip):** loads in milliseconds directly
  from GitHub Pages with native 16/24/32-bit FLAC decoding, album coherence, and
  Canvas spectrograms — over **100× smaller** than v3's ~33 MB Pyodide download.
- **Zero-rescan v3.0.x upgrade:** existing SQLite `library.db` databases open
  immediately with **0 rescans** (see [Migrating from v3.0.x](#migrating-from-v30x)).

---

## What it checks

- **Bit-exact integrity (`STREAMINFO MD5` & offline AccurateRip v1/v2 CRCs):**
  decodes the PCM stream in a single bounded-memory pass (native 8/16/24/32-bit
  integer RFC 9639 FLAC with a `16 MiB` frame guard), verifies `STREAMINFO MD5`
  outside the scoring model (mismatch is reported immediately as corruption),
  extracts FLAC `vendor` metadata, and computes offline Red Book (`16/44.1/2ch`)
  AccurateRip v1/v2 CRCs.
- **24-bit & 32-bit algebraic lattice & micro-dither audit:** inspects low bits
  across the whole track (`es_padded_16_en_24`, `es_16bit_dither_en_24`,
  `es_24bit_escalado_en_peine`, DoP markers) and quiet-block spectral floors
  (`noise_shaped_16_in_24`) to catch 16-bit audio hidden in 24/32-bit containers
  — even with $\pm 1\dots 3\text{ LSB}_{24}$ boundary dither or noise-shaped
  16-bit dither — while sparing genuine `24/44.1` and `24/48` warm studio masters.
- **Psychoacoustic, spectral & lapped-transform forensics:** detects hard codec
  cut-offs, **orthogonal lapped transform & subband quantization lattices**
  (`MDCT-1024` Vorbis & MPEG-4 AAC `KBD` $\alpha=4$, `MDCT-2048` WMAv2,
  `PQMF-576` MP3 320/V0 even with `--lowpass -1`, `MDCT-512` `KBD` $\alpha=5$
  AC-3/E-AC-3, split-half `PQMF-32` Musepack SV7/SV8, `CELT-960` Opus with
  unclipped-block fallback, fractional-sample TDAC refinement, sub-splice
  `3.5–14.8 kHz` `MDCT-1024`, and `88.2–192 kHz` Hi-Res decimation bridge),
  **neural super-resolution & AI bandwidth-extension forensics** (vocoder comb +
  phase coherence, commensurate `1,200 Hz` EnCodec 48 kHz stride comb, and 2D
  Gram spectral-folding BWE), **seamless QMF SBR** (HE-AAC v1/v2 across 44.1–192
  kHz), upper-band 20 kHz modulation, `sfb21` MDCT islands, Mid/Side collapse,
  inter-channel `MSC`/`IPD` stereo phase coupling, harmonic exciters, and Gibbs
  reconstruction clipping.
- **Multi-family corroboration & spectral stationarity guard:** condemning a file
  as `PROBABLE UPSCALE` requires either `>= 2` independent evidence families or a
  deterministic structural proof (filterbank lattice, spectral cut-off, or
  bit-depth padding/comb), while `es_estacionario` protects sustained synth drones.
- **Hi-Res, DSD & vintage/analogue authenticity:** distinguishes genuine 96/192
  kHz analogue roll-offs, SACD/DSD noise-shaping ramps (`direct_24_40k`,
  `scarlet_30k`, `dsd128_40_80k`), and 1950s–1970s archival tape/vinyl/cassette
  masters from 22.05/24.0 kHz brickwall upscales and aliasing mirrors.
- **Album-level coherence & archival PDF reports:** evaluates master consistency
  across the folder, sorts tracks in natural numeric order, and writes pure-Rust
  per-album PDF 1.4 reports with embedded full-track Magma spectrograms.

---

## Installation & Platform Support

| Platform | Deliverables | Status & Auto-Updater |
|---|---|---|
| **Windows x64** | `FLAC_Verifier_Setup_4.0.0-win64.exe` (~14 MB, per-user Inno Setup 6), `FLAC_Verifier_4.0.0-win64-portable.zip`, `flac-verifier-cli-4.0.0-x86_64-pc-windows-msvc.zip` | **Primary tested platform.** Built-in 1-click **automatic WinHTTP + SHA-256 updates** against `latest.json` (with *Offline mode* toggle). |
| **macOS Universal** (Apple Silicon + Intel) | `FLAC_Verifier_4.0.0-macos-universal.dmg`, `flac-verifier-cli-4.0.0-{aarch64,x86_64}-apple-darwin.tar.gz` | **CI-built, unsigned, community-tested.** Manual updates via GitHub Releases (no automatic Windows updater). |
| **Linux (`x86_64` & `aarch64`)** | `FLAC_Verifier_4.0.0-x86_64-linux.AppImage`, `FLAC_Verifier_4.0.0-x86_64-linux.deb`, `flac-verifier-cli-4.0.0-x86_64-unknown-linux-gnu.tar.gz`, static `flac-verifier-cli-<ver>-{x86_64,aarch64}-unknown-linux-musl.tar.gz` | **CI-built, unsigned, community-tested.** Desktop is `x86_64`; static `musl` CLIs run on `x86_64` and `aarch64` (Docker Debian/Alpine, NAS, Raspberry Pi). Manual updates via GitHub Releases. |
| **Web (Browser)** | [frayskosher.github.io/flac-verifier/](https://frayskosher.github.io/flac-verifier/) (`FLAC_Verifier_4.0.0-web-wasm.tar.gz`) | **100% local Rust/WASM SIMD128** (~301 KB gzip, zero uploads). Modern Chrome, Edge, Firefox, or Safari with SIMD128. |

### Windows (Installer or Portable ZIP)

- **Installer (recommended — no admin rights required):** download
  `FLAC_Verifier_Setup_4.0.0-win64.exe` from [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases/latest).
  It installs into `%LOCALAPPDATA%\Programs\FLAC Verifier`, cleans up obsolete
  v3.0.x PyInstaller runtime files automatically on upgrade, preserves
  `%APPDATA%\FLAC Verifier\library.db`, and supports **1-click SHA-256 verified
  updates** via native WinHTTP (with an *Offline mode* toggle in Settings).
- **Portable ZIP:** download `FLAC_Verifier_4.0.0-win64-portable.zip`, extract,
  and run `FLAC_Verifier.exe`. The archive includes `portable.flag`, storing
  `library.db`, cached covers, and settings in `./data/`.

> **Note on Windows SmartScreen:** FLAC VERIFIER is an independent free
> open-source project without a paid commercial Authenticode certificate. Fresh
> unsigned releases may prompt Windows SmartScreen until reputation builds. Every
> official release binary is built transparently in GitHub Actions
> ([`.github/workflows/release.yml`](.github/workflows/release.yml)) alongside a
> unified `SHA256SUMS.txt`.

### macOS Universal (CI-built, unsigned, community-tested)

1. Download `FLAC_Verifier_4.0.0-macos-universal.dmg` from [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases/latest)
   and drag **FLAC Verifier.app** into `/Applications`.
2. Because macOS builds are **unsigned (no Apple Developer notarization)**,
   Gatekeeper will quarantine the app on first launch. Clear the quarantine
   attribute once in Terminal before opening:

   ```bash
   xattr -cr "/Applications/FLAC Verifier.app"
   ```

3. Updates on macOS are checked manually via [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases);
   automatic in-place updating is Windows-only.

### Linux (CI-built, unsigned, community-tested)

- **Desktop AppImage (`x86_64`):** `chmod +x FLAC_Verifier_<ver>-x86_64-linux.AppImage && ./FLAC_Verifier_<ver>-x86_64-linux.AppImage`
- **Desktop Debian / Ubuntu (`.deb`, `x86_64`):** `sudo apt install ./FLAC_Verifier_<ver>-x86_64-linux.deb`
- **Standalone CLI (`x86_64` glibc):** `flac-verifier-cli-<ver>-x86_64-unknown-linux-gnu.tar.gz`
- **Static portable CLI (`x86_64` & `aarch64` `musl` — ideal for Docker Debian/Alpine, NAS, and Raspberry Pi):**
  download `flac-verifier-cli-<ver>-x86_64-unknown-linux-musl.tar.gz` (Intel/AMD 64-bit) or
  `flac-verifier-cli-<ver>-aarch64-unknown-linux-musl.tar.gz` (ARM64 / Raspberry Pi / ARM NAS)
  from [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases/latest).
  Both archives contain a fully statically linked, zero-dependency `flac-verifier-rs` binary and `LICENSE`:

  ```bash
  # Example (Docker Debian/Alpine, NAS, or Raspberry Pi)
  tar -xzf flac-verifier-cli-<ver>-x86_64-unknown-linux-musl.tar.gz
  ./flac-verifier-rs --version
  ```

- Updates on Linux are manual via [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases).

### Verifying Downloads (`SHA256SUMS.txt`)

Every release publishes a single unified `SHA256SUMS.txt`:

```powershell
# Windows (PowerShell)
Get-FileHash .\FLAC_Verifier_Setup_4.0.0-win64.exe -Algorithm SHA256
Get-FileHash .\FLAC_Verifier_4.0.0-win64-portable.zip -Algorithm SHA256
```

```bash
# macOS / Linux
shasum -a 256 -c SHA256SUMS.txt --ignore-missing   # macOS
sha256sum -c SHA256SUMS.txt --ignore-missing       # Linux
```

### Web version (Rust/WASM SIMD128)

Open [frayskosher.github.io/flac-verifier/](https://frayskosher.github.io/flac-verifier/)
and drop a FLAC folder or track. Everything runs 100% locally in Web Workers via
**Rust/WASM SIMD128** (~301 KB gzip vs ~33 MB Pyodide in v3), with native
16/24/32-bit RFC 9639 decoding, album coherence, and Magma Canvas spectrograms.
Nothing is uploaded.

<p align="center">
  <img src="docs/screenshots/web_wasm.png" alt="FLAC Verifier v4.0.0 local browser WebAssembly SIMD128 app" width="900">
</p>

---

## Migrating from v3.0.x

Upgrading from Python **v3.0.x** to Rust **v4.0.0** is non-destructive and
requires **zero re-scanning**:

- **`library.db` (0 rescans):** v4.0.0 reads and writes the exact same SQLite
  WAL schema and normalized path keys in `%APPDATA%\FLAC Verifier\library.db`
  (or `./data/library.db` in portable mode). All previously indexed albums,
  tracks, review notes, and `Engine 17.3` verdicts load immediately.
- **Isolated per-track cache (`cache_rs`):** v4.0.0 stores engine track caches in
  an isolated `cache_rs` directory so Rust and legacy Python caches never collide.
- **Backwards-compatible album cover cache:** v4.0.0 encodes newly extracted
  `320×320` covers as `.jpg` while reading existing v3 `.webp` thumbnails
  transparently without re-extraction.
- **Windows installer cleanup:** running `FLAC_Verifier_Setup_4.0.0-win64.exe`
  over v3.0.x automatically removes obsolete PyInstaller files (`_internal/`,
  `flac_motor.exe`, `FLAC_Verifier.exe.config`) while leaving your `%APPDATA%`
  library untouched.
- **Legacy Python branch:** the final Python `v3.0.2` codebase remains archived
  intact on the **`v3-python-legacy`** branch.

---

## Usage

### Desktop Studio

Add one or more **Library Folders** (`+ Add Library Folder…`) to recursively
index multi-album collections into SQLite WAL with offline cover extraction,
incremental rescanning, global forensic filters (`Lossy Transcodes`,
`Hi-Res Upscaled`, `Fake 24-bit`, `AI / Neural`, `Corrupt MD5`,
`Reviewed / Ignored`), `Ctrl+K` Command Palette, keyboard navigation (`↑` / `↓`),
CSV/JSON export, and automatic re-verification prompts whenever `ENGINE_VERSION`
advances.

Click any track to open the **Forensic Inspector** with an interactive `720×320`
Magma Canvas spectrogram (`Full` / `Upper` zoom, live `kHz · dBFS · mm:ss`
crosshair, toggleable forensic markers), expandable to a full Spek-style
**Lightbox**, plus `Mark reviewed` audit notes:

<p align="center">
  <img src="docs/screenshots/album_inspector.png" alt="FLAC Verifier album detail and interactive Canvas spectrogram" width="900">
</p>

<p align="center">
  <img src="docs/screenshots/spectrogram_lightbox.png" alt="FLAC Verifier expanded Spek-style spectrogram Lightbox with forensic markers" width="900">
</p>

<p align="center">
  <img src="docs/screenshots/tracks_light.png" alt="FLAC Verifier light theme tracks view and forensic inspector" width="900">
</p>

Use **Quick Drop** for one-off audits of a `.flac` file, single album, or
multi-album tree without indexing it (or promote finished results with *Add to
Library*). Pure-Rust per-album PDF reports (`<Album>_flac_verifier_report.pdf`)
can be generated directly from Quick Drop, Album Detail, or the Inspector:

<p align="center">
  <img src="docs/screenshots/quick_drop.png" alt="FLAC Verifier Quick Drop with PDF destination controls" width="900">
</p>

<p align="center">
  <img src="docs/screenshots/pdf_report.png" alt="FLAC Verifier generated PDF verification report" width="900">
</p>

### Standalone CLI (`flac-verifier-rs`)

Prebuilt CLI archives are published on [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases/latest) for Windows (`x86_64`), macOS (`aarch64` & `x86_64`), and Linux (`x86_64-unknown-linux-gnu` plus fully static `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` binaries suited for Docker Debian/Alpine containers, NAS boxes, and Raspberry Pi).

```bash
# Non-interactive NDJSON streaming engine (compatible with motor_flac.py protocol)
flac-verifier-rs --path "/Music/Album" --pdf
flac-verifier-rs --path "/Music/Album" --pdf --output-dir "/Reports"
flac-verifier-rs --path "track.flac" --png --no-cache
flac-verifier-rs --version
```

| Option | Values | Description |
|---|---|---|
| `--path` | path | `.flac` file or album folder |
| `--mode` | `full` \| `center` \| `seconds` | Analysis window mode (default `full`) |
| `--seconds` | number | Window duration when `--mode seconds` |
| `--workers` | integer | Parallel threads (`0` = auto, `1` = sequential) |
| `--png` | — | Save Magma PNG spectrograms in OS cache (`FLAC_VERIFIER_CACHE_DIR` override) |
| `--pdf` | — | Generate pure-Rust per-album PDF 1.4 report (omits local drive path by default) |
| `--include-drive-path` | — | Include full local drive/root path on the PDF cover page |
| `--hide-folder-names` | — | Omit folder names from the PDF cover and footer (shows album tag or filename only) |
| `--output-dir` | path | Destination folder for generated PDF reports |
| `--no-cache` | — | Bypass reading and writing the `cache_rs` per-track cache |
| `--version` | — | Print `flac-verifier-rs 4.1.4 (engine 17.6)` |

---

## Verdicts at a glance

| Verdict | Score | Meaning |
|---|---|---|
| `GENUINE LOSSLESS` | ≥ 80 % | Positive spectral and bit-depth evidence with no transcoding or upscale signatures |
| `PROBABLY LOSSLESS` | 60 – 79 % | Clean signal with a conservative or acoustic ceiling, or validated by album coherence |
| `SUSPICIOUS` | 40 – 59 % | Ambiguous high-frequency roll-off or capped by a blocking forensic anomaly |
| `PROBABLE UPSCALE` | < 40 % | Confirmed lossy transcode, Nyquist brickwall upscale, or padded/dithered 16-in-24 container |
| `indeterminate` | — | Unreadable, corrupt, digital silence, or `STREAMINFO MD5` mismatch (never given a fake score) |

For full scoring weights, detector definitions, and the NDJSON event schema, see
[`docs/REFERENCE.md`](docs/REFERENCE.md).

---

## Benchmarks & Mega-Arena Evaluation (11,508 real FLACs)

All three engines — **FLAC VERIFIER v4.0.0 Rust (`Engine 17.3`)**, **FLAC
VERIFIER v3.0.2 Python (`Engine 17.3`)**, and **FLAC Detective 2.6.1 (`--deep` +
PyTorch CNN)** — were benchmarked on identical frozen splits on Google Cloud
`n2-highcpu-32` (32 vCPUs, 32 GB RAM, Linux x86_64):

### Speed & Peak Memory (`n = 11,508` FLACs on `n2-highcpu-32`)

| Round | Files | FV Rust `17.3` | FV Python `17.3` | FLAC Detective `2.6.1 (+ML)` | Speedup vs Py | Speedup vs FD | Rust Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| **Round 1A (Neural AI, 24w)** | 1,250 | **75.0 s** | 142.6 s | 240.7 s | **1.90×** | **3.21×** | 1,013 MB |
| **Round 1B (Academic Clean, 24w)** | 290 | **45.9 s** | 68.9 s | 195.2 s | **1.50×** | **4.26×** | 1,783 MB |
| **Round 2 (46 CDs × 16, 30w)** | 9,968 | **17.72 min** | 43.29 min | 106.81 min | **2.44×** | **6.03×** | 3,089 MB |
| **TOTAL (R1A + R1B + R2)** | **11,508** | **19.73 min** | **46.81 min** | **114.07 min** | **2.37×** | **5.78×** | **3.09 GB (0 OOM)** |

*(FLAC Detective experienced OOM at 24 workers on 32 GB RAM and had to be throttled
to 16w / 12w; FV Rust peaked at **3.09 GB** across 30 threads with **0 OOMs**.
Locally on the 340-track validation suite, FV Rust finishes in **24.26 s** vs
**113.01 s** Python — a **4.66×** speedup with **340/340** exact verdict parity.)*

### Forensic Accuracy (`n = 11,508` FLACs — full transparent breakdown)

| Benchmark slice | `n` | FV Rust `17.3` | FV Python `17.3` | FLAC Detective `2.6.1 (+ML)` |
|---|---:|---:|---:|---:|
| **Round 1A: Blind AI / neural attacks** *(DAC, EnCodec, FlashSR, BigVGAN2, NovaSR, Vocos)* | 1,000 | **978 (97.80%)** | 977 (97.70%) | 607 (60.70%) |
| **Round 1A: Clean 20 s controls** *(`clean_20s`, `clean_soxr_48k` — specificity)* | 250 | 237 (94.80%) | 237 (94.80%) | **244 (97.60%)** |
| **Round 1B: Full-length academic clean** *(`MAESTRO v3` + `MUSDB18-HQ` — specificity)* | 290 | 285 (98.28%) | 285 (98.28%) | **288 (99.31%)** |
| **Round 2: `01_ORIGINAL` (46 physical CDs — specificity)** | 623 | **619 (99.36%)** | 618 (99.20%) | 617 (99.04%) |
| **Round 2: All fakes (`02–18`, 15 attack scenarios)** | 9,345 | **9,323 (99.76%)** | 9,324 (99.78%) | 7,270 (77.80%) |
| ↳ `15_FALSO_24B_CEROS` *(zero-padded 16-in-24)* | 623 | **623 (100.00%)** | **623 (100.00%)** | **623 (100.00%)** |
| ↳ `16_FALSO_24B_PEINE` *(gain-scaled 16-in-24 comb)* | 623 | **623 (100.00%)** | **623 (100.00%)** | 3 (0.48%) |
| ↳ `17_FALSO_24B_DITHER` *(micro-dithered 16-in-24)* | 623 | **623 (100.00%)** | **623 (100.00%)** | 2 (0.32%) |
| ↳ `18_UPSCALE_96K_24B` *(44.1 → 96 kHz upscale)* | 623 | **623 (100.00%)** | **623 (100.00%)** | 439 (70.47%) |

*Transparency note:* on short 20-second `clean_soxr_48k` clips (`Round 1A` clean)
and full-length `MUSDB18-HQ` mixes (`Round 1B`), FLAC Detective's more
conservative thresholds achieve higher specificity (`97.60%` vs `94.80%` and
`99.31%` vs `98.28%`), while FLAC VERIFIER leads on real CD originals
(`99.36%` vs `99.04%`), blind AI attacks (`+37.10 pp`), fullband transcodes,
24-bit fake containers, and 96 kHz upscales. See [`docs/COMPARISON.md`](docs/COMPARISON.md)
for the complete per-variant tables.

---

## Project structure

```text
FLAC VERIFIER/
├── Cargo.toml                           Cargo workspace (v4.1.4, AGPL-3.0-or-later)
├── Cargo.lock                           Locked dependency graph
├── crates/
│   ├── flac-verifier-core/              Pure-Rust Engine 17.6 (DSP, RFC 9639 FLAC, MD5, lattice, SBR, AI, PDF, PNG, batch, cache_rs)
│   ├── flac-verifier-cli/               Multi-OS standalone CLI (`flac-verifier-rs`, NDJSON protocol)
│   ├── flac-verifier-wasm/              WebAssembly SIMD128 binding for browser workers
│   └── flac-verifier-desktop/           Tri-OS Tauri v2 desktop studio (`library_db`, `covers`, `scan_manager`, `spectrogram_bridge`, `updater`, `ui_v3/`, `icons/`)
├── web/                                 100% static GitHub Pages Rust/WASM SIMD128 app & Node tests
├── installer/                           Inno Setup 6 per-user Windows installer (`flac_verifier.iss`)
├── Logo/                                Master visual identity assets
└── docs/                                Technical reference, comparison, design system, validation & screenshots
```

---

## Tests & building

```bash
# Run all 111 native Rust unit & integration tests (zero external audio required)
cargo test --workspace --release

# Run strict Clippy across every workspace crate and target
cargo clippy --workspace --all-targets -- -D warnings

# Build SIMD128 WebAssembly module and run all 25 Web Node/WASM tests
RUSTFLAGS="-C target-feature=+simd128" \
  cargo build -p flac-verifier-wasm --target wasm32-unknown-unknown --profile wasm-release
npm --prefix web test

# Build release Desktop and CLI binaries
cargo build --release -p flac-verifier-desktop
cargo build --release -p flac-verifier-cli
```

| Test suite | Count | Coverage |
|---|---:|---|
| `flac-verifier-core` unit & integration tests | 76 | RFC 9639 8/16/24/32-bit FLAC streaming & `16 MiB` frame guard, MD5 & AccurateRip CRCs, 24/32-bit algebraic lattice & DoP, FFT/STFT AVX2 parity, filterbank/SBR/neural/Hi-Res/DSD detectors, multi-block `spectral_folding_bwe` guards, scoring, forensic evidence coherence & tag-aware album coherence, `cache_rs` invalidation, LPT batching, pure-Rust PNG & PDF 1.4 privacy/generation, English-only & UI-separation hygiene |
| `flac-verifier-desktop` unit & integration tests | 31 (Win) / 30 (Unix) | SQLite WAL schema v1→v2 zero-loss migration & flat multi-album folder splitting, multi-disc sorting, full-library search, Quick Drop history remove/clear, CSV/JSON path privacy exports, Windows/POSIX path normalization & Unicode/UNC safety, `.jpg`/`.webp` cover cache & orphan pruning, `ScanManager` Library/Quick Drop/standalone Rescan orchestration, `720×320` `.specz` spectrogram bridge, WinHTTP URL allowlist / SSRF / SemVer / `offline_mode` / mandatory SHA-256 updater & real Windows PowerShell launcher security |
| `flac-verifier-cli` unit tests | 4 | CLI argument parsing, strict `--mode` validation, and PDF privacy flags |
| `web/tests/*.test.js` (Node + live SIMD128 WASM) | 25 | Folder/file intake, presentation display formatters, album-aware worker scheduler & crash/timeout recovery, live SIMD128 WASM verification on 16-bit, 24/96, and 32-bit RFC 9639 FLACs, album coherence, and spectrogram grid generation |

---

## How FLAC VERIFIER compares

| Tool | License & cost | Fullband 320k MP3 / AAC / Opus / WMA | AI / neural upscales | Fake 24-bit (dither / gain-comb) | Hi-Res / DSD & album coherence | Desktop, CLI & Browser |
|---|---|---|---|---|---|---|
| **FLAC VERIFIER (`v4.0.0`)** | Open-source (`AGPLv3+`), free | **Yes** (`PQMF-576`, `MDCT-1024/2048/512`, `CELT-960`, `PQMF-32`, `SBR`) | **Yes** (`97.80%` blind holdout) | **Yes** (`100%` zero-pad, comb, micro-dither, noise-shaped) | **Yes** (analogue/DSD + album coherence + MD5/AccurateRip) | **Yes** (Tri-OS Tauri v2 ~14 MB, ~2 MB CLI, ~301 KB gzip WASM) |
| **Spek** | Open-source (`GPLv3`), free | Manual visual reading only | Manual only | No | Manual only | Single-track viewer |
| **Fakin' The Funk** | Closed-source, paid | Cutoff + heuristic checks | No | Basic | Limited | Desktop batch |
| **Lossless Audio Checker (LAC)** | Closed-source, free | Cutoff / legacy heuristics | No | Basic | No | Desktop / CLI |
| **auCDtect / Task Manager** | Closed-source, free | CD `16/44.1` only (legacy) | No | No (`16/44.1` only) | No | Desktop batch |
| **FLAC Detective** | Open-source (`MIT`), free | Cutoff + ML CNN (see [`docs/COMPARISON.md`](docs/COMPARISON.md)) | Partial (`60.70%`) | Zero-pad only | Partial | Python CLI / optional GUI |

---

## Documentation

- **[`docs/REFERENCE.md`](docs/REFERENCE.md)** — Full NDJSON protocol contract, scoring weights, known physical limits, `cache_rs` architecture, and Tri-OS packaging internals.
- **[`CHANGELOG.md`](CHANGELOG.md)** — Release history (`current: 4.1.4`).
- **[`docs/VALIDATION.md`](docs/VALIDATION.md)** — 340-track real-encoder & adversarial benchmark report (41 families) with Wilson 95 % confidence intervals and SHA-256 manifest digest.
- **[`docs/COMPARISON.md`](docs/COMPARISON.md)** — Side-by-side architectural and 11,508-file 3-way Mega-Arena comparison with [FLAC Detective](https://github.com/Guillain-RDCDE/FLAC_Detective).
- **[`docs/DESIGN.md`](docs/DESIGN.md)** — UI/PDF design system and accessibility tokens.
- **[`CONTRIBUTING.md`](CONTRIBUTING.md)** — Rust workspace workflow, invariants, and PR checklist.
- **[`SECURITY.md`](SECURITY.md)** — Threat model, WinHTTP/IPC hardening, and `SHA256SUMS.txt` verification.
- **[`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md)** — Community standards and reporting guidelines.
- **[`ACCESSIBILITY.md`](ACCESSIBILITY.md)** — Accessibility support, verified contrast, and known GUI limitations.

### Reporting Verdicts & Support

- **Public verdict reports:** Use **Copy Diagnostic JSON**, **Save Album Diagnostic JSON**, or **Report Verdict Issue...** inside the Desktop or Web app to open the pre-filled [GitHub Verdict Report form](https://github.com/FraysKosher/flac-verifier/issues/new?template=verdict-report.yml). Exported diagnostic JSON strips all local drive paths and never includes audio data.
- **Private reports (no GitHub account or security issues):** Email your sanitized diagnostic JSON or security details directly to `flac-verifier@pm.me` (see [`SECURITY.md`](SECURITY.md)).

---

## Community & Acknowledgments

<p align="center">
  <img src="docs/screenshots/community_banner.png" alt="FLAC Verifier Community & Acknowledgments — Magma Spectrogram Banner" width="900">
</p>

| Contributor | Contribution | Impact |
|---|---|---|
| [`u/dtallee`](https://www.reddit.com/user/dtallee/) (Reddit) | Real-world forensic stress testing (hybrid WavPack, 24/96 Hi-Res releases) and UX feedback | Refined the 22.05 kHz Hi-Res boundary & upsample wording (`v3.0.0`), made Quick Drop the default startup view, and added post-scan PDF export (`v3.0.1`) |
| [`@melo-foundation`](https://github.com/melo-foundation) (GitHub) | 32-bit WebAssembly `reduceat` compatibility report ([#18](https://github.com/FraysKosher/flac-verifier/issues/18)) | Fixed 32-bit WASM index casting in `v3.0.2` |
| [`u/Thomas_the_chemist`](https://www.reddit.com/user/Thomas_the_chemist/) & [`u/cizzop`](https://www.reddit.com/user/cizzop/) (Reddit) | Exact panic stack traces on full-library scans | Uncovered and fixed the UTF-8 byte-boundary slicing panic on Unicode paths in `v4.0.2` |
| [`@Barough`](https://github.com/Barough) (GitHub) | Report privacy ([#24](https://github.com/FraysKosher/flac-verifier/issues/24)) and Quick Drop history management ([#28](https://github.com/FraysKosher/flac-verifier/issues/28)) requests | Added privacy-first Drive Path and Folder Name toggles (`v4.1.0`) and per-item remove + `Clear all` controls for Quick Drop's Recently Checked list (`v4.1.2`) |
| [`@svs0z`](https://github.com/svs0z) (GitHub) | Flat multi-album folder audit & 5 desktop UX/DB findings ([#25](https://github.com/FraysKosher/flac-verifier/issues/25)) | Added tag-aware `apply_album_coherence`, SQLite schema v2 flat-folder splitting, modal format aggregation, multi-disc sorting/headers, track artist display, full-library `Ctrl+K`, standalone `Rescan`, and AccurateRip wording in `v4.1.0` |
| [`@EndzE`](https://github.com/EndzE) (GitHub) | Real-world CD rip + Deezer FLAC edge-case report on *Daughter – The Wild Youth EP* ([#26](https://github.com/FraysKosher/flac-verifier/issues/26)) | Added multi-block persistence and sub-ceiling acoustic studio-effect guards for `spectral_folding_bwe` in Engine `17.4` (`v4.1.0`) |

---

<!-- BENCHMARK:START -->
## Validation benchmark (real `ffmpeg` codecs + adversarial DSP, n = 340)

Engine `17.3` (fixed seed `2026`, **340/340 exact Rust vs Python parity**, **24.26 s** Rust vs **113.01 s** Python = **4.66×** speedup):
- **140 authentic controls** across 14 families: CD 16/44.1, Studio 24/48, Hi-Res analogue 24/96, Hi-Res ultrasonic 24/192, DSD64 24/88.2, DSD128 24/192, Acoustic 18 kHz, Solo low-centroid (<15 kHz), Vintage 1950s archival tape (<14 kHz), Vinyl / Cassette / Dense polyphonic synth transfers, Stationary electronic synth drones & genuine 32-bit `PCM_32` masters, Genuine 24/44.1 warm high-DR studio masters, Clean solo piano (5.8–10.2 kHz discrete harmonics with TPDF & noise-shaped dither), and Percussive beat-locked studio mixes.
- **200 fake & adversarial tracks** across 27 families: MP3 (`libmp3lame` 128k / V0 / 320k fullband `-cutoff 22050`, `libshine` 320k), MP2 384k, AAC-LC (128k / 320k fullband `-cutoff 22000`, MediaFoundation 192k), Vorbis (`-q4`, `-q9` 320k fullband, plus 2 unconstrained `-q10` ~500k boundary probes), Opus (96k / 256k fullband `CELT-960`), WMAv2 192k, AC-3 & E-AC-3 16-bit (`MDCT-512`), Hi-Res 96 kHz transcodes masked with ultrasonic hiss, Fractional-delay (`+0.25`/`+0.50` sample) laundered AAC 320 & MP3 320 fullband, Neural vocoder SR comb & AI-spliced `MDCT-1024` (44.1/48/96k), Time-domain spectral-folding BWE & dark solo-piano seamless SBR (44.1/48/96k), Seamless HE-AAC QMF SBR (0 dB notch at 44.1 & 96 kHz), Musepack SV7/SV8 `PQMF-32`, Vintage 1950s→MP3 transcodes, Sinc/Aliasing upscales, 24-bit zero-pad / gain-comb / boundary micro-dither / noise-shaped 16-in-24 dither, and MPEG-4 AAC `KBD-1024` asymmetric stereo & 16-in-32 container bloat.

| Ground truth | Detected as fake | Detected as authentic |
|---|---:|---:|
| Fake (n = 200) | **TP = 200** | FN = 0 |
| Authentic (n = 140) | FP = 0 | **TN = 140** |

| Metric | Value | Wilson 95% CI |
|---|---:|---:|
| Sensitivity (TPR) | **100.0%** | 98.1% – 100.0% |
| Specificity (TNR) | **100.0%** | 97.3% – 100.0% |

Acceptance criterion: sensitivity >= 95% and specificity >= 95% — **PASS**.

### Album coherence (batch, addition A)

A second batch runs through the engine's album coherence pass: 8 homogeneous GENUINE tracks and
1 acoustic low-ceiling track in the same directory. The acoustic track is raised to PROBABLY LOSSLESS with `coherencia_album = true`:

**PASS**

<!-- BENCHMARK:END -->
