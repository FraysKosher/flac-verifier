<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/lockup-horizontal-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/lockup-horizontal-light.svg">
    <img alt="FLAC VERIFIER" src="assets/brand/lockup-horizontal-light.svg" width="360">
  </picture>
</p>

# FLAC VERIFIER

[![CI](https://github.com/FraysKosher/flac-verifier/actions/workflows/ci.yml/badge.svg)](https://github.com/FraysKosher/flac-verifier/actions/workflows/ci.yml)
[![Version: 4.2.0](https://img.shields.io/badge/version-4.2.0-blue)](CHANGELOG.md)
[![Engine: 17.6 Rust](https://img.shields.io/badge/engine-17.6_pure_Rust-orange)](docs/REFERENCE.md)
[![License: AGPL v3+](https://img.shields.io/badge/license-AGPL_v3%2B-blue)](LICENSE)
[![Tests: 131 Rust + 27 Web](https://img.shields.io/badge/tests-131_Rust_%2B_27_Web-brightgreen)](#tests--building)

**FLAC VERIFIER v4.2.0** is a free, open-source **fake FLAC detector** and lossless
audio verifier written in **pure Rust** (**Engine 17.6**, zero external DSP/C
dependencies, native **RFC 9639 32-bit FLAC** decoding without `ffmpeg`, runtime
**AVX2 + FMA** and **WebAssembly SIMD128** acceleration). It ships as a **Tri-OS
Tauri v2 Desktop Studio** (Windows, macOS Universal, Linux — ~15 MB single
executable vs ~32.5 MB in v3), a **~2 MB Multi-OS CLI** (including static `musl`
and Arch AUR), and a **~338 KB gzip WebAssembly SIMD128 [browser web app](https://frayskosher.github.io/flac-verifier/)**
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

## What's new in v4.2.0

- **"Falcon Precision" Visual Identity & 100% Offline Studio Typography:**
  unified vector brand system (`assets/brand/`), adaptive dark/light SVG favicon,
  7-layer Windows ICO & 11-chunk macOS ICNS icons, Obsidian Ink dark & editorial
  paper light studio themes with Signal Orange accents, and bundled offline
  **Inter + JetBrains Mono** WOFF2 fonts under strict `font-src 'self'` CSP.
- **Swiss Editorial Pure-Rust PDF 1.4 Forensic Reports (8×–23× faster):**
  completely redesigned A4 audit dossiers with vector Falcon 360° + geometric
  `FLAC` header, executive audit conclusion, 3-column methodology note,
  plain-language verdict guide, prominent framed Magma spectrograms, clean track
  display titles (stripping `01-12 ... .flac` prefixes automatically), and
  parallel multi-threaded image encoding (`1,378 ms -> 169 ms` uncached,
  `574 ms -> 24.5 ms` cached for 12 tracks).
- **Major Performance Upgrade with 100% Bit/Forensic Parity (`Engine 17.6` intact):**
  runtime-detected **AVX2 + FMA** & **WASM SIMD128** radix-4 FFT/RFFT, cached
  polyphase FIR decimation (**56.8×** faster on Hi-Res), fused STFT unclip +
  `prod8_log10`, AVX2 PQMF MDCT-36 + 48 kHz subband caching, `const` CRC-8/16/32
  tables, single-open `BufReader` I/O, and stack-chunked MD5 — delivering
  **+55% to +76% real-world throughput** (`241.4 MB/s` vs `155.7 MB/s` across
  89 real Mega-Arena FLACs / `2.66 GB`, `0/89` verdict or score diffs).
- **Single-Pass Web/WASM SIMD128 (~338 KB gzip) & LPT Scheduler:**
  new `fv_analyze_and_spectrogram` single-pass endpoint eliminates double FLAC
  decoding in the browser (**+68% to +77% MB/s**, `maxPixelDiff = 0`), paired
  with zero-copy JS views and Largest-Processing-Time worker dispatch.
- **>1,000× Faster Desktop SQLite Library & Arch Linux AUR Automation:**
  3 idempotent covering indexes + grouped `LEFT JOIN` album queries cut a
  500-album / 6,000-track library load from **~2.93 s to < 2 ms** and `Ctrl+K`
  search from **378 ms to 4.6 ms**, alongside automated Arch Linux AUR updates
  for [`flac-verifier-bin`](https://aur.archlinux.org/packages/flac-verifier-bin)
  (credit to `@weiss-d`).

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
| **Windows x64** | `FLAC_Verifier_Setup_4.2.0-win64.exe` (~6 MB installer / ~15 MB single binary, per-user Inno Setup 6), `FLAC_Verifier_4.2.0-win64-portable.zip`, `flac-verifier-cli-4.2.0-x86_64-pc-windows-msvc.zip` | **Primary tested platform.** Built-in 1-click **automatic WinHTTP + SHA-256 updates** against `latest.json` (with *Offline mode* toggle). |
| **macOS Universal** (Apple Silicon + Intel) | `FLAC_Verifier_4.2.0-macos-universal.dmg`, `flac-verifier-cli-4.2.0-{aarch64,x86_64}-apple-darwin.tar.gz` | **CI-built, unsigned, community-tested.** Manual updates via GitHub Releases (no automatic Windows updater). |
| **Linux (`x86_64` & `aarch64`)** | `FLAC_Verifier_4.2.0-x86_64-linux.AppImage`, `FLAC_Verifier_4.2.0-x86_64-linux.deb`, `flac-verifier-cli-4.2.0-x86_64-unknown-linux-gnu.tar.gz`, static `flac-verifier-cli-<ver>-{x86_64,aarch64}-unknown-linux-musl.tar.gz` | **CI-built, unsigned, community-tested.** Desktop is `x86_64`; static `musl` CLIs run on `x86_64` and `aarch64` (Docker Debian/Alpine, NAS, Raspberry Pi). Manual updates via GitHub Releases, or AUR updates with [`flac-verifier-bin`](https://aur.archlinux.org/packages/flac-verifier-bin) on Arch Linux. |
| **Web (Browser)** | [frayskosher.github.io/flac-verifier/](https://frayskosher.github.io/flac-verifier/) (`FLAC_Verifier_4.2.0-web-wasm.tar.gz`) | **100% local Rust/WASM SIMD128** (~338 KB gzip, zero uploads). Modern Chrome, Edge, Firefox, or Safari with SIMD128. |

### Windows (Installer or Portable ZIP)

- **Installer (recommended — no admin rights required):** download
  `FLAC_Verifier_Setup_4.2.0-win64.exe` from [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases/latest).
  It installs into `%LOCALAPPDATA%\Programs\FLAC Verifier`, cleans up obsolete
  v3.0.x PyInstaller runtime files automatically on upgrade, preserves
  `%APPDATA%\FLAC Verifier\library.db`, and supports **1-click SHA-256 verified
  updates** via native WinHTTP (with an *Offline mode* toggle in Settings).
- **Portable ZIP:** download `FLAC_Verifier_4.2.0-win64-portable.zip`, extract,
  and run `FLAC_Verifier.exe`. The archive includes `portable.flag`, storing
  `library.db`, cached covers, and settings in `./data/`.

> **Note on Windows SmartScreen:** FLAC VERIFIER is an independent free
> open-source project without a paid commercial Authenticode certificate. Fresh
> unsigned releases may prompt Windows SmartScreen until reputation builds. Every
> official release binary is built transparently in GitHub Actions
> ([`.github/workflows/release.yml`](.github/workflows/release.yml)) alongside a
> unified `SHA256SUMS.txt`.

### macOS Universal (CI-built, unsigned, community-tested)

1. Download `FLAC_Verifier_4.2.0-macos-universal.dmg` from [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases/latest)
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
- **Arch Linux (AUR, `x86_64`):** [`flac-verifier-bin`](https://aur.archlinux.org/packages/flac-verifier-bin) installs the desktop app and the CLI from the release assets: `yay -S flac-verifier-bin`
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

- Updates on Linux are manual via [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases). The AUR package is the exception: an AUR helper such as `yay -Syu` updates it.

### Verifying Downloads (`SHA256SUMS.txt`)

Every release publishes a single unified `SHA256SUMS.txt`:

```powershell
# Windows (PowerShell)
Get-FileHash .\FLAC_Verifier_Setup_4.2.0-win64.exe -Algorithm SHA256
Get-FileHash .\FLAC_Verifier_4.2.0-win64-portable.zip -Algorithm SHA256
```

```bash
# macOS / Linux
shasum -a 256 -c SHA256SUMS.txt --ignore-missing   # macOS
sha256sum -c SHA256SUMS.txt --ignore-missing       # Linux
```

### Web version (Rust/WASM SIMD128)

Open [frayskosher.github.io/flac-verifier/](https://frayskosher.github.io/flac-verifier/)
and drop a FLAC folder or track. Everything runs 100% locally in Web Workers via
**Rust/WASM SIMD128** (~338 KB gzip vs ~33 MB Pyodide in v3), with native
single-pass 16/24/32-bit RFC 9639 decoding, album coherence, and Magma Canvas
spectrograms. Nothing is uploaded.

<p align="center">
  <img src="docs/screenshots/web_wasm.png" alt="FLAC Verifier v4.2.0 local browser WebAssembly SIMD128 app" width="900">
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
Library*). Pure-Rust per-album PDF reports (`<Album> - FLAC Verifier.pdf`)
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
| `--version` | — | Print `flac-verifier-rs 4.2.0 (engine 17.6)` |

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

## Benchmarks & Mega-Arena 2.0 Evaluation (10,885 unique frozen FLACs + 1,074 Round 3)

Four CLI engines were evaluated head-to-head on identical frozen splits on
Google Cloud `n2-highcpu-32` (32 vCPUs, 32 GB RAM, Linux `x86_64`):
**FLAC VERIFIER `v4.1.2` (`Engine 17.5`)**, **FLAC Detective `2.6.1 (+ML)`**,
**Lossless Audio Checker (`LAC 2.0.5`)**, and **auCDtect `0.8.2 (-m0)`**
(maximum accuracy mode, restricted to its supported `16-bit / 44.1 kHz` subset).
*(Deduplicated from the `11,508`-file archive after auditing an FFmpeg
`libmp3lame -cutoff 22050` clamping bug; genuine `lame --lowpass -1` fullband
MP3 320 is tested in Round 3 across all 4 engines.)*

### 4-Engine Summary (`n = 10,885` unique frozen FLACs & `n = 1,074` Round 3)

| Benchmark slice | `n` | FV `v4.1.2` (`17.5`) | FD `2.6.1 (+ML)` | LAC `2.0.5` | auCDtect `0.8.2 (-m0)` |
|---|---:|---:|---:|---:|---:|
| **Round 1A: Blind AI / neural attacks** *(DAC, EnCodec, FlashSR, BigVGAN2, NovaSR, Vocos)* | 1,000 | **976 (97.60%)** | 607 (60.70%) | 327 (32.70%) | 37 / 500 (7.40%) *(16/44.1)* |
| **Round 1A: Clean 20 s controls** *(`clean_20s`, `clean_soxr_48k`)* | 250 | 237 (94.80%) | **244 (97.60%)** | 151 (60.40%) | 115 / 122 (94.26%) *(16/44.1)* |
| **Round 1B: Full-length academic clean** *(`MAESTRO v3` + `MUSDB18-HQ`)* | 290 | 285 (98.28%) | **288 (99.31%)** | 147 (50.69%) | 209 / 261 (80.08%) *(16/44.1)* |
| **Round 2: `01_ORIGINAL` (46 physical CDs)** | 623 | **619 (99.36%)** | 617 (99.04%) | 567 (91.01%) | 588 / 623 (94.38%) |
| **Round 2: Classic Lossy Only (`10` unique scenarios)** | 6,230 | **6,210 (99.68%)** | 5,683 (91.22%) | 1,920 (30.82%) | 5,160 / 5,607 (92.03%) *(16/44.1)* |
| **Round 2: Fake 24-bit (`0-pad`/`comb`/`dither`) & `96k` upscale** | 2,492 | **2,492 (100.00%)** | 1,067 (42.82%) | 950 (38.12%) | N/A *(16/44.1 only)* |
| **Global Balanced Acc / Macro F1 (`n = 10,885`)** | 10,885 | **98.83% / 98.42%** | 87.23% / 67.61% | 53.63% / 34.30% | N/A *(3,772 files N/A)* |
| **Fair `16/44.1` Balanced Acc / Macro F1 (`n = 7,113`)** | 7,113 | **99.21% / 99.10%** | 94.26% / 84.89% | 53.68% / 32.72% | 87.88% / 77.84% *(90.32% decided)* |
| **Round 3: 6 Modern Codecs** *(Opus 256/320, AAC 320 FB, HE-AAC SBR, AC-3, LAME `--lowpass -1`)* | 1,074 | **1,073 (99.91%)** | 624 (58.10%) | 458 (42.64%) | 236 / 537 (43.95%) *(16/44.1)* |
| **Per-track throughput (32 vCPUs timed run)** | 11,508 | **`10.44 trk/s`** (`18.38 min`) | `1.68 trk/s` (`114.07 min`) | `2.68 trk/s` (`71.69 min`) | `0.96 trk/s` (`134.15 min` on `7,736`) |
| **Peak RSS RAM (30 workers)** | 11,508 | **1.83 GB (0 OOM)** | OOM @ 24w (16w/12w) | 0.20 GB + `3.77 GB` shm | 1.49 GB + `3.92 GB` shm |

*Highlights & transparency:*
- **Engine `17.3` -> `17.5` efficiency:** `v4.1.2` preserved identical `98.83%`
  Balanced Accuracy across `10,885` unique tracks while reducing Peak RSS by
  **-40.7%** (`3.09 GB` -> `1.83 GB`) and running **+7.4% faster** (`10.44 trk/s`,
  **6.21x** faster than FD and **10.9x** higher per-track throughput than
  `auCDtect -m0`).
- **Specificity & Round 3 trade-offs:** FLAC Detective's conservative thresholds
  achieve lower global FPR (`1.20%` vs `1.89%`, including `97.60%` vs `94.80%`
  on short 20 s Round 1A clips) and `179/179 (100.00%)` on Round 3 AAC 320
  Fullband (`+0.56 pp` over FV), while FLAC VERIFIER leads on real CD originals
  (`99.36%`), hard acoustic/orchestral/vintage CDs (`99.55%`), blind AI attacks
  (`+36.90 pp`), Classic Lossy (`99.68%` vs `91.22%`), genuine `--lowpass -1`
  MP3 320 (`100.00%` vs `85.47%`), Fraunhofer HE-AAC v1 SBR (`100.00%` vs
  `12.85%`), 24-bit fake containers (`100.00%`), and 96 kHz upscales.
- **Stratified 5-engine sample with Fakin' The Funk (`n = 174` unique tracks
  across all 32 unique scenarios, default FTF settings, 100% overlap across all
  4 full-format engines):** FV `v4.1.2` scored **98.88%** Balanced Accuracy
  (`97.76%` TPR / `100.00%` TNR) vs FLAC Detective `82.46%` (`64.93%` TPR /
  `100.00%` TNR), auCDtect `-m0` `80.29%` (`n = 110` 16/44.1), Fakin' The Funk
  `66.36%` strict (`55.22%` TPR / `77.50%` TNR; `71.21%` BalAcc under a
  generous clipping-warning interpretation), and LAC `54.89%`.

See [`docs/COMPARISON.md`](docs/COMPARISON.md) for full Wilson 95% confidence
intervals, binary verdict mappings, DEV vs blind holdout disclosures, and all
per-scenario Round 2, Round 3, and 5-engine tables, and
[`docs/EVOLUTION.md`](docs/EVOLUTION.md) for the 12-chapter longitudinal Evolution
Arena (`Engine 9.0` to `17.6`, Python vs Pure Rust across `5,299` evaluation files).

---

## Project structure

```text
FLAC VERIFIER/
├── Cargo.toml                           Cargo workspace (v4.2.0, AGPL-3.0-or-later)
├── Cargo.lock                           Locked dependency graph
├── crates/
│   ├── flac-verifier-core/              Pure-Rust Engine 17.6 (DSP, RFC 9639 FLAC, MD5, lattice, SBR, AI, PDF, PNG, batch, cache_rs)
│   ├── flac-verifier-cli/               Multi-OS standalone CLI (`flac-verifier-rs`, NDJSON protocol)
│   ├── flac-verifier-wasm/              WebAssembly SIMD128 binding for browser workers
│   └── flac-verifier-desktop/           Tri-OS Tauri v2 desktop studio (`library_db`, `covers`, `scan_manager`, `spectrogram_bridge`, `updater`, `ui_v3/`, `icons/`)
├── web/                                 100% static GitHub Pages Rust/WASM SIMD128 app & Node tests
├── installer/                           Inno Setup 6 per-user Windows installer (`flac_verifier.iss`)
├── assets/brand/                        Master Falcon Precision SVG identity kit
└── docs/                                Technical reference, comparison, design system, validation & screenshots
```

---

## Tests & building

```bash
# Run all 131 native Rust unit & integration tests (zero external audio required)
cargo test --workspace --release

# Run strict Clippy across every workspace crate and target
cargo clippy --workspace --all-targets -- -D warnings

# Build SIMD128 WebAssembly module and run all 27 Web Node/WASM tests
RUSTFLAGS="-C target-feature=+simd128" \
  cargo build -p flac-verifier-wasm --target wasm32-unknown-unknown --profile wasm-release
npm --prefix web test

# Build release Desktop and CLI binaries
cargo build --release -p flac-verifier-desktop
cargo build --release -p flac-verifier-cli
```

| Test suite | Count | Coverage |
|---|---:|---|
| `flac-verifier-core` unit & integration tests | 95 | RFC 9639 8/16/24/32-bit FLAC streaming, CRC-8/16/32 tables & `16 MiB` frame guard, MD5 & AccurateRip CRCs, 24/32-bit algebraic lattice & DoP, AVX2+FMA / WASM SIMD128 FFT/RFFT & polyphase FIR numerical parity + release bounds safety, filterbank/SBR/neural/Hi-Res/DSD detectors, multi-block `spectral_folding_bwe` guards, scoring, forensic evidence coherence & tag-aware album coherence, `cache_rs` invalidation, LPT batching, sparse spectrograms, pure-Rust PNG & parallel PDF 1.4 privacy/generation/cancellation, English-only & UI-separation hygiene |
| `flac-verifier-desktop` unit & integration tests | 32 (Win) / 31 (Unix) | SQLite WAL schema v1→v2 zero-loss migration, idempotent covering indexes & flat multi-album folder splitting, multi-disc sorting, full-library search, Quick Drop history remove/clear, CSV/JSON path privacy exports, Windows/POSIX path normalization & Unicode/UNC safety, `.jpg`/`.webp` cover cache & orphan pruning, `ScanManager` Library/Quick Drop/standalone Rescan orchestration, `720×320` `.specz` spectrogram bridge, WinHTTP URL allowlist / SSRF / SemVer / `offline_mode` / mandatory SHA-256 updater & real Windows PowerShell launcher security |
| `flac-verifier-cli` unit tests | 4 | CLI argument parsing, strict `--mode` validation, and PDF privacy flags |
| `web/tests/*.test.js` (Node + live SIMD128 WASM) | 27 | Folder/file intake, presentation display formatters, album-aware LPT worker scheduler & crash/timeout recovery, live SIMD128 single-pass WASM verification on 16-bit, 24/96, and 32-bit RFC 9639 FLACs, album coherence, and spectrogram grid generation |

---

## How FLAC VERIFIER compares

| Tool | License & cost | Fullband 320k MP3 / AAC / Opus / WMA | AI / neural upscales | Fake 24-bit (dither / gain-comb) | Hi-Res / DSD & album coherence | Desktop, CLI & Browser |
|---|---|---|---|---|---|---|
| **FLAC VERIFIER (`v4.2.0`)** | Open-source (`AGPLv3+`), free | **Yes** (`PQMF-576`, `MDCT-1024/2048/512`, `CELT-960`, `PQMF-32`, `SBR`; `99.91%` R3) | **Yes** (`97.60%` blind `n=1,000`) | **Yes** (`100%` zero-pad, comb, micro-dither, noise-shaped) | **Yes** (analogue/DSD + album coherence + MD5/AccurateRip) | **Yes** (Tri-OS Tauri v2 ~15 MB, ~2 MB CLI, ~338 KB gzip WASM) |
| **Spek** | Open-source (`GPLv3`), free | Manual visual reading only | Manual only | No | Manual only | Single-track viewer |
| **Fakin' The Funk** | Closed-source, paid | Partial (`65.0%` strict in `n=174` sample; `0/5` AAC 320 FB) | Partial (`62.5%` in `n=174`) | No (`0/16` in `n=174`) | Limited (`33.3%` 96k) | Desktop batch (GUI only) |
| **Lossless Audio Checker (LAC)** | Closed-source, free | Cutoff / legacy heuristics (`30.8%` Classic Lossy) | Partial (`32.7%`, high acoustic FPR) | Zero-pad only (`100%` 0-pad, `0%` comb/dither) | Limited (`52.5%` 96k) | Desktop / CLI |
| **auCDtect (`-m0`)** | Closed-source, free | CD `16/44.1` only (`92.0%` R2 `16/44.1`; `71.0%` LAME `--lowpass -1`; `0%` AAC 320 FB) | No (`7.4%` in `16/44.1`) | No (`16/44.1` only) | No (`16/44.1` only) | Legacy CLI / Task Manager |
| **FLAC Detective (`2.6.1 +ML`)** | Open-source (`MIT`), free | Cutoff + MDCT + ML CNN (`98.80%` global TNR; `58.1%` R3; see [`docs/COMPARISON.md`](docs/COMPARISON.md)) | Partial (`60.70%`) | Zero-pad only (`100%` 0-pad, `<0.5%` comb/dither) | Partial (`70.5%` 96k) | Python CLI / optional GUI |

---

## Documentation

- **[`docs/REFERENCE.md`](docs/REFERENCE.md)** - Full NDJSON protocol contract, scoring weights, known physical limits, `cache_rs` architecture, and Tri-OS packaging internals.
- **[`CHANGELOG.md`](CHANGELOG.md)** - Release history (`current: 4.2.0`).
- **[`docs/VALIDATION.md`](docs/VALIDATION.md)** - 340-track real-encoder & adversarial benchmark report (41 families) with Wilson 95% confidence intervals and SHA-256 manifest digest.
- **[`docs/COMPARISON.md`](docs/COMPARISON.md)** - Mega-Arena 2.0 4-engine CLI evaluation (`n = 10,885` unique + `n = 1,074` Round 3) plus the `n = 174` stratified 5-engine Fakin' The Funk benchmark.
- **[`docs/EVOLUTION.md`](docs/EVOLUTION.md)** - 12-chapter Evolution Arena (`Engine 9.0` to `17.6`) tracking forensic accuracy, throughput, and memory from `v1.0.0` Python to `v4.1.4` Pure Rust (`5,299` evaluation files).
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
| [`@weiss-d`](https://github.com/weiss-d) (GitHub) | Arch Linux AUR package [`flac-verifier-bin`](https://aur.archlinux.org/packages/flac-verifier-bin) and automated release publish workflow ([#29](https://github.com/FraysKosher/flac-verifier/pull/29)) | Enabled 1-command Arch Linux installation (`yay -S flac-verifier-bin`) and automated CI updates on stable releases (`v4.2.0`) |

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
