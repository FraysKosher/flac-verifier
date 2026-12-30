<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/lockup-horizontal-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/lockup-horizontal-light.svg">
    <img alt="FLAC VERIFIER" src="assets/brand/lockup-horizontal-light.svg" width="360">
  </picture>
</p>

# FLAC VERIFIER

[![CI](https://github.com/FraysKosher/flac-verifier/actions/workflows/ci.yml/badge.svg)](https://github.com/FraysKosher/flac-verifier/actions/workflows/ci.yml)
[![Version: 4.4.1](https://img.shields.io/badge/version-4.4.1-blue)](CHANGELOG.md)
[![Engine: 18.0 Rust](https://img.shields.io/badge/engine-18.0_pure_Rust-orange)](docs/REFERENCE.md)
[![License: AGPL v3+](https://img.shields.io/badge/license-AGPL_v3%2B-blue)](LICENSE)
[![Tests: 279 Rust + 64 Web](https://img.shields.io/badge/tests-279_Rust_%2B_64_Web-brightgreen)](#tests--building)

**FLAC VERIFIER v4.4.1** is a free, open-source **fake FLAC detector** and multi-format lossless audio verifier written in pure Rust (**Engine 18.0**, zero external DSP/C dependencies, native streaming for **FLAC**, **WAV/RF64**, **AIFF/AIFC**, **Apple Lossless ALAC `.m4a`**, and **WavPack `.wv`/`.wvc`**, runtime AVX2 / ARM64 NEON / WebAssembly SIMD128). It detects lossy transcodes (MP3 128-320 kbps including `--lowpass -1` fullband, AAC, Vorbis, Opus, WMA, AC-3, Musepack, HE-AAC SBR), AI/neural bandwidth extensions, and inflated bit-depth/sample-rate containers (16-in-24/32 zero-padding, dither/gain-comb, 44.1/48 to 96/192 kHz upscales) while separating container MD5 integrity (`STREAMINFO MD5` / WavPack `0x26` MD5) from spectral origin analysis. Every analysis runs 100% locally in your browser, desktop library, or CLI with zero uploads.

| Get Started in Seconds | Where to Launch / Download | Highlights |
|---|---|---|
| **Live Web Demo (zero install)** | [Launch at frayskosher.github.io/flac-verifier](https://frayskosher.github.io/flac-verifier/) | **1-click CC0 comparison** (`Try an example` inside Quick Drop), **FLAC / WAV / AIFF / ALAC / WavPack**, **EN / ES live language switch**, `~469 KB` gzip Rust/WASM SIMD128, zero uploads. Guides: [How to tell if a FLAC is fake (EN)](https://frayskosher.github.io/flac-verifier/guides/how-to-tell-if-a-flac-is-fake.html) / [Guia en espanol (ES)](https://frayskosher.github.io/flac-verifier/guides/como-saber-si-un-flac-viene-de-un-mp3.html) |
| **Desktop Studio v4.4.1** | [GitHub Releases (latest)](https://github.com/FraysKosher/flac-verifier/releases/latest) | Windows (`FLAC_Verifier_Setup_4.4.1-win64.exe` / portable ZIP), macOS Universal (`.dmg`), Linux (`FLAC_Verifier_4.4.1-x86_64.AppImage`, `.deb`, Arch AUR `yay -S flac-verifier-bin`) |
| **Standalone CLI (`flac-verifier-rs`)** | [GitHub Releases (CLI archives)](https://github.com/FraysKosher/flac-verifier/releases/latest) | `~2.7 MB` single binary for Windows, macOS (`aarch64` / `x86_64`), and Linux `glibc` & static `musl` (`x86_64` & `aarch64` for Docker/NAS/Pi) |

<p align="center">
  <img src="docs/screenshots/web_demo_comparison.gif" alt="FLAC Verifier v4.4.1 1-click CC0 Web Demo comparing demo_lossless_reference.flac vs demo_mp3_320_transcode.flac with 2-axis Stream Integrity vs Origin Analysis clarity and Magma spectrogram cliff" width="900">
</p>

> **Honest limitations:**
> - **`STREAMINFO MD5` proves uncorrupted FLAC storage/decoding, never lossless provenance:** a file transcoded from MP3 320 to FLAC receives a brand-new valid `STREAMINFO MD5` from the encoder and still passes MD5 verification.
> - **"No lossy evidence detected" is not absolute proof against every transparent lossy master:** constrained or phase-destroyed sources such as hybrid WavPack, unconstrained ~500 kbps Vorbis `-q10`, analogue-looped transcodes, or pure full-track `iSTFT` neural vocoders without transposed convolutions remain physical limits of deterministic single-track forensics (see [`docs/REFERENCE.md`](docs/REFERENCE.md#known-physical-limits)).

---

## What's new in v4.4.1

- **Expanded `Corrupt / Decode Errors` & Dedicated `ID3 Wrapper (FLAC)` Forensic Views (thanks to `@simbun`):**
  - Broadened the `Corrupt MD5` sidebar view into **`Corrupt / Decode Errors`** so mid-stream frame CRC-8/CRC-16 corruption and truncated streams appear alongside `STREAMINFO`/WavPack MD5 mismatches (while keeping `--no-md5` and non-corrupt lossy/unsupported container rejections cleanly excluded, with instant startup backfill for existing libraries).
  - Added a dedicated **`ID3 Wrapper (FLAC)`** container-hygiene view so WiiM / DLNA collectors can locate legacy ID3-wrapped FLAC files without polluting `Needs Review` or penalizing their lossless verdicts.
- **Explicit `DR (peak/RMS)` Labeling & Informative `Encoder` Field (thanks to `@dtc`):**
  - Clarified DR labels, tooltips, and PDF methodology notes across Desktop, Web, and PDF reports as a **windowed mono peak-to-RMS crest factor (loudest 20% of 3 s blocks; informational, differs from TT-DR / EBU R128 LRA)**.
  - Surfaced sanitized `meta.vendor` (`Encoder`) in Desktop Inspector, Web Inspector, PDF track telemetry, and sanitized Diagnostic JSON (strictly informational, never used in scoring).
- **Standalone Quick Drop `Missing` Reconciliation on `Rescan`:**
  - `Rescan` now checks standalone albums promoted from Quick Drop (`root_id IS NULL`) on online drives/mounts, marking deleted or emptied folders as `Missing` and restoring them if they reappear while preserving offline-drive safety.
- **Built on `v4.4.0` Multi-Format Lossless Support & Frozen Engine `18.0`:**
  - Retains full pure-Rust **FLAC**, **WAV/RF64**, **AIFF/AIFC**, **ALAC `.m4a`**, and **WavPack `.wv`/`.wvc`** support plus live-scan scroll preservation (`@rccarguy`) with `0` DSP bytes changed (`ENGINE_VERSION = "18.0"`, `SCHEMA_VERSION = 3`, zero library rescan needed).
- **Expanded Verification Suite (`v4.4.1` / `Engine 18.0`):**
  expanded to **279 native Rust tests** on Windows (`278` on Unix; `225` core tests with
  `--features lab-telemetry`), strict zero-warning Clippy, `wasm32 +simd128` release build
  (`~469 KB` gzip-9), and **64 passing Web Node/WASM tests** (`58` core/WASM/scheduler/UI/i18n
  + `6` bilingual SEO/guide checks, plus `1` skipped optional corpus parity test).

---

## What it checks

- **Bit-exact integrity (`STREAMINFO MD5`, WavPack MD5 & offline AccurateRip v1/v2 CRCs):**
  decodes the PCM stream in a single bounded-memory pass (native 8/16/24/32-bit
  integer RFC 9639 FLAC with a `16 MiB` frame guard, pure-Rust WAV/RF64, AIFF/AIFC,
  ALAC `.m4a`, and pure-Rust WavPack `.wv`/`.wvc` with 32-bit float PCM support),
  verifies native container MD5 (`STREAMINFO MD5` on FLAC, `0x26` MD5 on WavPack,
  and `not_supported` on WAV/AIFF/ALAC) outside the scoring model (mismatch is
  reported immediately as corruption), extracts container/vendor metadata, and
  computes offline Red Book (`16/44.1/2ch`) AccurateRip v1/v2 CRCs.
- **24-bit & 32-bit algebraic lattice & micro-dither audit:** inspects low bits
  across the whole track (`es_padded_16_en_24`, `es_16bit_dither_en_24`,
  `es_24bit_escalado_en_peine`, DoP markers) and quiet-block spectral floors
  (`noise_shaped_16_in_24`) to catch 16-bit audio hidden in 24/32-bit containers
  (even with $\pm 1\dots 3\text{ LSB}_{24}$ boundary dither or noise-shaped
  16-bit dither) while sparing genuine `24/44.1` and `24/48` warm studio masters.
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
| **Windows x64** | `FLAC_Verifier_Setup_4.4.1-win64.exe` (~6 MB installer / ~16 MB single binary, per-user Inno Setup 6), `FLAC_Verifier_4.4.1-win64-portable.zip`, `flac-verifier-cli-4.4.1-x86_64-pc-windows-msvc.zip` | **Primary tested platform.** Built-in 1-click **automatic WinHTTP + SHA-256 updates** against `latest.json` (with *Offline mode* toggle). |
| **macOS Universal** (Apple Silicon + Intel) | `FLAC_Verifier_4.4.1-macos-universal.dmg`, `flac-verifier-cli-4.4.1-{aarch64,x86_64}-apple-darwin.tar.gz` | **CI-built, unsigned, community-tested.** Manual updates via GitHub Releases (no automatic Windows updater). |
| **Linux (`x86_64` & `aarch64`)** | `FLAC_Verifier_4.4.1-x86_64.AppImage`, `FLAC_Verifier_4.4.1-x86_64-linux.deb`, `flac-verifier-cli-4.4.1-x86_64-unknown-linux-gnu.tar.gz`, static `flac-verifier-cli-4.4.1-{x86_64,aarch64}-unknown-linux-musl.tar.gz` | **CI-built, unsigned, community-tested.** Desktop is `x86_64` (listed on AppImageHub via `AppImage/appimage.github.io` #13121); static `musl` CLIs run on `x86_64` and `aarch64` (Docker Debian/Alpine, NAS, Raspberry Pi). Manual updates via GitHub Releases, or AUR updates with [`flac-verifier-bin`](https://aur.archlinux.org/packages/flac-verifier-bin) (`yay -S flac-verifier-bin`) on Arch Linux. |
| **Web (Browser)** | [frayskosher.github.io/flac-verifier/](https://frayskosher.github.io/flac-verifier/) (`FLAC_Verifier_4.4.1-web-wasm.tar.gz`) | **100% local Rust/WASM SIMD128** (~469 KB gzip, zero uploads). Modern Chrome, Edge, Firefox, or Safari with SIMD128. |

### Windows (Installer or Portable ZIP)

- **Installer (recommended, no admin rights required):** download
  `FLAC_Verifier_Setup_4.4.1-win64.exe` from [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases/latest).
  It installs into `%LOCALAPPDATA%\Programs\FLAC Verifier`, cleans up obsolete
  v3.0.x PyInstaller runtime files automatically on upgrade, preserves
  `%APPDATA%\FLAC Verifier\library.db`, and supports **1-click SHA-256 verified
  updates** via native WinHTTP (with an *Offline mode* toggle in Settings).
- **Portable ZIP:** download `FLAC_Verifier_4.4.1-win64-portable.zip`, extract,
  and run `FLAC_Verifier.exe`. The archive includes `portable.flag`, storing
  `library.db`, cached covers, and settings in `./data/`.

> **Note on Windows SmartScreen:** FLAC VERIFIER is an independent free
> open-source project without a paid commercial Authenticode certificate. Fresh
> unsigned releases may prompt Windows SmartScreen until reputation builds. Every
> official release binary is built transparently in GitHub Actions
> ([`.github/workflows/release.yml`](.github/workflows/release.yml)) alongside a
> unified `SHA256SUMS.txt`.

### macOS Universal (CI-built, unsigned, community-tested)

1. Download `FLAC_Verifier_4.4.1-macos-universal.dmg` from [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases/latest)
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

- **Desktop AppImage (`x86_64`, listed on AppImageHub):** `chmod +x FLAC_Verifier_4.4.1-x86_64.AppImage && ./FLAC_Verifier_4.4.1-x86_64.AppImage`
- **Desktop Debian / Ubuntu (`.deb`, `x86_64`):** `sudo apt install ./FLAC_Verifier_4.4.1-x86_64-linux.deb`
- **Arch Linux (AUR, `x86_64`):** [`flac-verifier-bin`](https://aur.archlinux.org/packages/flac-verifier-bin) installs the desktop app and the CLI from the release assets: `yay -S flac-verifier-bin`
- **WebKitGTK 2.42+ rendering default (`v4.3.2+`):** the Linux desktop app defaults `WEBKIT_DISABLE_DMABUF_RENDERER=1` at startup to prevent blank/black windows on affected GPU drivers and compositors (such as Debian 13). Explicit user overrides are preserved, so you can opt back into DMA-BUF rendering with `WEBKIT_DISABLE_DMABUF_RENDERER=0`.
- **Standalone CLI (`x86_64` glibc):** `flac-verifier-cli-4.4.1-x86_64-unknown-linux-gnu.tar.gz`
- **Static portable CLI (`x86_64` & `aarch64` `musl`, ideal for Docker Debian/Alpine, NAS, and Raspberry Pi):**
  download `flac-verifier-cli-4.4.1-x86_64-unknown-linux-musl.tar.gz` (Intel/AMD 64-bit) or
  `flac-verifier-cli-4.4.1-aarch64-unknown-linux-musl.tar.gz` (ARM64 / Raspberry Pi / ARM NAS)
  from [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases/latest).
  Both archives contain a fully statically linked, zero-dependency `flac-verifier-rs` binary and `LICENSE`:

  ```bash
  # Example (Docker Debian/Alpine, NAS, or Raspberry Pi)
  tar -xzf flac-verifier-cli-4.4.1-x86_64-unknown-linux-musl.tar.gz
  ./flac-verifier-rs --version
  ```

- Updates on Linux are manual via [GitHub Releases](https://github.com/FraysKosher/flac-verifier/releases). The AUR package is the exception: an AUR helper such as `yay -Syu` updates it.

### Verifying Downloads (`SHA256SUMS.txt`)

Every release publishes a single unified `SHA256SUMS.txt`:

```powershell
# Windows (PowerShell)
Get-FileHash .\FLAC_Verifier_Setup_4.4.1-win64.exe -Algorithm SHA256
Get-FileHash .\FLAC_Verifier_4.4.1-win64-portable.zip -Algorithm SHA256
```

```bash
# macOS / Linux
shasum -a 256 -c SHA256SUMS.txt --ignore-missing   # macOS
sha256sum -c SHA256SUMS.txt --ignore-missing       # Linux
```

### Web version (Rust/WASM SIMD128)

Open [frayskosher.github.io/flac-verifier/](https://frayskosher.github.io/flac-verifier/)
and click **Try an example** inside Quick Drop or drop a lossless folder or track (`.flac`,
`.wav`, `.aif`/`.aiff`, `.m4a` ALAC, `.wv`). Everything runs 100% locally in Web Workers
via **Rust/WASM SIMD128** (~469 KB gzip), with native single-pass 8/16/24/32-bit multi-format
decoding, album coherence, and Magma Canvas spectrograms. Nothing is uploaded.

<p align="center">
  <img src="docs/screenshots/web_wasm.png" alt="FLAC Verifier v4.4.1 local browser WebAssembly SIMD128 1-click CC0 comparison demo" width="900">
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
`Hi-Res Upscaled`, `Fake 24-bit`, `AI / Neural`, `Corrupt / Decode Errors`,
`ID3 Wrapper (FLAC)`, `Reviewed / Ignored`), `Ctrl+K` Command Palette, keyboard navigation (`↑` / `↓`),
CSV/JSON export, and automatic re-verification prompts whenever `ENGINE_VERSION`
advances.

<p align="center">
  <img src="docs/screenshots/library_albums.png" alt="FLAC Verifier persistent desktop library" width="900">
</p>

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
| `--path` | path | Lossless audio file (`.flac`, `.wav`, `.aif`/`.aiff`, `.m4a`, `.wv`) or album folder |
| `--mode` | `full` \| `center` \| `seconds` | Analysis window mode (default `full`) |
| `--seconds` | number | Window duration when `--mode seconds` |
| `--workers` | integer | Parallel threads (`0` = auto, `1` = sequential) |
| `--png` | - | Save Magma PNG spectrograms in OS cache (`FLAC_VERIFIER_CACHE_DIR` override) |
| `--pdf` | - | Generate pure-Rust per-album PDF 1.4 report (omits local drive path by default) |
| `--include-drive-path` | - | Include full local drive/root path on the PDF cover page |
| `--hide-folder-names` | - | Omit folder names from the PDF cover and footer (shows album tag or filename only) |
| `--output-dir` | path | Destination folder for generated PDF reports |
| `--no-cache` | - | Bypass reading and writing the `cache_rs` per-track cache |
| `--version` | - | Print `flac-verifier-rs 4.4.1 (engine 18.0)` |

---

## Verdicts at a glance

| Verdict | Score | Meaning |
|---|---|---|
| `GENUINE LOSSLESS` | ≥ 80 % | Positive spectral and bit-depth evidence with no transcoding or upscale signatures |
| `PROBABLY LOSSLESS` | 60 – 79 % | Clean signal with a conservative or acoustic ceiling, or validated by album coherence |
| `SUSPICIOUS` | 40 – 59 % | Ambiguous high-frequency roll-off or capped by a blocking forensic anomaly |
| `PROBABLE UPSCALE` | < 40 % | Confirmed lossy transcode, Nyquist brickwall upscale, or padded/dithered 16-in-24 container |
| `indeterminate` | - | Unreadable, corrupt, digital silence, or `STREAMINFO MD5` mismatch (never given a fake score) |

For full scoring weights, detector definitions, and the NDJSON event schema, see
[`docs/REFERENCE.md`](docs/REFERENCE.md).

---

## Benchmarks & Mega-Arena 2.0 Evaluation (10,885 unique frozen FLACs + 1,074 Round 3)

Four CLI engines were evaluated head-to-head on identical frozen splits on
Google Cloud `n2-highcpu-32` (32 vCPUs, 32 GB RAM, Linux `x86_64`):
**FLAC VERIFIER `v4.1.2` (`Engine 17.5`)** for canonical Ubuntu 22.04 accuracy
(with **`v4.2.1` (`Engine 17.6`)** timed on Debian 12; **`v4.3.0` (`Engine 18.0`)**
was subsequently validated on an independent `6,422`-track blind holdout with
`0/6,422` regressions vs `17.6`/`17.7` and a `+2.77%` vs `17.6` local timing trade-off),
**FLAC Detective `2.6.1 (+ML)`**, **Lossless Audio Checker (`LAC 2.0.5`)**, and
**auCDtect `0.8.2 (-m0)`** (maximum accuracy mode, restricted to its supported
`16-bit / 44.1 kHz` subset).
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
| **Per-track throughput (GCP `n2-highcpu-32` timed run)** | 11,508 | **`16.15 trk/s`** (`11.87 min` `v4.2.1` Debian 12; `10.44 trk/s` `v4.1.2` Ubuntu) | `1.68 trk/s` (`114.07 min`) | `2.68 trk/s` (`71.69 min`) | `0.96 trk/s` (`134.15 min` on `7,736`) |
| **Peak RSS RAM (30 workers)** | 11,508 | **`1,833 MiB`** (`v4.1.2` Ubuntu 22.04) / **`1,991 MiB`** (`v4.2.1` Debian 12, `0` OOM) | OOM @ 24w (16w/12w) | 0.20 GB + `3.77 GB` shm | 1.49 GB + `3.92 GB` shm |

*Highlights & transparency:*
- **Engine `17.3` -> `17.5` (`v4.1.2`) -> `17.6` (`v4.2.1`) -> `18.0` (`v4.3.0`) efficiency:**
  `v4.1.2` (`Engine 17.5`) recorded `98.83%` Balanced Accuracy across `n = 10,885`
  unique frozen FLACs at `10.44 trk/s` (`18.38 min`, `1,833 MiB` Peak RSS on
  Ubuntu 22.04); **`v4.2.1` (`Engine 17.6`)** accelerated the `11,508`-track
  timed archive on GCP `n2-highcpu-32` Debian 12 to **`16.15 trk/s` (`11.87 min`,
  `+54.7%` vs `v4.1.2`, `1.66x` vs `v4.0.0`, `9.61x` faster than FD / `10.05x` in
  R2, `6.03x` faster than LAC, and `16.8x` higher per-track throughput than
  `auCDtect -m0`)** while cutting Debian 12 Peak RSS by **`-35.5%`** (`3,089 ->
  1,991 MiB`) and preserving **`0` forensic diffs across `8,407` local tracks**
  (regression parity vs `v4.2.0`, not ground-truth accuracy). **`v4.3.0` (`Engine 18.0`)**
  adds the `17.7` audit fixes, `H02.1` Hi-Res/DSD protection, and `NH1.1` non-finite
  numerical hardening with `+2.31%` vs `17.7` (`+2.77%` vs `17.6`) local timing overhead
  and `0/6,422` regressions on the blind `TEST` holdout.
- **Specificity & Round 3 trade-offs:** FLAC Detective's conservative thresholds
  achieve lower global FPR (`1.20%` vs `1.89%` for FV `v4.1.2` on `n = 10,885`,
  including `97.60%` vs `94.80%` on short 20 s Round 1A clips) and
  `179/179 (100.00%)` on Round 3 AAC 320 Fullband (`+0.56 pp` over FV), while
  FLAC VERIFIER `v4.1.2` leads on real CD originals (`99.36%`), hard
  acoustic/orchestral/vintage CDs (`99.55%`), blind AI attacks (`+36.90 pp`),
  Classic Lossy (`99.68%` vs `91.22%`), genuine `--lowpass -1` MP3 320
  (`100.00%` vs `85.47%`), Fraunhofer HE-AAC v1 SBR (`100.00%` vs `12.85%`),
  24-bit fake containers (`100.00%`), and 96 kHz upscales.
- **Stratified 5-engine sample with Fakin' The Funk (`n = 174` shared subset
  across all 32 unique scenarios, default factory FTF settings, 100% overlap
  across all 4 full-format engines):** FV `v4.1.2` scored **98.88%** Balanced
  Accuracy (`97.76%` TPR / `100.00%` TNR) vs FLAC Detective `82.46%` (`64.93%`
  TPR / `100.00%` TNR), auCDtect `-m0` `80.29%` (`n = 110` 16/44.1), Fakin' The
  Funk `66.36%` strict (`55.22%` TPR / `77.50%` TNR; `71.21%` BalAcc / `64.93%`
  TPR under a generous clipping-warning interpretation), and LAC `54.89%`.

See [`docs/COMPARISON.md`](docs/COMPARISON.md) for full Wilson 95% confidence
intervals, binary verdict mappings, DEV vs blind holdout disclosures, and all
per-scenario Round 2, Round 3, and 5-engine tables, and
[`docs/EVOLUTION.md`](docs/EVOLUTION.md) for the 12-chapter longitudinal Evolution
Arena (`Engine 9.0` to `17.6`, Python vs Pure Rust across `5,299` evaluation files).

---

## Project structure

```text
FLAC VERIFIER/
├── Cargo.toml                           Cargo workspace (v4.4.1, AGPL-3.0-or-later)
├── Cargo.lock                           Locked dependency graph
├── crates/
│   ├── flac-verifier-core/              Pure-Rust Engine 18.0 (DSP, RFC 9639 FLAC, WAV/RF64, AIFF/AIFC, ALAC .m4a, WavPack .wv/.wvc, MD5, lattice, SBR, AI, Hi-Res/DSD, numerical hardening, PDF, PNG, batch, cache_rs)
│   ├── flac-verifier-cli/               Multi-OS standalone CLI (`flac-verifier-rs`, NDJSON protocol)
│   ├── flac-verifier-wasm/              WebAssembly SIMD128 binding for browser workers
│   └── flac-verifier-desktop/           Tri-OS Tauri v2 desktop studio (`library_db`, `covers`, `scan_manager`, `spectrogram_bridge`, `updater`, `ui_v3/`, `icons/`)
├── fuzz/                                Cargo-fuzz targets (`fuzz_bits`, `fuzz_diagnostic_pdf`, `fuzz_fft`, `fuzz_flac_io`, `fuzz_hires`)
├── web/                                 100% static GitHub Pages Rust/WASM SIMD128 app & Node tests
├── installer/                           Inno Setup 6 per-user Windows installer (`flac_verifier.iss`)
├── assets/brand/                        Master Falcon Precision SVG identity kit
└── docs/                                Technical reference, comparison, design system, validation & screenshots
```

---

## Tests & building

```bash
# Run all 279 native Rust unit & integration tests (278 on Unix; zero external audio required)
cargo test --workspace --release

# Run core tests including opt-in lab-telemetry diagnostics (225 tests)
cargo test -p flac-verifier-core --features lab-telemetry --release

# Run strict Clippy across every workspace crate and target
cargo clippy --workspace --all-targets -- -D warnings

# Build SIMD128 WebAssembly module and run all 64 Web Node/WASM tests (+ 1 skipped optional corpus parity)
RUSTFLAGS="-C target-feature=+simd128" \
  cargo build -p flac-verifier-wasm --target wasm32-unknown-unknown --profile wasm-release
bash web/tools/assemble.sh
npm --prefix web test

# Build release Desktop and CLI binaries
cargo build --release -p flac-verifier-desktop
cargo build --release -p flac-verifier-cli
```

| Test suite | Count | Coverage |
|---|---:|---|
| `flac-verifier-core` unit & integration tests | 218 (225 w/ `lab-telemetry`) | RFC 9639 8/16/24/32-bit planar FLAC streaming, pure-Rust WAV/RF64 & AIFF/AIFC (incl. 32-bit float PCM), bounded ISO-BMFF ALAC `.m4a` + AAC-in-`.m4a` rejection, pure-Rust WavPack `.wv`/`.wvc` with native `0x26` MD5 & APEv2, ID3v2/ID3v1 virtual stream slicing & Rice-escape fallback, slicing-by-8 CRC-8/16/32 & `16 MiB` frame guard, MD5 & AccurateRip CRCs, 24/32-bit algebraic lattice & DoP, runtime AVX2 / ARM64 NEON / WASM SIMD128 FFT/RFFT/DCT4/batch4 & polyphase FIR numerical parity + release bounds safety, filterbank/SBR/neural/Hi-Res/DSD detectors (`H02.1` Stage 0.1/0.2 V1), `NH1.1` non-finite numerical hardening (`numerical_hardening.rs`, `c7_contract.rs`, `e18_candidate_0000_contract.rs`, `audit_176_characterization.rs`), multi-block `spectral_folding_bwe` guards, scoring, forensic evidence coherence & tag-aware album coherence, `cache_rs` invalidation, LPT work-stealing batching, sparse spectrograms, pure-Rust PNG & parallel PDF 1.4 privacy/generation/cancellation, sanitized diagnostic `meta.vendor` scrubbing, English-only & UI-separation hygiene |
| `flac-verifier-desktop` unit & integration tests | 54 (Win) / 53 (Unix) | SQLite WAL schema v1->v2->v3 zero-loss migration, multi-format discovery (FLAC/WAV/AIFF/ALAC/WavPack) & silent AAC-in-`.m4a` library filtering, idempotent covering indexes, flat multi-album folder splitting, per-album `issue_count`/`issue_pct` metrics & `issue_pct` sort, expanded `Corrupt / Decode Errors` + `ID3 Wrapper (FLAC)` smart tags & startup backfill, informative `vendor` projection, standalone Quick Drop `Missing` reconciliation with offline-mount safety, bulk review transactions & multi-disc sorting, full-library search, Quick Drop history remove/clear, CSV/JSON path privacy exports, Windows/POSIX path normalization & Unicode/UNC safety, `.jpg`/`.webp` cover cache & orphan pruning, `ScanManager` multi-album work-stealing / pause / resume / cancel orchestration, `720×320` `.specz` spectrogram bridge, Linux WebKitGTK DMA-BUF default/override logic, persistent `EN`/`ES` settings & embedded `ui_v3/` asset verification, WinHTTP URL allowlist / SSRF / SemVer / `offline_mode` / mandatory SHA-256 updater, `/AUTORELAUNCH` Inno contract & real Windows PowerShell launcher security |
| `flac-verifier-cli` unit tests | 6 | CLI argument parsing, multi-format `.wav`/`.aiff`/`.m4a`/`.wv` discovery, strict `--mode` validation, `ENGINE_VERSION` / version output, and PDF privacy flags |
| `flac-verifier-wasm` unit tests | 1 | WASM engine binding & multi-format dispatch check |
| `web/tests/*.test.js` (Node + live SIMD128 WASM) | 64 (+ 1 skipped) | `58` core/WASM/scheduler/UI/i18n tests (multi-format folder/file intake, 2-axis display formatters & `M4A (AAC)` labeling, EN/ES live i18n parity & persistence, Desktop `ui_v3/` `Shift+Click` selection, active-scan & navigation scroll preservation, scrollbar ergonomics, `Corrupt / Decode Errors` & `ID3 Wrapper (FLAC)` views, `DR (peak/RMS)` & `Encoder` inspector UI, issue percentage formatting/sort & i18n harness, album-aware LPT worker scheduler & crash/timeout recovery, bounded WASM input buffer, live SIMD128 WASM verification on 16-bit, 24/96, 32-bit RFC 9639, WAV, AIFF, ALAC `.m4a` + AAC rejection, WavPack `.wv` + MD5/hybrid errors, ID3v2/ID3v1-wrapped FLACs, CC0 demo samples, album coherence, spectrogram grid) + `6` bilingual SEO/guide & `_site/` parity checks + `1` skipped optional local corpus parity test |

---

## How FLAC VERIFIER compares

| Tool | License & cost | Fullband 320k MP3 / AAC / Opus / WMA | AI / neural upscales | Fake 24-bit (dither / gain-comb) | Hi-Res / DSD & album coherence | Desktop, CLI & Browser |
|---|---|---|---|---|---|---|
| **FLAC VERIFIER (`v4.4.1` current / `v4.1.2` acc / `v4.2.1` timed)** | Open-source (`AGPLv3+`), free | **Yes** (`PQMF-576`, `MDCT-1024/2048/512`, `CELT-960`, `PQMF-32`, `SBR`; `99.91%` R3 `n=1,074` in `v4.1.2`) | **Yes** (`97.60%` blind `n=1,000` in `v4.1.2`) | **Yes** (`100%` zero-pad, comb, micro-dither, noise-shaped `n=1,869` R2 in `v4.1.2`) | **Yes** (`100%` 96k `n=623` R2 + analogue/DSD + album coherence + MD5/AccurateRip) | **Yes** (Tri-OS Tauri v2 ~16 MB, ~2.7 MB CLI, ~469 KB gzip WASM; FLAC/WAV/AIFF/ALAC/WavPack; `16.15 trk/s` `v4.2.1` on `11,508`) |
| **Spek** | Open-source (`GPLv3`), free | Manual visual reading only | Manual only | No | Manual only | Single-track viewer |
| **Fakin' The Funk** *(default)* | Closed-source, paid | Partial (`63.6%` R2 / `68.0%` R3 strict in `n=174` sample; `81.8%` / `80.0%` generous clipping; `0/5` AAC 320 FB) | Partial (`62.5%` in `n=174`) | No (`0/16` in `n=174`) | Limited (`33.3%` 96k in `n=174`) | Desktop batch (GUI only) |
| **Lossless Audio Checker (LAC `2.0.5`)** | Closed-source, free | Cutoff / legacy heuristics (`30.8%` R2 Classic Lossy `n=6,230`; `42.6%` R3 `n=1,074`) | Partial (`32.7%` blind `n=1,000`, high acoustic FPR) | Zero-pad only (`100%` 0-pad, `0%` comb/dither `n=1,869`) | Limited (`52.5%` 96k R2 `n=623`) | Desktop / CLI |
| **auCDtect (`0.8.2 -m0`)** | Closed-source, free | CD `16/44.1` only (`92.0%` R2 `16/44.1` `n=5,607`; `71.0%` LAME `--lowpass -1` `n=179`; `0%` AAC 320 FB) | No (`7.4%` in `16/44.1` `n=500`) | No (`16/44.1` only) | No (`16/44.1` only) | Legacy CLI / Task Manager |
| **FLAC Detective (`2.6.1 +ML`)** | Open-source (`MIT`), free | Cutoff + MDCT + ML CNN (`98.80%` global TNR `n=1,163`; `58.1%` R3 `n=1,074`; see [`docs/COMPARISON.md`](docs/COMPARISON.md)) | Partial (`60.70%` blind `n=1,000`) | Zero-pad only (`100%` 0-pad, `<0.5%` comb/dither `n=1,869`) | Partial (`70.5%` 96k R2 `n=623`) | Python CLI / optional GUI |

---

## Documentation

- **[`docs/REFERENCE.md`](docs/REFERENCE.md)** - Full NDJSON protocol contract, scoring weights, known physical limits, `cache_rs` architecture, and Tri-OS packaging internals.
- **[`CHANGELOG.md`](CHANGELOG.md)** - Release history (`current: 4.4.1`).
- **[`docs/VALIDATION.md`](docs/VALIDATION.md)** - 340-track real-encoder & adversarial benchmark report (41 families) with Wilson 95% confidence intervals and SHA-256 manifest digest.
- **[`docs/COMPARISON.md`](docs/COMPARISON.md)** - Mega-Arena 2.0 4-engine CLI evaluation (`n = 10,885` unique + `n = 1,074` Round 3) plus the `n = 174` stratified 5-engine Fakin' The Funk benchmark.
- **[`docs/EVOLUTION.md`](docs/EVOLUTION.md)** - 12-chapter Evolution Arena (`Engine 9.0` to `17.6`) tracking forensic accuracy, throughput, and memory from `v1.0.0` Python to `v4.1.4` Pure Rust (`5,299` evaluation files).
- **[`docs/DESIGN.md`](docs/DESIGN.md)** - UI/PDF design system and accessibility tokens.
- **[`CONTRIBUTING.md`](CONTRIBUTING.md)** - Rust workspace workflow, invariants, and PR checklist.
- **[`ACKNOWLEDGMENTS.md`](ACKNOWLEDGMENTS.md)** - Full credits to community testers, packagers, and contributors.
- **[`SECURITY.md`](SECURITY.md)** - Threat model, WinHTTP/IPC hardening, and `SHA256SUMS.txt` verification.
- **[`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md)** - Community standards and reporting guidelines.
- **[`ACCESSIBILITY.md`](ACCESSIBILITY.md)** - Accessibility support, verified contrast, and known GUI limitations.

### Reporting Verdicts & Support

- **Public verdict reports:** Use **Copy Diagnostic JSON**, **Save Album Diagnostic JSON**, or **Report Verdict Issue...** inside the Desktop or Web app to open the pre-filled [GitHub Verdict Report form](https://github.com/FraysKosher/flac-verifier/issues/new?template=verdict-report.yml). Exported diagnostic JSON strips all local drive paths and never includes audio data.
- **Private reports (no GitHub account or security issues):** Email your sanitized diagnostic JSON or security details directly to `flac-verifier@pm.me` (see [`SECURITY.md`](SECURITY.md)).

---

## Community & Acknowledgments

<p align="center">
  <img src="docs/screenshots/community_banner.png" alt="FLAC Verifier Community and Acknowledgments - Magma Spectrogram Banner" width="900">
</p>

FLAC VERIFIER keeps getting sharper thanks to every collector, audiophile, packager, and developer who has shared real-world edge cases, forensic reports, packaging work, and thoughtful UX ideas.

A heartfelt thank-you to everyone who has helped shape this project: see the full contributor credits in **[`ACKNOWLEDGMENTS.md`](ACKNOWLEDGMENTS.md)** and GitHub's **[Contributors graph](https://github.com/FraysKosher/flac-verifier/graphs/contributors)**.

---

<!-- BENCHMARK:START -->
## Archived synthetic validation benchmark (`n = 340`, `Engine 17.3` baseline in [`docs/VALIDATION.md`](docs/VALIDATION.md))

Historical real-encoder and adversarial DSP validation baseline (`Engine 17.3`, fixed seed `2026`, verified in `v4.0.0` at **340/340 exact Rust vs Python parity**, **24.26 s** Rust vs **113.01 s** Python = **4.66×** speedup; see [`docs/COMPARISON.md`](docs/COMPARISON.md) for current `n = 10,885` real-corpus benchmarks):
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

Acceptance criterion: sensitivity >= 95% and specificity >= 95%: **PASS**.

### Album coherence (batch, addition A)

A second batch runs through the engine's album coherence pass: 8 homogeneous GENUINE tracks and
1 acoustic low-ceiling track in the same directory. The acoustic track is raised to PROBABLY LOSSLESS with `coherencia_album = true`:

**PASS**

<!-- BENCHMARK:END -->
