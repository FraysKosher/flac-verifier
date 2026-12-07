# Forensic Tool Comparison & Mega-Arena 2.0 Evaluation

This page compares **FLAC VERIFIER** against the primary lossless verification
tools used in audio archiving and library auditing:
**[FLAC Detective](https://github.com/Guillain-RDCDE/FLAC_Detective)**,
**Lossless Audio Checker (LAC)**, **auCDtect**, and **Fakin' The Funk (FTF)**.

It reports:
1. A **4-engine CLI evaluation (Mega-Arena 2.0)** over **`n = 10,885` unique
   frozen real FLAC files** on Google Cloud (`n2-highcpu-32`, 32 vCPUs, 32 GB
   RAM, Linux `x86_64`), deduplicated from the `11,508`-file archive after
   auditing an FFmpeg `libmp3lame` cutoff clamping bug (detailed below).
2. A complete **Round 3 modern surgical split (`n = 1,074` blind-holdout
   transcodes across 6 scenarios)** evaluated across **all 4 CLI engines**,
   including genuine fullband MP3 320 (`lame --lowpass -1 -b 320`), Opus
   256/320, AAC 320 fullband, real Fraunhofer HE-AAC v1 SBR, and AC-3 384.
3. The exact **Engine `17.3` -> Engine `17.5` (`v4.1.2`) -> Engine `17.6` (`v4.2.1`)**
   efficiency progression across the same frozen corpus (preserving identical
   `n = 10,885` Balanced Accuracy while cutting Mega-Arena wall time from
   `19.73 min` to `18.38 min` to **`11.87 min` / `16.15 trk/s`**).
4. A dedicated **Stratified 5-Engine Sample (`n = 174` unique tracks across all
   32 unique scenarios)** adding **Fakin' The Funk** (Windows free edition,
   default factory settings) with **100% overlap across all 4 full-format
   engines** (zero missing Round 3 gap for FLAC Detective).

All copyrighted commercial recordings remain private off-repository; every metric
below is computed directly from the archived evaluation parquets and manifests. For
the longitudinal evolution of FLAC VERIFIER itself across 12 releases from `Engine
9.0` (Python) to `Engine 17.6` (Pure Rust) over `5,299` evaluation files, see
[`docs/EVOLUTION.md`](EVOLUTION.md).

---

## Side by side: FLAC VERIFIER vs FLAC Detective

| Dimension | FLAC Detective (`v2.6.0` / `v2.6.1`) | FLAC VERIFIER (`v4.1.2` accuracy / `v4.2.1` timed / `v4.2.2` current, `Engine 17.6` unchanged) |
|---|---|---|
| **Primary shape** | Python library + CLI + `beets` plugin + optional PySide6 GUI | Tri-OS Tauri v2 Desktop Studio (Windows, macOS Universal, Linux, ~15 MB single binary), ~2.7 MB standalone CLI (`flac-verifier-rs`, glibc + static `musl`), and ~391 KB gzip local WebAssembly SIMD128 web app |
| **Installation** | `pip install flac-detective` (`[gui]`, `[ml]`, `[beets]`), Docker (`amd64`/`arm64`), built-in `--update` | Windows per-user Inno Setup installer (~14 MB, SHA-256 verified 1-click updates), Portable Windows ZIP, macOS Universal `.dmg` (CI-built, unsigned), Linux `.AppImage` / `.deb` (CI-built, unsigned), Multi-OS CLI, or local browser app |
| **Desktop & library UX** | Windows Explorer right-click menu (`--install-context-menu`), optional PySide6 GUI | Multi-root SQLite WAL library (zero-rescan v3.0.x upgrade), incremental rescans, Grid/List views, global forensic filters, `Ctrl+K` Command Palette, native drag-and-drop Quick Drop, offline spectrogram & cover cache, sanitized Diagnostic JSON reporting, live Dark/Light theme |
| **Input formats** | FLAC (8/16/24/32-bit via `ffmpeg`), WAV, ALAC (`.m4a`), APE (`.ape`), Musepack | FLAC (native 8/16/24/32-bit RFC 9639 without `ffmpeg`, CD and Hi-Res up to 192 kHz) |
| **Bit-exact integrity (`STREAMINFO MD5`)** | Not checked (`0` matches in `v2.6.0` `src/`); offers a separate FLAC stream repair tool (`flac_detective.repair`) | Reconstructs decoded PCM bytes and verifies the 128-bit `STREAMINFO MD5` in the same pass; mismatch is a hard error outside scoring |
| **Transcode & AI forensics** | 18 rules across independent evidence families: spectral cliff, MP3/Vorbis/Opus MDCT frame-alignment grids, HE-AAC QMF phase coherence (`Rule 17`), Side-channel step (`Rule 18`), plus optional stereo PyTorch CNN (`Rule 12`) | Deterministic pure-Rust DSP (runtime `AVX2`, `aarch64 NEON`, and `WASM SIMD128`, zero ML weights): lapped-transform & subband lattice inversion (MP3 `PQMF-576`, Vorbis/AAC `MDCT-1024` KBD α=4, WMAv2 `MDCT-2048`, AC-3/E-AC-3 `MDCT-512`, Musepack `PQMF-32`, Opus `CELT-960`, plus Hi-Res decimation bridge), neural vocoder comb/phase & 2D spectral-folding BWE detectors, seamless QMF SBR (44.1-192 kHz), stereo phase coupling, and sustained-drone stationarity guard |
| **24-bit & Hi-Res upscale forensics** | Separate `hires_verdict` axis (`GENUINE_HIRES`, `UPSAMPLED`, `PADDED_DEPTH`): trailing-zero bit check across 8 windows + Welch cliff at `22.05/24/44.1/48 kHz` above a `-70 dB` void | Full-stream 24-bit/32-bit LSB & modulo-256 audit (zero-padding, gain-scaling comb, boundary micro-dither, quiet-block noise-shaped 16-in-24, DoP markers), Nyquist brickwall & aliasing-mirror checks, DSD64/Scarlet/DSD128 ramp recognition, and smooth vintage/analogue roll-off protection (`Engine 17.6` in `v4.1.4`–`v4.2.1` adds continuous 24-bit analog tape floor calibration on top of `Engine 17.5`) |
| **Album-level context** | Per-file independent evaluation | Tag-aware album-level master coherence (standard, pure-acoustic clean quorum, and Hi-Res brickwall quorum), plus natural numeric track ordering |
| **Verdict model** | Two axes: transcode (`AUTHENTIC` / `WARNING` / `SUSPICIOUS` / `FAKE_CERTAIN`, 0-150 pts, conviction requires 2 evidence families) + `hires_verdict` | Single unified verdict (`GENUINE LOSSLESS` / `PROBABLY LOSSLESS` / `SUSPICIOUS` / `PROBABLE UPSCALE` / `indeterminate`); `PROBABLE UPSCALE` requires multi-family corroboration or deterministic filterbank/cutoff/bit-depth proof |
| **Reports & spectrograms** | Text, CSV, JSON and self-contained HTML triage report with spectrum curves | Interactive `720x320` Magma Canvas Inspector & Lightbox (`-130..0 dBFS`, `Full`/`Upper` zoom, forensic markers), matching full-track pure-Rust archival PDF 1.4 report, CSV/JSON audit exports, and NDJSON stream |
| **Parallelism & memory** | Process pool (`cli/pool.py`) and in-run audio cache (loads full tracks in RAM; OOM observed at 24 workers on 32 GB RAM) | Bounded-memory single-pass planar streaming LPT thread pool (**1,833 MiB** peak RSS at 30 threads in `v4.1.2` on Ubuntu 22.04; **1,991 MiB** in `v4.2.1` on Debian 12, `-35.5%` vs `3,089 MiB` for `v4.0.0` on Debian 12; **0 OOM**) + isolated per-track JSON cache & SQLite WAL index |
| **Throughput (32 vCPUs)** | `1.68 trk/s` (`114.07 min` on `11,508` tracks; `1.86 trk/s` on R3) | **`16.15 trk/s`** (`11.87 min` on `11,508` tracks in `v4.2.1`: **9.61x** faster than FD / **10.05x** in R2, **6.03x** faster than LAC, **16.8x** higher per-track throughput than auCDtect `-m0`, **+54.7%** vs `v4.1.2`'s `10.44 trk/s`) |
| **Licence** | MIT | AGPL-3.0-or-later |

---

## Mega-Arena 2.0: 4-Engine Forensic Evaluation (`n = 10,885` unique frozen FLACs + `n = 1,074` Round 3)

### Experimental protocol, deduplication audit & binary mapping

All CLI engines were evaluated sequentially (never sharing CPU/RAM) on Google
Cloud **`n2-highcpu-32`** (32 vCPUs, Intel Xeon @ 2.80 GHz, 32 GB RAM, Ubuntu
22.04 LTS `x86_64`, Linux `6.8.0-1074-gcp`):

- **Deduplication audit (`04_MP3_320` vs `05_MP3_320_FULLBAND`):** The original
  Mega-Arena archive contained `11,508` tracks including both `04_MP3_320`
  (`ffmpeg -c:a libmp3lame -b:a 320k`) and `05_MP3_320_FULLBAND`
  (`ffmpeg -c:a libmp3lame -b:a 320k -cutoff 22050`). Post-run audit proved that
  FFmpeg's `libmp3lame` wrapper silently ignores `-cutoff 22050` at 320 kbps
  (producing bit-for-bit identical MP3 streams with median ceiling `19,972 Hz`
  on all `623/623` tracks). To eliminate double-counting, `05_MP3_320_FULLBAND`
  (`623` tracks) is **removed from all primary Mega-Arena 2.0 accuracy tables**,
  yielding **`n = 10,885` unique tracks** (`9,722` unique fakes + `1,163` clean
  controls). Genuine fullband MP3 320 (`lame --lowpass -1 -b 320`, verified
  distinct SHA-256 and median ceiling `21,189 Hz`, max `22,050 Hz`) was newly
  generated on all `179` blind-holdout tracks and evaluated across all 4 CLI
  engines in **Round 3** (`R3_MP3_320_LAME_FULLBAND`). Wall times (`18.38 min`,
  `114.07 min`, `71.69 min`, `134.15 min`) reflect the original full-archive
  timed runs, so **per-track throughput (`trk/s`)** is reported alongside wall
  time for exact comparison.
- **Development vs blind holdout disclosure:** Round 1A (`1,250` neural clips)
  and Round 1B (`290` academic clean tracks) are frozen external/test splits.
  In Round 2 (`46` physical CDs), `31` CDs were available during prior engine
  development/calibration for FLAC VERIFIER while `15` CDs (`179` tracks per
  scenario, `2,685` unique tracks across 15 unique scenarios) were held out as
  a strict **blind holdout** (and the competing tools ran 100% blind on all 46
  CDs). FLAC VERIFIER's accuracy on the blind holdout (`100.00%` clean TNR /
  `99.92%` fake TPR) was slightly higher than on the full 46-CD set (`99.36%` /
  `99.77%`), confirming absence of overfitting.
- **Album coherence disclosure:** In Round 2, FLAC VERIFIER's primary rows
  include its default album-coherence pass (`--phase2-coherence`), while the
  other three tools evaluate each file independently. Both `+coherence` and
  `standalone` rows are reported in the executive table below; across all
  `10,885` unique tracks, album coherence added `+7 TP` and `+6 TN`
  (`+0.30 pp` Balanced Accuracy: `98.83%` vs `98.53%` standalone).
- **Version parity & `v4.2.1` timed re-run note:** The canonical deduplicated
  `n = 10,885` accuracy tables below keep the frozen Ubuntu 22.04 (`ffmpeg 4.4.2`)
  evaluation from **FLAC VERIFIER `v4.1.2` (`Engine 17.5`, commit `7374109`)** so
  all 4 CLI engines share identical FFmpeg-generated Round 2 transcodes. Release
  **`v4.2.1`** (`Engine 17.6`, preserved unchanged in current release **`v4.2.2`**)
  keeps `Engine 17.6` bit-for-bit across
  `8,407` real local tracks (`0` verdict, score, finding-code, MD5, or AccurateRip
  diffs vs `v4.2.0`) and was timed standalone over the full `11,508`-track archive
  on identical `n2-highcpu-32` Cascade Lake hardware (Debian 12, `pd-ssd`, same
  `24w`/`30w` worker counts), finishing in **`11.87 min` (`712.5 s`, `16.15 trk/s`)**
  with **`1,991 MiB`** Peak RSS (`-35.5%` vs `3,089 MiB` for `v4.0.0` `17.3` on
  the same Debian 12 OS/glibc). *(In that Debian 12 run, `14_WMA_192` scored
  `621/623` (matching `17.3` on Debian 12) versus `622/623` on Ubuntu 22.04 due
  to `ffmpeg 5.1` vs `4.4.2` `wmav2` encoder differences; therefore the canonical
  `n = 10,885` accuracy columns below remain on the unified Ubuntu 22.04 `ffmpeg 4.4.2`
  dataset.)*
- **Explicit binary verdict mapping (all 5 engines):**
  - **FLAC VERIFIER `v4.1.2` (`Engine 17.5`)**: `GENUINE LOSSLESS`,
    `PROBABLY LOSSLESS` -> `CLEAN`; `PROBABLE UPSCALE`, `SUSPICIOUS` -> `FAKE`;
    `indeterminate` / read error -> `ERROR` (`0` observed).
  - **FLAC Detective `2.6.1 (+ML)`**: `AUTHENTIC` with `hires_verdict` not in
    `{PADDED_DEPTH, UPSAMPLED}` -> `CLEAN`; `WARNING`, `SUSPICIOUS`,
    `FAKE_CERTAIN`, or `hires_verdict` in `{PADDED_DEPTH, UPSAMPLED}` -> `FAKE`;
    `NOT_ASSESSED` (`7` tracks in Round 2) counted as miss/error.
  - **Lossless Audio Checker (`LAC 2.0.5`)**: native Linux `x86_64` CLI (`24`
    workers, FLAC decoded via `flac -d -s` to native bit-depth/SR WAV in
    `/dev/shm`). `Clean` -> `CLEAN`; `Transcoded`, `Upsampled`, `Upscaled` ->
    `FAKE` (`0` runtime errors).
  - **auCDtect `0.8.2` (`-m0`)**: native Linux static 32-bit ELF (Gentoo
    Portage verified archive) at `-m0` maximum-accuracy mode (`24/30` workers,
    canonical `16/44.1` WAV in `/dev/shm`). `CDDA` -> `CLEAN`; `MPEG` -> `FAKE`.
    All non-`16/44.1` formats (`3,772` files across the corpus) are excluded as
    `N/A (16/44.1 only)`. Both `decided` (excluding inconclusive `rc=0` and
    timeouts `> 240 s`) and `strict` (counting them as misses) metrics are
    reported.
  - **Fakin' The Funk** *(stratified sample only)*: `Status = 1` (red thumb,
    `real_bitrate < bitrate`) -> `FAKE`; `Status = 0` -> `CLEAN`; `Status = 2`
    (clipping-only warning with `real_bitrate == bitrate`) -> not counted as
    fake under strict mapping, with a generous-interpretation footnote provided.

### Engine `17.3` (`v4.0.0`) -> `17.5` (`v4.1.2`) -> `17.6` (`v4.2.1`) evolution (`n = 10,885` unique tracks)

Re-running the frozen corpus confirms that `v4.1.2` (`Engine 17.5`) preserved
`98.83%` Balanced Accuracy across `n = 10,885` unique tracks while cutting Peak
RSS and runtime, and **`v4.2.1` (`Engine 17.6`)** cut total timed archive wall
time from `18.38 min` to **`11.87 min` (`16.15 trk/s`, `+54.7%` vs `v4.1.2`,
`1.66x` vs `v4.0.0`)** while preserving identical Round 1A/1B/2 accuracy on the
frozen GCS splits:

| Scope (`n = 10,885` unique tracks) | FV Rust `v4.0.0` (`17.3`, Debian 12) | FV Rust `v4.1.2` (`17.5`, Ubuntu 22.04) | FV Rust `v4.2.1` (`17.6`, Debian 12) |
|---|---:|---:|---:|
| **Round 1A: Blind AI / neural (`n = 1,000`)** | 978 / 1,000 (97.80%) | 976 / 1,000 (97.60%) | **976 / 1,000 (97.60%)** |
| **Round 1A: Clean 20 s controls (`n = 250`)** | 237 / 250 (94.80%) | 237 / 250 (94.80%) | **237 / 250 (94.80%)** |
| **Round 1B: Full-length academic clean (`n = 290`)** | 285 / 290 (98.28%) | 285 / 290 (98.28%) | **285 / 290 (98.28%)** |
| **Round 2: `01_ORIGINAL` (`n = 623`)** | 619 / 623 (99.36%) | 619 / 623 (99.36%) | **619 / 623 (99.36%)** |
| **Round 2: Unique fakes (`14` scenarios, `n = 8,722`)** | 8,701 / 8,722 (99.76%) | **8,702 / 8,722 (99.77%)** | 8,701 / 8,722 (99.76%) *(Debian `ffmpeg 5.1` `wmav2`)* |
| **Round 1A wall time (`1,250` files, 24w)** | 75.0 s | 70.6 s | **44.3 s (`1.69x` vs `17.3`)** |
| **Round 1B wall time (`290` files, 24w)** | 45.9 s | 44.6 s | **30.3 s (`1.51x` vs `17.3`)** |
| **Round 2 wall time (`9,968` files, 30w)** | 17.72 min (`1,063.2 s`) | 16.46 min (`987.6 s`) | **10.63 min (`637.9 s`, `1.67x` vs `17.3`)** |
| **Timed archive total (`11,508` files, 32 vCPUs)** | 19.73 min (`9.72 trk/s`) | 18.38 min (`10.44 trk/s`) | **11.87 min (`16.15 trk/s`, `+54.7%` vs `v4.1.2`)** |
| **Peak RSS RAM (30 workers, `/usr/bin/time -v`)** | `3,089 MiB` *(Debian 12)* | **`1,833 MiB`** *(Ubuntu 22.04)* | **`1,991 MiB`** *(Debian 12: `-35.5%` vs `3,089 MiB`)* |

*OS & Peak RSS provenance note:* All three runs executed on identical Google Cloud `n2-highcpu-32` (`Intel Xeon @ 2.80 GHz`, 32 vCPUs) hardware with `/usr/bin/time -v` (`ru_maxrss`, reported consistently in binary `MiB`). Because glibc arena retention differs slightly between Debian 12 (`glibc 2.36`) and Ubuntu 22.04 (`glibc 2.35`), `v4.2.1`'s `1,991 MiB` is directly comparable to `v4.0.0`'s `3,089 MiB` on the same Debian 12 image (`-1,098 MiB` / `-35.5%`), while tagged releases `v4.0.0` to `v4.1.4` on Ubuntu 22.04 recorded `1,833` to `1,860 MiB` (see [`docs/EVOLUTION.md`](EVOLUTION.md)).

### Executive summary: Full deduplicated corpus (`n = 10,885`: `9,722` fakes + `1,163` clean)

| Engine | Recall / TPR (Wilson 95% CI) | Specificity / TNR (Wilson 95% CI) | FPR | Balanced Acc | Macro F1 | Throughput (timed `11,508` run) | Peak RSS RAM |
|---|---:|---:|---:|---:|---:|---:|---:|
| **FLAC VERIFIER `v4.1.2` acc / `v4.2.1` timed (+coherence)** | **99.55%** *(99.39% to 99.66%)* | 98.11% *(97.15% to 98.75%)* | 1.89% | **98.83%** | **98.42%** | **`16.15 trk/s`** (`11.87 min` `v4.2.1`; `10.44 trk/s` `v4.1.2`) | **`1,833 MiB`** (Ubuntu) / **`1,991 MiB`** (Debian 12, `0` OOM) |
| **FLAC VERIFIER `v4.1.2` acc / `v4.2.1` timed (standalone)** | 99.48% *(99.31% to 99.60%)* | 97.59% *(96.54% to 98.33%)* | 2.41% | 98.53% | 98.12% | `16.15 trk/s` (`11.87 min` `v4.2.1`; `10.44 trk/s` `v4.1.2`) | `1,833 MiB` (Ubuntu) / `1,991 MiB` (Debian 12, `0` OOM) |
| **FLAC Detective `2.6.1 (+ML)`** *(frozen)* | 75.67% *(74.81% to 76.52%)* | **98.80%** *(97.99% to 99.28%)* | **1.20%** | 87.23% | 67.61% | `1.68 trk/s` (`114.07 min`) | OOM @ 24w (16w/12w) |
| **Lossless Audio Checker (`LAC 2.0.5`)** | 32.88% *(31.96% to 33.82%)* | 74.38% *(71.79% to 76.80%)* | 25.62% | 53.63% | 34.30% | `2.68 trk/s` (`71.69 min`) | 0.20 GB proc + `3.77 GB` `/dev/shm` |

*Prevalence & FPR note:* Because this benchmark has an ~8.4:1 fake-to-clean
ratio (`9,722` vs `1,163`), `Macro F1` strongly penalizes false negatives
(causing FLAC Detective's `Macro F1` to drop to `67.61%` despite its `87.23%`
Balanced Accuracy). In mostly clean real-world libraries (95-99% genuine),
**false-positive rate (`FPR`)** is equally critical: FLAC Detective leads on
global FPR (`1.20%` vs `1.89%`), whereas FLAC VERIFIER leads on full-length
physical CDs (`0.64%` vs `0.96%` in `01_ORIGINAL`, as FV's global FPR is driven
mainly by 20-second `clean_soxr_48k` clips). Raw FV `17.5` verdict counts on
`n = 10,885`: `PROBABLE UPSCALE = 9,052`, `SUSPICIOUS = 648`, `GENUINE LOSSLESS
= 786`, `PROBABLY LOSSLESS = 399`, `indeterminate = 0`, `ERROR = 0`. Raw LAC
`2.0.5` labels: `Clean = 7,390`, `Upsampled = 2,812`, `Upscaled = 623`,
`Transcoded = 60`, `ERROR = 0`.

### Fair `16-bit / 44.1 kHz` deduplicated intersection (`n = 7,113`: `6,107` fakes + `1,006` clean)

Restricting all four CLI engines to the exact `7,113` unique Red Book
(`16-bit / 44.1 kHz` stereo) tracks avoids penalizing **`auCDtect 0.8.2 (-m0)`**
for unsupported `48 kHz`, `24-bit`, or `96 kHz` formats (`3,772` files `N/A`):

| Engine (`16/44.1` intersection) | Recall / TPR (Wilson 95% CI) | Specificity / TNR (Wilson 95% CI) | FPR | Balanced Acc | Macro F1 | Scope & Runtime Notes |
|---|---:|---:|---:|---:|---:|---|
| **FLAC VERIFIER `v4.1.2` (`17.5`)** | **99.71%** *(99.53% to 99.81%)* | 98.71% *(97.80% to 99.24%)* | 1.29% | **99.21%** | **99.10%** | `10.44 trk/s`, `0` errors, `0` inconclusive |
| **FLAC Detective `2.6.1 (+ML)`** | 89.52% *(88.73% to 90.26%)* | **99.01%** *(98.18% to 99.46%)* | **0.99%** | 94.26% | 84.89% | Highest TNR (`+0.30 pp` over FV) |
| **auCDtect `0.8.2 (-m0)`** *(decided `n = 6,872`)* | 88.32% *(87.48% to 89.12%)* | 92.31% *(90.48% to 93.81%)* | 7.69% | 90.32% | 81.83% | Excludes `234` inconclusive (`rc=0`) + `7` timeouts `> 240 s` |
| **auCDtect `0.8.2 (-m0)`** *(strict `n = 7,113`)* | 85.10% *(84.18% to 85.97%)* | 90.66% *(88.70% to 92.30%)* | 9.34% | 87.88% | 77.84% | `0.96 trk/s` (**10.9x** lower per-track throughput than FV; `134.15 min` on `7,736` archive tracks), `1.49 GB` proc + `3.92 GB` `/dev/shm` |
| **Lossless Audio Checker (`LAC 2.0.5`)** | 25.45% *(24.37% to 26.55%)* | 81.91% *(79.41% to 84.16%)* | 18.09% | 53.68% | 32.72% | `0` runtime errors; high FPR on acoustic/piano recordings |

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

*(On solo acoustic piano in `MAESTRO v3`, LAC classified all `140/140` genuine
recordings as `Upsampled` due to natural high-frequency roll-off; similarly, in
Round 2 `01_ORIGINAL`, LAC flagged `8/12` acoustic guitar/vocal tracks on Silvio
Rodriguez and `28/73` orchestral tracks on Clair Obscur OST as `Upsampled`.)*

### Round 2: 46 verified physical CDs x 15 unique scenarios (`n = 9,345` unique FLACs)

FV `17.5` figures below include `--phase2-coherence` (net global delta vs
standalone: `+7 TP`, `+6 TN`). Timed archive wall times across the original
`9,968`-file Round 2 batch (`30` workers for FV/auCDtect, `24` for LAC): **FV
`17.5` `16.46 min`** (`1,833 MB` Peak RSS) vs **LAC `2.0.5` `62.68 min`** vs
**FD `2.6.1` `106.81 min`** vs **auCDtect `-m0` `121.10 min`** (16/44.1 only).
*(Internal scenario IDs `08_AAC_MF_256` and `09_` from the Windows local lab
used Windows Media Foundation / Apple QAAC and were not part of the Linux GCP
matrix; `05_MP3_320_FULLBAND` was deduplicated after proving bit-identical to
`04_MP3_320` and replaced by genuine `lame --lowpass -1` in Round 3.)*

| Scenario (`n = 623` each, 46 CDs) | FV `v4.1.2` (`17.5`) | FD `2.6.1 (+ML)` | LAC `2.0.5` | auCDtect `0.8.2 (-m0)` | Blind holdout (`n = 179`) FV / FD / LAC / AU |
|---|---:|---:|---:|---:|---:|
| `Original CD (16/44.1)` *(specificity)* | **619 (99.36%)** | 617 (99.04%) | 567 (91.01%) | 588 (94.38%) | **100.0%** / **100.0%** / 99.4% / **100.0%** |
| `MP3 128k (LAME)` | **622 (99.84%)** | 585 (93.90%) | 511 (82.02%) | 616 (98.88%) | **99.4%** / 98.3% / 65.9% / **99.4%** |
| `MP3 V0 (LAME)` | **620 (99.52%)** | 541 (86.84%) | 62 (9.95%) | 572 (91.81%) | **100.0%** / 97.8% / 0.6% / 90.5% |
| `MP3 320k (LAME default)` | **622 (99.84%)** | 520 (83.47%) | 57 (9.15%) | 592 (95.02%) | **100.0%** / 97.2% / 0.6% / 98.9% |
| `AAC-LC 128k` | **623 (100.00%)** | 616 (98.88%) | 465 (74.64%) | 618 (99.20%) | **100.0%** / **100.0%** / 54.7% / 99.4% |
| `AAC-LC 256k` | **622 (99.84%)** | 621 (99.68%) | 57 (9.15%) | 501 (80.42%) | **100.0%** / **100.0%** / 1.1% / 80.4% |
| `Vorbis -q8` | **623 (100.00%)** | 611 (98.07%) | 55 (8.83%) | 615 (98.72%) | **100.0%** / **100.0%** / 0.6% / 98.9% |
| `Vorbis -q9 (fullband)` | **621 (99.68%)** | 603 (96.79%) | 55 (8.83%) | 568 (91.17%) | **100.0%** / 99.4% / 0.6% / 82.7% |
| `Opus 128k (44.1 kHz)` | **615 (98.72%)** | 593 (95.18%) | 54 (8.67%) | 460 (73.84%) | 99.4% / **100.0%** / 0.6% / 72.1% |
| `Opus 160k (48 kHz)` | **620 (99.52%)** | 572 (91.81%) | 477 (76.57%) | N/A *(16/44.1 only)* | **100.0%** / 99.4% / 56.4% / N/A |
| `WMAv2 192k` | **622 (99.84%)** | 421 (67.58%) | 127 (20.39%) | 618 (99.20%) | **100.0%** / 71.5% / 1.1% / **100.0%** |
| **Subtotal: Classic Lossy Only (`10` scens, `n = 6,230`)** | **6,210 (99.68%)** | 5,683 (91.22%) | 1,920 (30.82%) | 5,160 / 5,607 (92.03%) *(16/44.1)* | **99.89%** / 96.37% / 18.21% / 91.37% |
| `Fake 24-bit (zero-padded)` | **623 (100.00%)** | **623 (100.00%)** | **623 (100.00%)** | N/A *(16/44.1 only)* | **100.0%** / **100.0%** / **100.0%** / N/A |
| `Fake 24-bit (gain-scaled comb)` | **623 (100.00%)** | 3 (0.48%) | 0 (0.00%) | N/A *(16/44.1 only)* | **100.0%** / 0.0% / 0.0% / N/A |
| `Fake 24-bit (boundary micro-dither)` | **623 (100.00%)** | 2 (0.32%) | 0 (0.00%) | N/A *(16/44.1 only)* | **100.0%** / 0.0% / 0.0% / N/A |
| `Fake Hi-Res (44.1 -> 96 kHz / 24-bit)` | **623 (100.00%)** | 439 (70.47%) | 327 (52.49%) | N/A *(16/44.1 only)* | **100.0%** / 69.3% / 25.1% / N/A |
| **Subtotal: Fake 24-bit & 96k (`4` scens, `n = 2,492`)** | **2,492 (100.00%)** | 1,067 (42.82%) | 950 (38.12%) | N/A *(16/44.1 only)* | **100.00%** / 42.32% / 31.28% / N/A |
| **TOTAL UNIQUE FAKES (`14` scens, `n = 8,722`)** | **8,702 (99.77%)** | 6,750 (77.39%) | 2,870 (32.91%) | 5,160 / 5,607 (92.03%) *(16/44.1)* | **99.92%** / 80.93% / 21.95% / 91.37% |

*(Across the `6,230` unique 16/44.1 tracks in Round 2, `auCDtect -m0` returned
`210` `rc=0` inconclusive verdicts, concentrated in `AAC-LC 256k` [`89`] and
`Opus 128k` [`62`], with `0` timeouts.)*

### Round 3: Complete modern surgical split (15 blind holdout CDs x 6 codecs, `n = 1,074`)

All **4 CLI engines** were evaluated on the exact same `1,074` blind-holdout
transcodes (`179` originals x 6 modern codecs), including genuine fullband
**LAME 3.100 MP3 320 (`--lowpass -1 -b 320`)** and real Fraunhofer **HE-AAC v1
SBR (`fdkaac -p 5 -b 64000`)**. Fullband preservation was verified before
scoring: `R3_MP3_320_LAME_FULLBAND` median ceiling `21,189 Hz` (p75 `21,630 Hz`,
max `22,050 Hz`, distinct SHA-256 vs standard `MP3 320k`) and
`R3_AAC_320_FULLBAND` median ceiling `21,361 Hz` (p75 `22,050 Hz`, max
`22,050 Hz`):

| Scenario (`n = 179` each, 15 blind CDs) | Codec / Format | FV `v4.1.2` (`17.5`) | FD `2.6.1 (+ML)` | LAC `2.0.5` | auCDtect `0.8.2 (-m0)` |
|---|---|---:|---:|---:|---:|
| `R3_OPUS_256_48K` | `libopus 256k`, 16/48 | **179 (100.00%)** | 141 (78.77%) | 137 (76.54%) | N/A *(48 kHz)* |
| `R3_OPUS_320_48K` | `libopus 320k`, 16/48 | **179 (100.00%)** | 115 (64.25%) | 150 (83.80%) | N/A *(48 kHz)* |
| `R3_AAC_320_FULLBAND` | `aac 320k -cutoff 22000`, 16/44.1 | 178 (99.44%) | **179 (100.00%)** | 1 (0.56%) | 0 (0.00%) |
| `R3_HE_AAC_64_SBR` | `fdkaac` HE-AAC v1 SBR, 16/44.1 | **179 (100.00%)** | 23 (12.85%) | 1 (0.56%) | 109 (60.89%) |
| `R3_AC3_384_48K` | `ac3 384k`, 16/48 | **179 (100.00%)** | 13 (7.26%) | 168 (93.85%) | N/A *(48 kHz)* |
| `R3_MP3_320_LAME_FULLBAND` | `lame --lowpass -1 -b 320`, 16/44.1 | **179 (100.00%)** | 153 (85.47%)* | 1 (0.56%) | 127 (70.95%) |
| **TOTAL Round 3 (`n = 1,074`)** | **All 6 modern codecs** | **1,073 / 1,074 (99.91%)** *(CI 99.47% to 99.98%)* | 624 / 1,074 (58.10%) *(CI 55.13% to 61.02%)* | 458 / 1,074 (42.64%) *(CI 39.72% to 45.62%)* | 236 / 537 (43.95%) *(16/44.1, CI 39.81% to 48.17%)* |
| **Wall time / Throughput (`n = 1,074`)** | `n2-highcpu-32` | **1.81 min (`9.91 trk/s`)** (`1.37 GB` RSS) | 9.65 min (`1.86 trk/s`, `21.27 GB` tree RSS) | 6.99 min (`2.56 trk/s`) | 17.87 min *(537 tracks, `0.50 trk/s`)* |

*\*Diagnostic breakdown on Round 3 for FLAC Detective `2.6.1 (+ML)`: on
`R3_AAC_320_FULLBAND`, FD achieved `179/179 (100.00%)` (`169` `FAKE_CERTAIN`,
`5` `SUSPICIOUS`, `5` `WARNING`), outperforming FV by 1 track (`178/179`). On
genuine `R3_MP3_320_LAME_FULLBAND`, removing LAME's 20.5 kHz lowpass dropped FD
from `97.21%` (standard MP3 320 on the same 179 blind tracks) to `85.47%`
(`153/179`), with all 153 detections downgraded to `WARNING` (`0`
`FAKE_CERTAIN`/`SUSPICIOUS`) because `Rule8NyquistException` offset
`Rule12MLClassifier`; `auCDtect -m0` similarly dropped from `98.88%` to
`70.95%`, while FV `17.5` stayed at `179/179 (100.00%)` both standalone and with
coherence. On real Fraunhofer `R3_HE_AAC_64_SBR`, FD's `Rule17SBRReplication`
fired on `7/179` tracks (`23/179 = 12.85%` total FD detections).*

---

## Stratified 5-Engine Sample including Fakin' The Funk (`n = 174` unique tracks)

Because **Fakin' The Funk (FTF)** is a closed-source GUI-only desktop
application with a per-batch limit in its free edition, it was evaluated on
Windows with **default factory settings** across **2 disjoint stratified
batches** (`80` + `100` files, deduplicated to **`n = 174` unique tracks** after
removing the `6` duplicate `05_MP3_320_FULLBAND` entries: `40` authentic clean
controls and `134` fakes spanning all **32 unique scenarios** of Rounds 1A, 1B,
2 blind holdout, and 3) and cross-referenced 1-to-1 against all four CLI
engines. With FLAC Detective now evaluated on Round 3, **all four full-format
engines cover the exact same `174` unique tracks with zero coverage gap**.

**Transparent FTF verdict mapping** (exported from Spanish-locale Windows CSV
column `Estado`, mapped here as `Status`):
- `Status = 1` (red thumb, `real_bitrate < bitrate`): **FAKE**.
- `Status = 0`: **CLEAN**.
- `Status = 2` (`13` tracks in batch 2, all fakes, every one having intact
  `STREAMINFO MD5` and `real_bitrate == bitrate`, flagged by FTF solely for
  clipping `>= 15` samples): **not counted as a fake detection** under strict
  mapping. Under a generous interpretation counting all `13` clipping warnings
  as fake detections, FTF reaches TPR **`64.93%`** (`87/134`, 95% CI `56.53%
  to 72.49%`), TNR `77.50%` (`31/40`), Balanced Accuracy `71.21%`, and Macro F1
  `64.10%`.

### 5-Engine summary on the deduplicated `n = 174` stratified sample

| Engine | Scope | TPR / Recall (Wilson 95% CI) | TNR / Specificity (Wilson 95% CI) | FPR | Balanced Acc | Macro F1 |
|---|---:|---:|---:|---:|---:|---:|
| **FLAC VERIFIER `v4.1.2` (`17.5`)** | `174` (`40` clean / `134` fake) | **97.76%** *(93.62% to 99.24%)* | **100.00%** *(91.24% to 100.00%)* | **0.00%** | **98.88%** | **97.63%** |
| **FLAC Detective `2.6.1 (+ML)`** | `174` (`40` clean / `134` fake) | 64.93% *(56.53% to 72.49%)* | **100.00%** *(91.24% to 100.00%)* | **0.00%** | 82.46% | 70.86% |
| **auCDtect `0.8.2 (-m0)`** *(strict)* | `110` *(16/44.1 only)* | 72.00% *(60.96% to 80.90%)* | 88.57% *(74.05% to 95.46%)* | 11.43% | 80.29% | 76.23% |
| **Fakin' The Funk** *(default, strict)* | `174` (`40` clean / `134` fake) | 55.22% *(46.78% to 63.38%)* | 77.50% *(62.50% to 87.68%)* | 22.50% | 66.36% | 57.77% |
| **Lossless Audio Checker (`LAC 2.0.5`)** | `174` (`40` clean / `134` fake) | 44.78% *(36.62% to 53.22%)* | 65.00% *(49.51% to 77.87%)* | 35.00% | 54.89% | 47.42% |

*(For `auCDtect -m0` excluding 1 inconclusive track [`n = 109`], TPR was `72.97%`,
Balanced Accuracy `80.77%`, and Macro F1 `76.96%`.)*

### Per-family breakdown on the deduplicated `n = 174` sample

| Family | `n` | FV `v4.1.2` (`17.5`) | FD `2.6.1 (+ML)` | FTF *(strict)* | LAC `2.0.5` | auCDtect `0.8.2 (-m0)` |
|---|---:|---:|---:|---:|---:|---:|
| **Clean controls** *(specificity)* | 40 | **40 / 40 (100.0%)** | **40 / 40 (100.0%)** | 31 / 40 (77.5%) | 26 / 40 (65.0%) | 31 / 35 (88.6%) *(16/44.1)* |
| **Classic Lossy (Round 2)** | 55 | **55 / 55 (100.0%)** | 54 / 55 (98.2%) | 35 / 55 (63.6%)* | 11 / 55 (20.0%) | 45 / 49 (91.8%) *(16/44.1)* |
| **Modern Lossy (Round 3)** | 25 | **25 / 25 (100.0%)** | 14 / 25 (56.0%) | 17 / 25 (68.0%)* | 13 / 25 (52.0%) | 3 / 10 (30.0%) *(16/44.1)* |
| **Fake 24-bit** *(0-pad, comb, dither)* | 16 | **16 / 16 (100.0%)** | 5 / 16 (31.2%) | 0 / 16 (0.0%) | 5 / 16 (31.2%) | N/A *(16/44.1 only)* |
| **Fake Hi-Res 96k** | 6 | **6 / 6 (100.0%)** | 5 / 6 (83.3%) | 2 / 6 (33.3%) | 3 / 6 (50.0%) | N/A *(16/44.1 only)* |
| **AI / Neural attacks** | 32 | **29 / 32 (90.6%)** | 9 / 32 (28.1%) | 20 / 32 (62.5%) | 28 / 32 (87.5%)** | 6 / 16 (37.5%) *(16/44.1)* |

*\*Under the generous FTF clipping-warning interpretation, Classic Lossy rises
from `35/55 (63.6%)` to `45/55 (81.8%)` and Modern Lossy rises from `17/25
(68.0%)` to `20/25 (80.0%)`; Fake 24-bit (`0/16`), Fake Hi-Res 96k (`2/6`),
AI/Neural (`20/32`), and Clean (`31/40`) remain unchanged. FTF caught `6/6`
MP3 320 and `5/5` Opus 256 & AC-3 384, but missed `5/5` AAC 320 Fullband,
`9/11` Vorbis Q8/Q9, `4/4` NovaSR, and all `16/16` Fake 24-bit containers.*
*\*\*LAC's `28/32` figure on the small AI subset reflects over-representation of
solo-piano MAESTRO clips, which LAC labels `Upsampled` even when clean (`0/7`
clean MAESTRO tracks passed in this sample, `0/140` in Round 1B).*

---

## Where each tool excels

Each tool reflects different engineering priorities and trade-offs:

- **FLAC Detective (`2.6.1 +ML`)**: strong choice for a **multi-format Python
  ecosystem scanner with conservative false-positive tuning**. It achieved the
  highest overall clean specificity (`98.80%` global TNR vs `98.11%` for FV,
  including `97.60%` vs `94.80%` on short 20-second Round 1A clips and `98.67%`
  vs `96.67%` on `MUSDB18-HQ`), achieved `179/179 (100.00%)` on
  `R3_AAC_320_FULLBAND` (outperforming FV `17.5`'s `178/179` by 1 track),
  natively scans FLAC/WAV/ALAC/APE/Musepack, integrates with `beets` and Docker,
  and includes a FLAC stream repair utility.
- **auCDtect (`0.8.2 -m0`)**: still effective on **classic Red Book `16/44.1` CD
  lossy transcodes** (`98.9%` MP3 128, `95.0%` standard MP3 320, `99.2%` AAC 128
  & WMA 192, `98.7%` Vorbis Q8, and `100.0%` specificity on the 179-track blind
  CD holdout). Its limits are architectural: `16/44.1` only (`3,772` files
  `N/A`), drops to `70.95%` on genuine fullband LAME MP3 320 (`--lowpass -1`),
  low recall on neural/AI (`7.4%`) and AAC 320 fullband (`0.0%`), `234`
  inconclusive verdicts, and slow execution in `-m0` mode (`0.96 trk/s`).
- **Fakin' The Funk**: convenient **Windows batch GUI** with visual cutoff
  estimation and clipping diagnostics; caught `100%` of standard MP3 320, Opus
  256, and AC-3 384 in the stratified sample, but relies heavily on frequency
  cutoffs (missing `0/16` Fake 24-bit containers, `0/5` AAC 320 fullband, and
  recording `22.5%` FPR on clean controls at default settings).
- **Lossless Audio Checker (`LAC 2.0.5`)**: lightweight native CLI that caught
  `100%` of zero-padded 16-in-24 (`Fake 24-bit zero-padded`) and `82%` of MP3
  128, but missed > 90% of high-bitrate MP3/AAC/Vorbis/Opus transcodes and
  produced high false-positive rates on acoustic/orchestral recordings (`0/140`
  on `MAESTRO v3`).
- **FLAC VERIFIER (`v4.1.2` accuracy / `v4.2.1` timed / `v4.2.2` current, `Engine 17.6` unchanged)**: built for
  **high-recall pure-Rust forensics across modern fullband codecs, AI/neural
  upscales, and 24-bit/Hi-Res containers with zero ML weights, bounded
  streaming RAM, and bit-exact `STREAMINFO MD5` checks**. Across `10,885` unique
  frozen tracks it led in Balanced Accuracy (`98.83%`), Macro F1 (`98.42%`),
  Classic Lossy recall (`99.68%`), throughput (**`16.15 trk/s`** / `11.87 min`
  in `v4.2.1`, up from `10.44 trk/s` in `v4.1.2`), and memory discipline
  (`1,833 MiB` peak RSS on Ubuntu 22.04 / `1,991 MiB` on Debian 12, `0` OOM),
  while scoring `99.91%` (`1,073/1,074`) across all 6 Round 3 modern codecs
  (including `100.00%` on genuine `--lowpass -1` MP3 320 and Fraunhofer HE-AAC
  v1 SBR) and `99.55%` specificity on hard acoustic/orchestral/vintage CDs.

---

## Capability check provenance

Capability greps in the Side-by-Side table (`STREAMINFO MD5`, PDF, DSD, LSB
depth checks) were verified against the `FLAC_Detective` `v2.6.0` tag (commit
`52c51a5`, checked 2026-11-10) before the `v2.6.1` release was evaluated on the
Mega-Arena corpus (`v2.6.1` did not add `STREAMINFO MD5` verification or PDF
export). FLAC Detective is MIT licensed; FLAC VERIFIER is licensed under GNU
AGPLv3+ (`AGPL-3.0-or-later`).

<!-- BENCHMARK:START -->
## Archived synthetic validation benchmark (`n = 340`, `Engine 17.3` baseline)

Historical real-encoder and adversarial DSP validation suite (`v3-python-legacy`
`tests/benchmark_validacion.py`, fixed seed `2026`, `Engine 17.3`, verified at
**340/340 exact Rust vs Python parity** in `v4.0.0`):
- **140 authentic controls** across 14 families: CD 16/44.1, Studio 24/48, Hi-Res analogue 24/96, Hi-Res ultrasonic 24/192, DSD64 24/88.2, DSD128 24/192, Acoustic 18 kHz, Solo low-centroid (<15 kHz), Vintage 1950s archival tape (<14 kHz), Vinyl / Cassette / Dense polyphonic synth transfers, Stationary electronic synth drones & genuine 32-bit `PCM_32` masters, Genuine 24/44.1 warm high-DR studio masters, Clean solo piano (5.8-10.2 kHz discrete harmonics with TPDF & noise-shaped dither), and Percussive beat-locked studio mixes.
- **200 fake & adversarial tracks** across 27 families: MP3 (`libmp3lame` 128k / V0 / 320k, `libshine` 320k), MP2 384k, AAC-LC (128k / 320k fullband `-cutoff 22000`, MediaFoundation 192k), Vorbis (`-q4`, `-q9` 320k fullband, plus 2 unconstrained `-q10` ~500k boundary probes), Opus (96k / 256k fullband `CELT-960`), WMAv2 192k, AC-3 & E-AC-3 16-bit (`MDCT-512`), Hi-Res 96 kHz transcodes masked with ultrasonic hiss, Fractional-delay (`+0.25`/`+0.50` sample) laundered AAC 320 & MP3 320, Neural vocoder SR comb & AI-spliced `MDCT-1024` (44.1/48/96k), Time-domain spectral-folding BWE & dark solo-piano seamless SBR (44.1/48/96k), Seamless HE-AAC QMF SBR (0 dB notch at 44.1 & 96 kHz), Musepack SV7/SV8 `PQMF-32`, Vintage 1950s->MP3 transcodes, Sinc/Aliasing upscales, 24-bit zero-pad / gain-comb / boundary micro-dither / noise-shaped 16-in-24 dither, and MPEG-4 AAC `KBD-1024` asymmetric stereo & 16-in-32 container bloat. *(Audit note: the legacy `FAKE 03` MP3 320 fullband family passed `-cutoff 22050` to FFmpeg `libmp3lame`, which clamps at ~20.5 kHz; genuine `--lowpass -1` fullband MP3 320 is validated on `179` real CD tracks in Round 3 above at `179/179 = 100.00%`.)*

| Ground truth | Detected as fake | Detected as authentic |
|---|---:|---:|
| Fake (n = 200) | **TP = 200** | FN = 0 |
| Authentic (n = 140) | FP = 0 | **TN = 140** |

| Metric | Value | Wilson 95% CI |
|---|---:|---:|
| Sensitivity (TPR) | **100.0%** | 98.1% to 100.0% |
| Specificity (TNR) | **100.0%** | 97.3% to 100.0% |

Acceptance criterion: sensitivity >= 95% and specificity >= 95% - **PASS**.

### Album coherence (batch, addition A)

A second batch runs through the engine's album coherence pass: 8 homogeneous GENUINE tracks and
1 acoustic low-ceiling track in the same directory. The acoustic track must be
raised to PROBABLY LOSSLESS with album coherence active:

**PASS**

<!-- BENCHMARK:END -->
