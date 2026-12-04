# Forensic Tool Comparison & Mega-Arena 2.0 Evaluation

This page compares **FLAC VERIFIER** against the primary lossless verification
tools used in audio archiving and library auditing:
**[FLAC Detective](https://github.com/Guillain-RDCDE/FLAC_Detective)**,
**Lossless Audio Checker (LAC)**, **auCDtect**, and **Fakin' The Funk (FTF)**.

It reports:
1. A **4-engine CLI evaluation (Mega-Arena 2.0)** over **11,508 identical frozen
   real FLAC files** on Google Cloud (`n2-highcpu-32`, 32 vCPUs, 32 GB RAM,
   Linux `x86_64`), plus an independent **Round 3 modern surgical split**
   (`n = 895` blind holdout transcodes: Opus 256/320, AAC 320 fullband, HE-AAC
   v1 SBR, and AC-3 384).
2. The exact **Engine `17.3` -> Engine `17.5`** evolution across the same
   `11,508` tracks (confirming that anti-false-positive guards preserved balanced
   accuracy while cutting Peak RSS by 40.7%).
3. A dedicated **Stratified 5-Engine Sample (`n = 180` unique tracks)** adding
   **Fakin' The Funk** (default factory settings, Windows GUI export) across all
   33 scenarios.

All copyrighted commercial recordings remain private off-repository; every metric
below is computed directly from the archived evaluation logs and manifests.

---

## Side by side: FLAC VERIFIER vs FLAC Detective

| Dimension | FLAC Detective (`v2.6.0` / `v2.6.1`) | FLAC VERIFIER (`v4.1.2` benchmarked / `v4.1.4` current · Pure Rust) |
|---|---|---|
| **Primary shape** | Python library + CLI + `beets` plugin + optional PySide6 GUI | Tri-OS Tauri v2 Desktop Studio (Windows, macOS Universal, Linux, ~14 MB single binary), ~2 MB standalone CLI (`flac-verifier-rs`, glibc + static `musl`), and ~301 KB gzip local WebAssembly SIMD128 web app |
| **Installation** | `pip install flac-detective` (`[gui]`, `[ml]`, `[beets]`), Docker (`amd64`/`arm64`), built-in `--update` | Windows per-user Inno Setup installer (~14 MB, SHA-256 verified 1-click updates), Portable Windows ZIP, macOS Universal `.dmg` (CI-built, unsigned), Linux `.AppImage` / `.deb` (CI-built, unsigned), Multi-OS CLI, or local browser app |
| **Desktop & library UX** | Windows Explorer right-click menu (`--install-context-menu`), optional PySide6 GUI | Multi-root SQLite WAL library (zero-rescan v3.0.x upgrade), incremental rescans, Grid/List views, global forensic filters, `Ctrl+K` Command Palette, native drag-and-drop Quick Drop, offline `.specz` & `.jpg`/`.webp` cover cache, sanitized Diagnostic JSON reporting, live Dark/Light theme |
| **Input formats** | FLAC (8/16/24/32-bit via `ffmpeg`), WAV, ALAC (`.m4a`), APE (`.ape`), Musepack | FLAC (native 8/16/24/32-bit RFC 9639 without `ffmpeg`, CD and Hi-Res up to 192 kHz) |
| **Bit-exact integrity (`STREAMINFO MD5`)** | Not checked (`0` matches in `src/`); offers a separate FLAC stream repair tool (`flac_detective.repair`) | Reconstructs decoded PCM bytes and verifies the 128-bit `STREAMINFO MD5` in the same pass; mismatch is a hard error outside scoring |
| **Transcode & AI forensics** | 18 rules across independent evidence families: spectral cliff, MP3/Vorbis/Opus MDCT frame-alignment grids (including Vorbis block switching & CELT de-emphasis undo), HE-AAC QMF phase coherence (`Rule 17`), Side-channel step (`Rule 18`), plus optional stereo PyTorch CNN (`Rule 12`) | Pure deterministic Rust DSP (AVX2+FMA, no ML weights): orthogonal lapped-transform & subband inversion (`MDCT-1024` Vorbis + MPEG-4 AAC `KBD` $\alpha=4$ 128-subgrid + sub-splice `3.5-14.8 kHz`, `MDCT-2048` WMAv2 Sine window, `PQMF-576` MP3, `MDCT-512` AC-3/E-AC-3, `PQMF-32` Musepack, `CELT-960` Opus with unclipped-block fallback, plus Hi-Res `88.2-192 kHz` decimation bridge and vintage passband adaptation) + neural vocoder comb/phase (`50-250 Hz` & `1,200 Hz` EnCodec stride comb) & 2D spectral-folding BWE detectors + seamless QMF SBR (`44.1-192 kHz`) + inter-channel `MSC`/`IPD` stereo phase coupling + stationarity guard |
| **24-bit & Hi-Res upscale forensics** | Separate `hires_verdict` axis (`GENUINE_HIRES`, `UPSAMPLED`, `PADDED_DEPTH`): trailing-zero bit check across 8 windows + Welch cliff at `22.05/24/44.1/48 kHz` above a `-70 dB` void | Integrated full-stream modulo-256 LSB8 & 32-bit audit (`es_padded_16_en_24`, `es_16bit_dither_en_24` micro-dither, `noise_shaped_16_in_24` quiet-block guard, `es_24bit_escalado_en_peine` gain comb, DoP markers), `native_24bit_hf_tail` on `44.1-48 kHz` masters, `22.05/24.0 kHz` Nyquist brickwall, `23-29 kHz` aliasing mirror, DSD64/Scarlet/DSD128 ramp recognition, honest `44.1/48 kHz` source-Nyquist vs lossy attribution, and smooth vintage/analogue roll-off protection |
| **Album-level context** | Per-file independent evaluation | Tag-aware album-level master coherence (`coherencia_album`: standard, pure-acoustic clean quorum, and Hi-Res brickwall quorum), plus natural numeric track ordering (`1, 2, ..., 10, ..., 100`) |
| **Verdict model** | Two axes: transcode (`AUTHENTIC` / `WARNING` / `SUSPICIOUS` / `FAKE_CERTAIN`, 0-150 pts, conviction requires 2 evidence families) + `hires_verdict` | Single unified verdict (`GENUINE LOSSLESS` / `PROBABLY LOSSLESS` / `SUSPICIOUS` / `PROBABLE UPSCALE` / `indeterminate`), positive evidence minus confirmed defects; `PROBABLE UPSCALE` requires multi-family corroboration or deterministic filterbank/cutoff/bit-depth proof |
| **Reports & spectrograms** | Text, CSV, JSON and self-contained HTML triage report with spectrum curves | Interactive `720x320` Magma Canvas Inspector & Lightbox (`-130..0 dBFS`, `Full`/`Upper` zoom, forensic markers), matching full-track pure-Rust archival PDF 1.4 report (`flac_verifier_report.pdf`), CSV/JSON audit exports, and NDJSON stream |
| **Parallelism & memory** | Process pool (`cli/pool.py`) and in-run audio/window cache (loads full tracks in RAM; OOM observed at 24 workers on 32 GB RAM) | Bounded-memory single-pass streaming LPT thread pool (**1.83 GB peak RSS** at 30 threads in `v4.1.2`, **0 OOM**) + isolated `cache_rs` per-track JSON cache & SQLite WAL index |
| **Speed (`11,508` FLACs, 32 vCPUs)** | 114.07 min | **18.38 min** (**6.21x** faster than FD; **3.90x** faster than LAC; **7.30x** faster than auCDtect `-m0` on its `7,736`-track subset) |
| **Licence** | MIT | AGPL-3.0-or-later |

---

## Mega-Arena 2.0: 4-Engine Forensic Evaluation (`n = 11,508` frozen FLACs + `n = 895` Round 3)

### Experimental protocol & binary manifest

All CLI engines were evaluated sequentially (never sharing CPU/RAM) on the same
Google Cloud **`n2-highcpu-32`** machine (32 vCPUs, Intel Xeon @ 2.80 GHz,
32 GB RAM, Ubuntu 22.04 LTS `x86_64`, Linux `6.8.0-1074-gcp`):

- **FLAC VERIFIER `v4.1.2` (`Engine 17.5`)**: native Linux Rust release binary
  (`--analyze --workers 24` on Rounds 1A/1B, `--analyze --workers 30` +
  `--phase2-coherence` on Rounds 2/3; commit `7374109`).
- **FLAC Detective `2.6.1 (+ML)`**: frozen baseline (`--deep` + PyTorch CNN)
  over the exact same `11,508` files (`n2-highcpu-32`, throttled to 16/12
  workers after OOM at 24 workers).
- **Lossless Audio Checker (`LAC 2.0.5`)**: native Linux `x86_64` ELF CLI
  (`24` workers, calibrated for lowest wall time without thrashing; FLAC
  decoded on the fly with `flac -d -s` into `/dev/shm` WAV preserving original
  bit depth and sample rate). Raw labels mapped as `Clean -> CLEAN` and
  `Transcoded / Upsampled / Upscaled -> FAKE`.
- **auCDtect `0.8.2` (`-m0`)**: native Linux static 32-bit ELF (Gentoo Portage
  verified archive) run in **`-m0` maximum-accuracy mode** (`24/30` workers,
  canonical `16-bit / 44.1 kHz` stereo WAV decoded via `flac -d -s --no-foreign-metadata`
  into `/dev/shm`). Because `auCDtect` only accepts Red Book `16/44.1` audio,
  all `48 kHz`, `24-bit`, and `96 kHz` splits (`3,772` files across the 11,508
  corpus) are reported transparently as `N/A (16/44.1 only)` and excluded from
  its denominator.

### Engine `17.3` (`v4.0.0`) -> Engine `17.5` (`v4.1.2`) evolution (`n = 11,508`)

Re-running the frozen `11,508`-track corpus on `v4.1.2` (`Engine 17.5`) confirms
that the Engine `17.4`/`17.5` anti-false-positive spectral-folding guards
(`#26`/`M-11`) and verdict-coherence fixes preserved overall forensic accuracy
while improving speed and memory efficiency:

| Scope (`n = 11,508`) | FV Rust `v4.0.0` (`Engine 17.3`) | FV Rust `v4.1.2` (`Engine 17.5`) | Exact delta |
|---|---:|---:|---:|
| **Round 1A: Blind AI / neural (`n = 1,000`)** | 978 / 1,000 (97.80%) | 976 / 1,000 (97.60%) | `-2` tracks (`-0.20 pp`, both solo-piano MAESTRO `ood_novasr_48k`) |
| **Round 1A: Clean 20 s controls (`n = 250`)** | 237 / 250 (94.80%) | 237 / 250 (94.80%) | `0` (exact parity) |
| **Round 1B: Full-length academic clean (`n = 290`)** | 285 / 290 (98.28%) | 285 / 290 (98.28%) | `0` (`290/290` exact parity) |
| **Round 2: `01_ORIGINAL` (`n = 623`)** | 619 / 623 (99.36%) | 619 / 623 (99.36%) | `0` (exact parity) |
| **Round 2: All fakes (`n = 9,345`)** | 9,323 / 9,345 (99.76%) | **9,324 / 9,345 (99.78%)** | `+1` track (`+0.02 pp`, recovered `14_WMA_192`) |
| **Round 2: Blind holdout (`n = 179` orig / `2,685` fakes)** | 100.00% / 99.93% | 100.00% / 99.93% | `0` (exact parity) |
| **Global Balanced Accuracy / Macro F1 (`11,508`)** | 98.84% / 98.43% | **98.84% / 98.41%** | `0.00 pp` / `-0.02 pp` |
| **Total wall time (`11,508`, 32 vCPUs)** | 19.73 min (`1,184.1 s`) | **18.38 min (`1,102.6 s`)** | **+7.4% faster** (`-1.35 min`) |
| **Peak RSS RAM (30 workers)** | 3.09 GB (`3,089 MB`) | **1.83 GB (`1,833 MB`)** | **-40.7% Peak RSS** (`0` OOM) |

### Executive summary: Full frozen corpus (`n = 11,508`: `10,345` fakes + `1,163` clean)

| Engine | Recall / TPR (Wilson 95% CI) | Specificity / TNR (Wilson 95% CI) | FPR | Balanced Acc | Macro F1 | Wall Time (`11,508`) | Peak RSS RAM |
|---|---:|---:|---:|---:|---:|---:|---:|
| **FLAC VERIFIER `v4.1.2` (`17.5`, +coherence)** | **99.57%** *(99.42% to 99.67%)* | 98.11% *(97.15% to 98.75%)* | 1.89% | **98.84%** | **98.41%** | **18.38 min** (`10.44 trk/s`) | **1.83 GB** (`0` OOM) |
| **FLAC VERIFIER `v4.1.2` (`17.5`, standalone)** | 99.50% *(99.34% to 99.62%)* | 97.59% *(96.54% to 98.33%)* | 2.41% | 98.54% | 98.10% | 18.38 min (`10.44 trk/s`) | 1.83 GB (`0` OOM) |
| **FLAC Detective `2.6.1 (+ML)`** *(frozen)* | 76.14% *(75.31% to 76.95%)* | **98.80%** *(97.99% to 99.28%)* | **1.20%** | 87.47% | 67.23% | 114.07 min (`1.68 trk/s`) | OOM @ 24w (16w/12w) |
| **Lossless Audio Checker (`LAC 2.0.5`)** | 31.45% *(30.57% to 32.36%)* | 74.38% *(71.79% to 76.80%)* | 25.62% | 52.92% | 32.90% | 71.69 min (`2.68 trk/s`) | 0.20 GB proc + `3.77 GB` `/dev/shm` |

*(Raw verdict breakdown for FV `17.5` across `11,508` tracks: `PROBABLE UPSCALE = 9,671`, `SUSPICIOUS = 651`, `GENUINE LOSSLESS = 786`, `PROBABLY LOSSLESS = 400`, `indeterminate = 0`, `ERROR = 0`. Raw LAC `2.0.5` labels: `Clean = 7,956`, `Upsampled = 2,869`, `Upscaled = 623`, `Transcoded = 60`, `ERROR = 0`.)*

### Fair `16-bit / 44.1 kHz` intersection (`n = 7,736`: `6,730` fakes + `1,006` clean)

To evaluate **`auCDtect 0.8.2 (-m0)`** without penalizing it for unsupported
`48 kHz`, `24-bit`, or `96 kHz` formats, the table below restricts all four
engines to the exact `7,736` Red Book (`16-bit / 44.1 kHz` stereo) tracks in the
frozen corpus:

| Engine (`16/44.1` intersection) | Recall / TPR (Wilson 95% CI) | Specificity / TNR (Wilson 95% CI) | FPR | Balanced Acc | Macro F1 | Scope & Runtime Notes |
|---|---:|---:|---:|---:|---:|---|
| **FLAC VERIFIER `v4.1.2` (`17.5`)** | **99.72%** *(99.56% to 99.82%)* | 98.71% *(97.80% to 99.24%)* | 1.29% | **99.21%** | **99.09%** | `0` errors, `0` inconclusive |
| **FLAC Detective `2.6.1 (+ML)`** | 88.96% *(88.19% to 89.69%)* | **99.01%** *(98.18% to 99.46%)* | **0.99%** | 93.98% | 83.33% | Highest TNR (`+0.30 pp` over FV) |
| **auCDtect `0.8.2 (-m0)`** *(decided `n = 7,474`)* | 89.25% *(88.48% to 89.98%)* | 92.31% *(90.48% to 93.81%)* | 7.69% | 90.78% | 81.99% | Excludes `255` inconclusive (`rc=0`) + `7` timeouts `> 240 s` |
| **auCDtect `0.8.2 (-m0)`** *(strict `n = 7,736`)* | 86.02% *(85.17% to 86.83%)* | 90.66% *(88.70% to 92.30%)* | 9.34% | 88.34% | 77.80% | `134.15 min` (`0.96 trk/s`), `1.49 GB` proc + `3.92 GB` `/dev/shm` |
| **Lossless Audio Checker (`LAC 2.0.5`)** | 23.94% *(22.93% to 24.97%)* | 81.91% *(79.41% to 84.16%)* | 18.09% | 52.92% | 30.76% | `0` runtime errors; high FPR on acoustic/piano recordings |

---

### Round 1A: Frozen blind neural / AI attacks (`neural_clips_test125`, `n = 1,250`)

Wall time on `n2-highcpu-32` (`24` workers): **FV `17.5` `70.6 s`** (`825 MB`
Peak RSS) vs **auCDtect `-m0` `93.5 s`** (`622` eligible 16/44.1 tracks only) vs
**FD `2.6.1` `240.7 s`** vs **LAC `2.0.5` `411.8 s`**.

| Variant | Class | `n` | FV `v4.1.2` (`17.5`) | FD `2.6.1 (+ML)` | LAC `2.0.5` | auCDtect `0.8.2 (-m0)` |
|---|---|---:|---:|---:|---:|---:|
| `dac_44k_full` | AI attack | 125 | **125 (100.00%)** | 1 (0.80%) | 14 (11.20%) | 4 / 125 (3.20%) |
| `ood_novasr_48k` | AI attack | 125 | **118 (94.40%)** | 0 (0.00%) | 67 (53.60%) | N/A *(48 kHz)* |
| `encodec_48k_24k` | AI attack | 125 | **114 (91.20%)** | 58 (46.40%) | 80 (64.00%) | N/A *(48 kHz)* |
| `flashsr_aac_128` | AI attack | 125 | **124 (99.20%)** | 97 (77.60%) | 20 (16.00%) | N/A *(48 kHz)* |
| `flashsr_mp3_128` | AI attack | 125 | **121 (96.80%)** | 96 (76.80%) | 49 (39.20%) | N/A *(48 kHz)* |
| `flashsr_aac_rs44k` | AI attack | 125 | **125 (100.00%)** | 111 (88.80%) | 14 (11.20%) | 3 / 125 (2.40%) |
| `ood_bigvgan2_44k_spliced` | AI attack | 125 | **125 (100.00%)** | 122 (97.60%) | 15 (12.00%) | 7 / 125 (5.60%) |
| `ood_vocos_44k_spliced` | AI attack | 125 | **124 (99.20%)** | 122 (97.60%) | 68 (54.40%) | 23 / 125 (18.40%) |
| **Total AI attacks** | **AI attack** | **1,000** | **976 (97.60%)** | 607 (60.70%) | 327 (32.70%) | 37 / 500 (7.40%) *(16/44.1)* |
| `clean_20s` | Clean control | 125 | 121 (96.80%) | **123 (98.40%)** | 110 (88.00%) | 115 / 122 (94.26%) |
| `clean_soxr_48k` | Clean control | 125 | 116 (92.80%) | **121 (96.80%)** | 41 (32.80%) | N/A *(48 kHz)* |
| **Total Clean controls** | **Clean** | **250** | 237 (94.80%) | **244 (97.60%)** | 151 (60.40%) | 115 / 122 (94.26%) *(16/44.1)* |

### Round 1B: Full-length academic clean corpora (`n = 290`) & hard acoustic/analogue controls

Wall time on `n2-highcpu-32` (`24` workers): **FV `17.5` `44.6 s`** (`1,168 MB`
Peak RSS) vs **LAC `2.0.5` `128.4 s`** vs **FD `2.6.1` `195.2 s`** (12w due to
OOM) vs **auCDtect `-m0` `689.5 s`** (`261` eligible tracks; `7` solo-piano
pieces > 15 min timed out at `240 s`, `7` were inconclusive).

| Clean control slice | `n` | FV `v4.1.2` (`17.5`) | FD `2.6.1 (+ML)` | LAC `2.0.5` | auCDtect `0.8.2 (-m0)` |
|---|---:|---:|---:|---:|---:|
| `MAESTRO v3` *(solo acoustic piano)* | 140 | **140 (100.00%)** | **140 (100.00%)** | 0 (0.00%) | 66 / 111 (59.46%) *(16/44.1)* |
| `MUSDB18-HQ` *(full studio mixes)* | 150 | 145 (96.67%) | **148 (98.67%)** | 147 (98.00%) | 143 / 150 (95.33%) |
| **Total Round 1B academic clean** | **290** | 285 (98.28%) | **288 (99.31%)** | 147 (50.69%) | 209 / 261 (80.08%) *(16/44.1)* |
| **Hard acoustic / orchestral / vintage CDs** *(15 CDs in R2 `01_ORIGINAL`)* | 222 | **221 (99.55%)** | 219 (98.65%) | 170 (76.58%) | 197 / 222 (88.74%) |

*(Note: on solo acoustic piano in `MAESTRO v3`, LAC classified all `140/140` genuine recordings as `Upsampled` due to natural high-frequency roll-off; similarly, in Round 2 `01_ORIGINAL`, LAC flagged `8/12` acoustic guitar/vocal tracks on Silvio Rodriguez and `28/73` orchestral tracks on Clair Obscur OST as `Upsampled`.)*

### Round 2: 46 verified physical CDs x 16 scenarios (`n = 9,968` FLAC files)

Wall time on `n2-highcpu-32` (`30` workers for FV/auCDtect, `24` workers for
LAC): **FV `17.5` `16.46 min`** (`987.4 s`, `1,833 MB` Peak RSS) vs **LAC
`2.0.5` `62.68 min`** (`3,760.9 s`) vs **FD `2.6.1` `106.81 min`** (`6,408.3 s`)
vs **auCDtect `-m0` `121.10 min`** (`7,266.3 s` over `6,853` eligible 16/44.1
files).

| Scenario (`n = 623` each, 46 CDs) | FV `v4.1.2` (`17.5`) | FD `2.6.1 (+ML)` | LAC `2.0.5` | auCDtect `0.8.2 (-m0)` | Blind holdout (`n = 179`) FV / FD / LAC / AU |
|---|---:|---:|---:|---:|---:|
| `01_ORIGINAL` *(specificity)* | **619 (99.36%)** | 617 (99.04%) | 567 (91.01%) | 588 (94.38%) | **100.0%** / **100.0%** / 99.4% / **100.0%** |
| `02_MP3_128` | **622 (99.84%)** | 585 (93.90%) | 511 (82.02%) | 616 (98.88%) | **99.4%** / 98.3% / 65.9% / **99.4%** |
| `03_MP3_V0` | **620 (99.52%)** | 541 (86.84%) | 62 (9.95%) | 572 (91.81%) | **100.0%** / 97.8% / 0.6% / 90.5% |
| `04_MP3_320` | **622 (99.84%)** | 520 (83.47%) | 57 (9.15%) | 592 (95.02%) | **100.0%** / 97.2% / 0.6% / 98.9% |
| `05_MP3_320_FULLBAND` | **622 (99.84%)** | 520 (83.47%) | 57 (9.15%) | 592 (95.02%) | **100.0%** / 97.2% / 0.6% / 98.9% |
| `06_AAC_128` | **623 (100.00%)** | 616 (98.88%) | 465 (74.64%) | 618 (99.20%) | **100.0%** / **100.0%** / 54.7% / 99.4% |
| `07_AAC_256` | **622 (99.84%)** | 621 (99.68%) | 57 (9.15%) | 501 (80.42%) | **100.0%** / **100.0%** / 1.1% / 80.4% |
| `10_VORBIS_Q8` | **623 (100.00%)** | 611 (98.07%) | 55 (8.83%) | 615 (98.72%) | **100.0%** / **100.0%** / 0.6% / 98.9% |
| `11_VORBIS_Q9_FULL` | **621 (99.68%)** | 603 (96.79%) | 55 (8.83%) | 568 (91.17%) | **100.0%** / 99.4% / 0.6% / 82.7% |
| `12_OPUS_128_44K` | **615 (98.72%)** | 593 (95.18%) | 54 (8.67%) | 460 (73.84%) | 99.4% / **100.0%** / 0.6% / 72.1% |
| `13_OPUS_160_48K` | **620 (99.52%)** | 572 (91.81%) | 477 (76.57%) | N/A *(16/44.1 only)* | **100.0%** / 99.4% / 56.4% / N/A |
| `14_WMA_192` | **622 (99.84%)** | 421 (67.58%) | 127 (20.39%) | 618 (99.20%) | **100.0%** / 71.5% / 1.1% / **100.0%** |
| `15_FALSO_24B_CEROS` | **623 (100.00%)** | **623 (100.00%)** | **623 (100.00%)** | N/A *(16/44.1 only)* | **100.0%** / **100.0%** / **100.0%** / N/A |
| `16_FALSO_24B_PEINE` *(gain comb)* | **623 (100.00%)** | 3 (0.48%) | 0 (0.00%) | N/A *(16/44.1 only)* | **100.0%** / 0.0% / 0.0% / N/A |
| `17_FALSO_24B_DITHER` *(micro-dither)* | **623 (100.00%)** | 2 (0.32%) | 0 (0.00%) | N/A *(16/44.1 only)* | **100.0%** / 0.0% / 0.0% / N/A |
| `18_UPSCALE_96K_24B` | **623 (100.00%)** | 439 (70.47%) | 327 (52.49%) | N/A *(16/44.1 only)* | **100.0%** / 69.3% / 25.1% / N/A |
| **TOTAL FAKES (`02-18`, `n = 9,345`)** | **9,324 (99.78%)** | 7,270 (77.80%) | 2,927 (31.32%) | 5,752 / 6,230 (92.33%) *(16/44.1)* | **99.93%** / 82.01% / 20.52% / 92.12% |

*(On `auCDtect -m0` in Round 2, `231` tracks exited with `rc=0` inconclusive verdicts, concentrated in `07_AAC_256` [`89`] and `12_OPUS_128_44K` [`62`], with `0` timeouts.)*

### Round 3: Separate modern surgical split (15 blind holdout CDs x 5 codecs, `n = 895`)

To test modern high-bitrate and SBR streaming codecs without modifying the
frozen `11,508`-track parity set, 5 additional scenarios were generated from the
`179` blind-holdout CD originals (`n = 895` tracks; FLAC Detective `2.6.1` was
not re-run on this new split):

| Scenario (`n = 179` each) | Codec / Format | FV `v4.1.2` (`17.5`) | LAC `2.0.5` | auCDtect `0.8.2 (-m0)` |
|---|---|---:|---:|---:|
| `R3_OPUS_256_48K` | `libopus 256k`, 16/48 | **179 (100.00%)** | 137 (76.54%) | N/A *(48 kHz)* |
| `R3_OPUS_320_48K` | `libopus 320k`, 16/48 | **179 (100.00%)** | 150 (83.80%) | N/A *(48 kHz)* |
| `R3_AAC_320_FULLBAND` | `aac 320k -cutoff 22000`, 16/44.1 | **178 (99.44%)** | 1 (0.56%) | 0 (0.00%) |
| `R3_HE_AAC_64_SBR` | `fdkaac` HE-AAC v1 SBR (`-p 5 -b 64000`), 16/44.1 | **179 (100.00%)** | 1 (0.56%) | 109 (60.89%) |
| `R3_AC3_384_48K` | `ac3 384k`, 16/48 | **179 (100.00%)** | 168 (93.85%) | N/A *(48 kHz)* |
| **TOTAL Round 3 (`n = 895`)** | **All 5 modern codecs** | **894 / 895 (99.89%, 95% CI 99.37% to 99.98%)** | 457 / 895 (51.06%) | 109 / 358 (30.45%) *(16/44.1)* |
| **Wall time / Peak RSS** | `n2-highcpu-32` | **1.57 min** (`1.37 GB` RSS) | 5.81 min | 14.65 min *(358 eligible)* |

---

## Stratified 5-Engine Sample including Fakin' The Funk (`n = 180` unique tracks)

Because **Fakin' The Funk (FTF)** is a closed-source GUI-only desktop
application with a per-batch limit in its free edition, it was evaluated
separately on Windows with **default factory settings** across **2 disjoint
stratified batches** (`80` + `100` = **`180` unique tracks**, `0` overlap:
`40` authentic clean controls and `140` fakes spanning all **33 scenarios** of
Rounds 1A, 1B, 2 blind holdout, and 3) and cross-referenced 1-to-1 against the
exact per-track verdicts of the other four engines.

**Transparent FTF verdict mapping:**
- `Estado = 1` (red thumb, `real_bitrate < bitrate`): **FAKE**.
- `Estado = 0`: **CLEAN**.
- `Estado = 2` (`13` tracks in batch 2, all fakes, every one having intact
  `STREAMINFO MD5` and `real_bitrate == bitrate`, flagged by FTF solely for
  clipping `>= 15` samples): **not counted as a fake detection** under strict
  mapping. Under a generous interpretation counting all `13` clipping warnings
  as fake detections, FTF reaches TPR **`66.43%`** (`93/140`, 95% CI `58.26%
  to 73.72%`), TNR `77.50%` (`31/40`), Balanced Accuracy `71.96%`, and Macro F1
  `64.70%`.

### 5-Engine summary on the stratified `n = 180` sample

| Engine | Scope | TPR / Recall (Wilson 95% CI) | TNR / Specificity (Wilson 95% CI) | FPR | Balanced Acc | Macro F1 |
|---|---:|---:|---:|---:|---:|---:|
| **FLAC VERIFIER `v4.1.2` (`17.5`)** | `180` (`40` clean / `140` fake) | **97.86%** *(93.89% to 99.27%)* | **100.00%** *(91.24% to 100.00%)* | **0.00%** | **98.93%** | **97.65%** |
| **FLAC Detective `2.6.1 (+ML)`** | `155` *(R1+R2 overlap)* | 68.70% *(59.73% to 76.45%)* | **100.00%** *(91.24% to 100.00%)* | **0.00%** | 84.35% | 75.20% |
| **auCDtect `0.8.2 (-m0)`** *(strict)* | `116` *(16/44.1 only)* | 72.84% *(62.28% to 81.33%)* | 88.57% *(74.05% to 95.46%)* | 11.43% | 80.71% | 76.20% |
| **Fakin' The Funk** *(default, strict)* | `180` (`40` clean / `140` fake) | 57.14% *(48.86% to 65.04%)* | 77.50% *(62.50% to 87.68%)* | 22.50% | 67.32% | 58.60% |
| **Lossless Audio Checker (`LAC 2.0.5`)** | `180` (`40` clean / `140` fake) | 42.86% *(34.96% to 51.14%)* | 65.00% *(49.51% to 77.87%)* | 35.00% | 53.93% | 45.85% |

*(On the exact `n = 155` R1+R2 overlap where FLAC Detective was evaluated, FV `17.5` achieved TPR `97.39%` / TNR `100.00%` / Balanced Acc `98.70%` / Macro F1 `97.53%`, vs FTF strict `54.78%` / `77.50%` / `66.14%` and LAC `40.87%` / `65.00%` / `52.93%`. For auCDtect excluding 1 inconclusive track [`n = 115`], TPR was `73.75%`, Balanced Acc `81.16%`, and Macro F1 `76.89%`.)*

### Per-family breakdown on the stratified `n = 180` sample

| Family | `n` | FV `v4.1.2` (`17.5`) | FD `2.6.1 (+ML)` | FTF *(strict)* | LAC `2.0.5` | auCDtect `0.8.2 (-m0)` |
|---|---:|---:|---:|---:|---:|---:|
| **Clean controls** *(specificity)* | 40 | **40 / 40 (100.0%)** | **40 / 40 (100.0%)** | 31 / 40 (77.5%) | 26 / 40 (65.0%) | 31 / 35 (88.6%) *(16/44.1)* |
| **Classic Lossy (Round 2)** | 61 | **61 / 61 (100.0%)** | 60 / 61 (98.4%) | 41 / 61 (67.2%)* | 11 / 61 (18.0%) | 50 / 55 (90.9%) *(16/44.1)* |
| **Modern Lossy (Round 3)** | 25 | **25 / 25 (100.0%)** | N/A *(not in frozen baseline)* | 17 / 25 (68.0%)* | 13 / 25 (52.0%) | 3 / 10 (30.0%) *(16/44.1)* |
| **Fake 24-bit** *(0-pad, comb, dither)* | 16 | **16 / 16 (100.0%)** | 5 / 16 (31.2%) | 0 / 16 (0.0%) | 5 / 16 (31.2%) | N/A *(16/44.1 only)* |
| **Fake Hi-Res 96k** | 6 | **6 / 6 (100.0%)** | 5 / 6 (83.3%) | 2 / 6 (33.3%) | 3 / 6 (50.0%) | N/A *(16/44.1 only)* |
| **AI / Neural attacks** | 32 | **29 / 32 (90.6%)** | 9 / 32 (28.1%) | 20 / 32 (62.5%) | 28 / 32 (87.5%)** | 6 / 16 (37.5%) *(16/44.1)* |

*\*Under the generous FTF clipping-warning interpretation, Classic Lossy rises from `41/61 (67.2%)` to `51/61 (83.6%)` and Modern Lossy rises from `17/25 (68.0%)` to `20/25 (80.0%)`; Fake 24-bit (`0/16`), Fake Hi-Res 96k (`2/6`), AI/Neural (`20/32`), and Clean (`31/40`) remain unchanged. FTF caught `6/6` MP3 320/Fullband and `5/5` Opus 256 & AC-3 384, but missed `5/5` AAC 320 Fullband, `9/11` Vorbis Q8/Q9, `4/4` NovaSR, and all `16/16` Fake 24-bit containers.*
*\*\*LAC's `28/32` figure on the small AI subset reflects over-representation of solo-piano MAESTRO clips, which LAC labels `Upsampled` even when clean (`0/7` clean MAESTRO tracks passed in this sample, `0/140` in Round 1B).*

---

## Where each tool excels

Each tool reflects different engineering priorities and trade-offs:

- **FLAC Detective (`2.6.1 +ML`)**: strong choice for a **multi-format Python
  ecosystem scanner with conservative false-positive tuning**. It achieved the
  highest overall clean specificity (`98.80%` global TNR vs `98.11%` for FV,
  including `97.60%` vs `94.80%` on short 20-second Round 1A clips and `98.67%`
  vs `96.67%` on `MUSDB18-HQ`), natively scans FLAC/WAV/ALAC/APE/Musepack,
  integrates with `beets` and Docker, and includes a FLAC stream repair utility.
- **auCDtect (`0.8.2 -m0`)**: still effective on **classic Red Book `16/44.1` CD
  lossy transcodes** (`98.9%` MP3 128, `95.0%` MP3 320, `99.2%` AAC 128 & WMA
  192, `98.7%` Vorbis Q8, and `100.0%` specificity on the 179-track blind CD
  holdout). Its limits are architectural: `16/44.1` only (`3,772` files `N/A`),
  low recall on neural/AI (`7.4%`) and modern AAC 320 fullband (`0.0%`), `255`
  inconclusive verdicts, and slow execution in `-m0` mode (`134.15 min` on
  `7,736` tracks).
- **Fakin' The Funk**: fast, convenient **Windows batch GUI** with visual cutoff
  estimation and clipping diagnostics; caught `100%` of MP3 320/Fullband, Opus
  256, and AC-3 384 in the stratified sample, but relies heavily on frequency
  cutoffs (missing `0/16` Fake 24-bit containers, `0/5` AAC 320 fullband, and
  recording `22.5%` FPR on clean controls at default settings).
- **Lossless Audio Checker (`LAC 2.0.5`)**: lightweight native CLI that caught
  `100%` of zero-padded 16-in-24 (`15_FALSO_24B_CEROS`) and `82%` of MP3 128,
  but missed > 90% of high-bitrate MP3/AAC/Vorbis/Opus transcodes and produced
  high false-positive rates on acoustic/orchestral recordings (`0/140` on
  `MAESTRO v3`).
- **FLAC VERIFIER (`v4.1.2` / `v4.1.4`)**: built for **high-recall pure-Rust
  forensics across modern fullband codecs, AI/neural upscales, and 24-bit/Hi-Res
  containers with zero ML weights, bounded streaming RAM, and bit-exact
  `STREAMINFO MD5` checks**. Across `11,508` frozen tracks it led in Balanced
  Accuracy (`98.84%`), Macro F1 (`98.41%`), total speed (`18.38 min`), and
  memory discipline (`1.83 GB` peak RSS, `0` OOM), while scoring `99.89%`
  (`894/895`) on Round 3 modern codecs and `99.55%` specificity on hard
  acoustic/orchestral/vintage CDs.

---

## How repository statistics were measured

Repository metrics for FLAC Detective (`v2.6.0`, commit `52c51a5`) were measured
on **2026-11-10** with:

```bash
git clone --depth 5 https://github.com/Guillain-RDCDE/FLAC_Detective
cd FLAC_Detective
git log -1 --pretty="%h %ad" --date=short      # 52c51a5 2026-11-02 (v2.6.0)

# Capability greps over FLAC_Detective/src:
grep -ril 'md5\|streaminfo' src --include='*.py' | wc -l                         # 0
grep -ril '\bpdf\b'         src --include='*.py' | wc -l                         # 0
grep -ril 'dsd\|scarlet'    src --include='*.py' | wc -l                         # 0
grep -ril '\blsb\b\|low.bits\|trailing.zero\|padded_depth\|bit_depth' src --include='*.py' | wc -l  # 17

# Code and test counts in FLAC_Detective:
find src -name '*.py' | wc -l                                                    # 89
find src -name '*.py' -exec cat {} + | wc -l                                     # 18873
find tests -name 'test_*.py' | wc -l                                             # 82
grep -rE '^\s*def test_' tests | wc -l                                           # 772
```

FLAC Detective is MIT licensed; FLAC VERIFIER is licensed under GNU AGPLv3+ (`AGPL-3.0-or-later`).

<!-- BENCHMARK:START -->
## Validation benchmark (real `ffmpeg` codecs + adversarial DSP, n = 340)

Generated by `tests/benchmark_validacion.py` (fixed seed `2026`, engine `17.3`):
- **140 authentic controls** across 14 families: CD 16/44.1, Studio 24/48, Hi-Res analogue 24/96, Hi-Res ultrasonic 24/192, DSD64 24/88.2, DSD128 24/192, Acoustic 18 kHz, Solo low-centroid (<15 kHz), Vintage 1950s archival tape (<14 kHz), Vinyl / Cassette / Dense polyphonic synth transfers, Stationary electronic synth drones & genuine 32-bit `PCM_32` masters, Genuine 24/44.1 warm high-DR studio masters, Clean solo piano (5.8-10.2 kHz discrete harmonics with TPDF & noise-shaped dither), and Percussive beat-locked studio mixes.
- **200 fake & adversarial tracks** across 27 families: MP3 (`libmp3lame` 128k / V0 / 320k fullband `-cutoff 22050`, `libshine` 320k), MP2 384k, AAC-LC (128k / 320k fullband `-cutoff 22000`, MediaFoundation 192k), Vorbis (`-q4`, `-q9` 320k fullband, plus 2 unconstrained `-q10` ~500k boundary probes), Opus (96k / 256k fullband `CELT-960`), WMAv2 192k, AC-3 & E-AC-3 16-bit (`MDCT-512`), Hi-Res 96 kHz transcodes masked with ultrasonic hiss, Fractional-delay (`+0.25`/`+0.50` sample) laundered AAC 320 & MP3 320 fullband (`P1-1`), Neural vocoder SR comb & AI-spliced `MDCT-1024` (44.1/48/96k), Time-domain spectral-folding BWE & dark solo-piano seamless SBR (44.1/48/96k), Seamless HE-AAC QMF SBR (0 dB notch at 44.1 & 96 kHz), Musepack SV7/SV8 `PQMF-32`, Vintage 1950s->MP3 transcodes, Sinc/Aliasing upscales, 24-bit zero-pad / gain-comb / boundary micro-dither / noise-shaped 16-in-24 dither, and MPEG-4 AAC `KBD-1024` asymmetric stereo & 16-in-32 container bloat.

| Ground truth | Detected as fake | Detected as authentic |
|---|---:|---:|
| Fake (n = 200) | **TP = 200** | FN = 0 |
| Authentic (n = 140) | FP = 0 | **TN = 140** |

| Metric | Value | Wilson 95% CI |
|---|---:|---:|
| Sensitivity (TPR) | **100.0%** | 98.1% - 100.0% |
| Specificity (TNR) | **100.0%** | 97.3% - 100.0% |

Acceptance criterion: sensitivity >= 95% and specificity >= 95% - **PASS**.

### Album coherence (batch, addition A)

A second batch runs through `analyze_files`: 8 homogeneous GENUINE tracks and
1 acoustic low-ceiling track in the same directory. The acoustic track must be
raised to PROBABLY LOSSLESS with `coherencia_album = true`:

**PASS**

<!-- BENCHMARK:END -->
