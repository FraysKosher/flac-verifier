# Two designs for the same problem

Both **FLAC VERIFIER** and **[FLAC Detective](https://github.com/Guillain-RDCDE/FLAC_Detective)**
answer the same question (*is this lossless file genuinely lossless, or a lossy
transcode / inflated container in disguise?*) from two different engineering
philosophies. This page compares **FLAC VERIFIER `v3.0.2`** (`Engine 17.3`, pure
DSP without ML) and **FLAC Detective `v2.6.1`** (`--deep` + PyTorch CNN),
including a large-scale head-to-head evaluation over **18,257 real FLAC files**,
so you can choose the tool that fits your workflow (or use both).

- **FLAC Detective** is a Python package, CLI and library scanner meant to be
  installed via `pip`/`pipx`/Docker, scripted across a multi-format music
  library, or integrated into `beets`, with an optional PySide6 GUI and an
  optional stereo PyTorch CNN.
- **FLAC VERIFIER** is a native Windows desktop studio (Edge WebView2 + SQLite
  WAL library + offline `320x320` WebP cover cache + `720x320` interactive Magma
  Canvas spectrograms + per-user SHA-256 auto-updater), a local WebAssembly
  browser app, and a CLI / NDJSON engine. It requires no Python or `ffmpeg` on
  the target machine, verifies bit-exact `STREAMINFO MD5` integrity alongside
  orthogonal lapped-transform, neural-vocoder, seamless SBR, and 24/32-bit
  algebraic forensics in a single bounded-memory streaming pass, and exports
  archival per-album PDF reports with matching full-track `-130..0 dBFS`
  spectrograms.

---

## Side by side

| Dimension | FLAC Detective (`v2.6.0` / `v2.6.1`) | FLAC VERIFIER (`v3.0.2`, `Engine 17.3`) |
|---|---|---|
| **Primary shape** | Python library + CLI + `beets` plugin + optional PySide6 GUI | Native Windows desktop studio (Edge WebView2 + SQLite WAL library), local WebAssembly web app (Pyodide), `uv`/`pipx` CLI & NDJSON engine |
| **Installation** | `pip install flac-detective` (`[gui]`, `[ml]`, `[beets]`), Docker (`amd64`/`arm64`), built-in `--update` | Per-user Windows installer (`FLAC_Verifier_Setup_3.0.2-win64.exe`, no admin, SHA-256 verified 1-click updates), Portable Windows ZIP (SMB/NAS ready), local browser app, or `pip install -r requirements.txt` |
| **Desktop & library UX** | Windows Explorer right-click menu (`--install-context-menu`), optional PySide6 GUI | Multi-root SQLite WAL library, incremental rescans, Grid/List views, global forensic filters, `Ctrl+K` Command Palette, native drag-and-drop Quick Drop, offline `.specz` & WebP cover cache, live Dark/Light theme |
| **Input formats** | FLAC (8/16/24/32-bit), WAV, ALAC (`.m4a`), APE (`.ape`), Musepack | FLAC (8/16/24/32-bit, CD and Hi-Res up to 192 kHz) |
| **Bit-exact integrity (`STREAMINFO MD5`)** | Not checked (`0` matches in `src/`); offers a separate FLAC stream repair tool (`flac_detective.repair`) | Reconstructs decoded PCM bytes and verifies the 128-bit `STREAMINFO MD5` in the same pass; mismatch is a hard error outside scoring |
| **Transcode & AI forensics** | 18 rules across independent evidence families: spectral cliff, MP3/Vorbis/Opus MDCT frame-alignment grids (including Vorbis block switching & CELT de-emphasis undo), HE-AAC QMF phase coherence (`Rule 17`), Side-channel step (`Rule 18`), plus optional stereo PyTorch CNN (`Rule 12`) | Pure deterministic DSP (no ML weights): orthogonal lapped-transform & subband inversion (`MDCT-1024` Vorbis + MPEG-4 AAC `KBD` $\alpha=4$ 128-subgrid + sub-splice `3.5-14.8 kHz`, `MDCT-2048` WMAv2 Sine window, `PQMF-576` MP3, `MDCT-512` AC-3/E-AC-3, `PQMF-32` Musepack, `CELT-960` Opus with unclipped-block fallback, plus Hi-Res `88.2-192 kHz` decimation bridge and vintage passband adaptation) + neural vocoder comb/phase (`50-250 Hz` & `1,200 Hz` EnCodec stride comb) & 2D spectral-folding BWE detectors + seamless QMF SBR (`44.1-192 kHz`) + inter-channel `MSC`/`IPD` stereo phase coupling + stationarity guard |
| **24-bit & Hi-Res upscale forensics** | Separate `hires_verdict` axis (`GENUINE_HIRES`, `UPSAMPLED`, `PADDED_DEPTH`): trailing-zero bit check across 8 windows + Welch cliff at `22.05/24/44.1/48 kHz` above a `-70 dB` void | Integrated full-stream modulo-256 LSB8 & 32-bit audit (`es_padded_16_en_24`, `es_16bit_dither_en_24` micro-dither, `noise_shaped_16_in_24` quiet-block guard, `es_24bit_escalado_en_peine` gain comb, DoP markers), `native_24bit_hf_tail` on `44.1-48 kHz` masters, `22.05/24.0 kHz` Nyquist brickwall, `23-29 kHz` aliasing mirror, DSD64/Scarlet/DSD128 ramp recognition, honest `44.1/48 kHz` source-Nyquist vs lossy attribution, and smooth vintage/analogue roll-off protection |
| **Album-level context** | Per-file independent evaluation | Album-level master coherence (`coherencia_album`: standard, pure-acoustic clean quorum, and Hi-Res brickwall quorum), plus natural numeric track ordering (`1, 2, ..., 10, ..., 100`) |
| **Verdict model** | Two axes: transcode (`AUTHENTIC` / `WARNING` / `SUSPICIOUS` / `FAKE_CERTAIN`, 0-150 pts, conviction requires 2 evidence families) + `hires_verdict` | Single unified verdict (`GENUINE LOSSLESS` / `PROBABLY LOSSLESS` / `SUSPICIOUS` / `PROBABLE UPSCALE` / `indeterminate`), positive evidence minus confirmed defects; `PROBABLE UPSCALE` requires multi-family corroboration or deterministic filterbank/cutoff/bit-depth proof |
| **Reports & spectrograms** | Text, CSV, JSON and self-contained HTML triage report with spectrum curves | Interactive `720x320` Magma Canvas Inspector & Lightbox (`-130..0 dBFS`, `Full`/`Upper` zoom, forensic markers), matching full-track archival PDF report (`flac_verifier_report.pdf`), CSV/JSON audit exports, and NDJSON stream |
| **Parallelism & memory** | Process pool (`cli/pool.py`) and in-run audio/window cache (loads full tracks in RAM; OOM observed at 24 workers on 32 GB RAM) | Bounded-memory single-pass streaming process pool (0 OOM across 24-30 workers on 32 GB RAM) + persistent on-disk JSON track cache & SQLite WAL index |
| **Codebase size** | 89 Python files, 18,873 lines in `src/` (`v2.6.0`) | 16 application modules (25,342 lines), or 18 root modules (26,397 lines including build/verification scripts) + `ui_v3/` & `web/` |
| **Automated tests** | 772 test functions across 82 files (`pytest`, `v2.6.0`) | 520 Python unit tests across 18 files (`unittest`, zero external audio) + 12 Python & 22 Node web tests + 340-track real-encoder benchmark + 13-check frozen `.exe` gate |
| **Version checked** | `v2.6.0` (code stats, `52c51a5`) & `v2.6.1` (`--deep` + ML, Mega-Arena) | `v3.0.2` (`ENGINE_VERSION = "17.3"`, 2026-11-29) |
| **Licence** | MIT | AGPL-3.0-or-later |

---

## Large-scale head-to-head evaluation (Mega-Arena, 18,257 real FLAC files)

Between **2026-11-25 and 2026-11-27**, both tools were evaluated head-to-head on
identical real-music corpora on Google Cloud (`n2-highcpu-32`, 32 vCPUs, 32 GB
RAM). Copyrighted commercial recordings are kept private off-repository; the
tables below report the exact counts recorded from the evaluation logs:

- **Full 3-round head-to-head (`n = 18,257` FLAC files, 36,514 complete forensic
  runs):** FLAC VERIFIER `2.13.1` (`Engine 17.1`, pure DSP) vs **FLAC Detective
  `2.6.1` (`--deep` + PyTorch CNN)**.
- **`Engine 17.3` (current `v3.0.2`) verification (`n = 11,508` FLAC files):**
  re-evaluated on the exact same frozen splits for Round 1A (`1,250` neural
  holdout clips), Round 1B (`290` full-length academic tracks), and Round 2
  (`9,968` tracks across 46 physical CDs, including the `2,864`-file frozen
  blind holdout), with **0 regressions** vs `Engine 17.2` and major recall gains
  over `Engine 17.1` on EnCodec (`+9.60 pp`), Vocos (`+7.20 pp`), WMA 192
  (`+4.82 pp`), 96 kHz upscales (`+2.73 pp`), and Opus (`+2.09 pp`).

### Executive summary

| Benchmark scope | FLAC VERIFIER (`Engine 17.3`, pure DSP) | FLAC Detective `2.6.1` (`--deep` + CNN) | Delta (FV vs FD) |
|---|---:|---:|---:|
| **Round 1A: Blind AI / neural attacks (`n = 1,000`)** | **977 / 1,000 (97.70%)** | 607 / 1,000 (60.70%) | **+37.00 pp** |
| **Round 1A: Clean 20 s controls (`n = 250`)** | 237 / 250 (94.80%) | **244 / 250 (97.60%)** | -2.80 pp |
| **Round 1B: Full-length academic clean (`n = 290`)** | 285 / 290 (98.28%) | **288 / 290 (99.31%)** | -1.03 pp |
| **Round 2 (Blind CD holdout): Originals (`n = 179`)** | **179 / 179 (100.00%)** | **179 / 179 (100.00%)** | 0.00 pp |
| **Round 2 (Blind CD holdout): Fakes (`n = 2,685`)** | **2,683 / 2,685 (99.93%)** | 2,202 / 2,685 (82.01%) | **+17.92 pp** |
| **Round 2 (All 46 physical CDs): Originals (`n = 623`)** | **618 / 623 (99.20%)** | 617 / 623 (99.04%) | **+0.16 pp** |
| **Round 2 (All 46 physical CDs): Fakes (`n = 9,345`)** | **9,324 / 9,345 (99.78%)** | 7,270 / 9,345 (77.80%) | **+21.98 pp** |
| **Full 3-round Mega-Arena fakes (`R1A+R2+R3`, `n = 16,697`, `E17.1` baseline)** | **16,528 / 16,697 (98.99%)** | 12,733 / 16,697 (76.26%) | **+22.73 pp** (+3,795 tracks) |
| **Total wall time (`18,257` FLACs, 32 vCPUs)** | **91.7 min** (`1.53 h`) | 198.1 min (`3.30 h`) | **2.16x faster** |
| **Memory stability (24-30 workers on 32 GB RAM)** | **0 OOM errors** (bounded streaming) | OOM at 24w (reduced to 16w / 12w) | Bounded vs full-track RAM |

### Round 1A: Frozen blind neural / AI attacks (`neural_clips_test125`, `n = 1,250`)

Wall time: **FV `142.6 s`** (`Engine 17.3`) vs **FD `240.7 s`** (`1.69x` faster).

| Variant | Class | `n` | FLAC VERIFIER (`Engine 17.3`) | FLAC Detective `2.6.1 (+ML)` | Delta |
|---|---|---:|---:|---:|---:|
| `dac_44k_full` | AI attack | 125 | **125 (100.00%)** | 1 (0.80%) | +99.20 pp |
| `ood_novasr_48k` | AI attack | 125 | **120 (96.00%)** | 0 (0.00%) | +96.00 pp |
| `encodec_48k_24k` | AI attack | 125 | **114 (91.20%)** | 58 (46.40%) | +44.80 pp |
| `flashsr_aac_128` | AI attack | 125 | **124 (99.20%)** | 97 (77.60%) | +21.60 pp |
| `flashsr_mp3_128` | AI attack | 125 | **120 (96.00%)** | 96 (76.80%) | +19.20 pp |
| `flashsr_aac_rs44k` | AI attack | 125 | **125 (100.00%)** | 111 (88.80%) | +11.20 pp |
| `ood_bigvgan2_44k_spliced` | AI attack | 125 | **125 (100.00%)** | 122 (97.60%) | +2.40 pp |
| `ood_vocos_44k_spliced` | AI attack | 125 | **124 (99.20%)** | 122 (97.60%) | +1.60 pp |
| **Total AI attacks** | **AI attack** | **1,000** | **977 (97.70%)** | **607 (60.70%)** | **+37.00 pp** |
| `clean_20s` | Clean control | 125 | 121 (96.80%) | **123 (98.40%)** | -1.60 pp |
| `clean_soxr_48k` | Clean control | 125 | 116 (92.80%) | **121 (96.80%)** | -4.00 pp |

### Round 1B: Full-length academic clean corpora (`n = 290`)

Wall time: **FV `75.2 s`** (24w) vs **FD `195.2 s`** (12w due to OOM) (`2.59x` faster).

| Corpus | `n` | FLAC VERIFIER (`Engine 17.3`) | FLAC Detective `2.6.1 (+ML)` |
|---|---:|---:|---:|
| `MAESTRO v3` (solo acoustic piano) | 140 | **140 (100.00%)** | **140 (100.00%)** |
| `MUSDB18-HQ` (full studio mixes) | 150 | 145 (96.67%) | **148 (98.67%)** |
| **Total academic clean** | **290** | **285 (98.28%)** | **288 (99.31%)** |

### Round 2: 46 verified physical CDs x 16 scenarios (`n = 9,968` FLAC files)

Wall time: **FV `42.5 min`** (30w; `46.3 min` at 24w) vs **FD `106.8 min`** (`2.31x-2.51x` faster).

| Scenario | `n` | FV `Engine 17.3` (all 46 CDs) | FD `2.6.1 (+ML)` (all 46 CDs) | Delta (all) | FV `Engine 17.3` (blind `n=179`) | FD `2.6.1` (blind `n=179`) |
|---|---:|---:|---:|---:|---:|---:|
| `01_ORIGINAL` *(specificity)* | 623 | **618 (99.20%)** | 617 (99.04%) | +0.16 pp | **179 (100.00%)** | **179 (100.00%)** |
| `02_MP3_128` | 623 | **622 (99.84%)** | 585 (93.90%) | +5.94 pp | **178 (99.44%)** | 176 (98.32%) |
| `03_MP3_V0` | 623 | **621 (99.68%)** | 541 (86.84%) | +12.84 pp | **179 (100.00%)** | 175 (97.77%) |
| `04_MP3_320` | 623 | **622 (99.84%)** | 520 (83.47%) | **+16.37 pp** | **179 (100.00%)** | 174 (97.21%) |
| `05_MP3_320_FULLBAND` | 623 | **622 (99.84%)** | 520 (83.47%) | **+16.37 pp** | **179 (100.00%)** | 174 (97.21%) |
| `06_AAC_128` | 623 | **623 (100.00%)** | 616 (98.88%) | +1.12 pp | **179 (100.00%)** | **179 (100.00%)** |
| `07_AAC_256` | 623 | **621 (99.68%)** | **621 (99.68%)** | 0.00 pp | **179 (100.00%)** | **179 (100.00%)** |
| `10_VORBIS_Q8` | 623 | **623 (100.00%)** | 611 (98.07%) | +1.93 pp | **179 (100.00%)** | **179 (100.00%)** |
| `11_VORBIS_Q9_FULL` | 623 | **621 (99.68%)** | 603 (96.79%) | +2.89 pp | **179 (100.00%)** | 178 (99.44%) |
| `12_OPUS_128_44K` | 623 | **616 (98.88%)** | 593 (95.18%) | +3.70 pp | 178 (99.44%) | **179 (100.00%)** |
| `13_OPUS_160_48K` | 623 | **621 (99.68%)** | 572 (91.81%) | +7.87 pp | **179 (100.00%)** | 178 (99.44%) |
| `14_WMA_192` | 623 | **620 (99.52%)** | 421 (67.58%) | **+31.94 pp** | **179 (100.00%)** | 128 (71.51%) |
| `15_FALSO_24B_CEROS` | 623 | **623 (100.00%)** | **623 (100.00%)** | 0.00 pp | **179 (100.00%)** | **179 (100.00%)** |
| `16_FALSO_24B_PEINE` *(gain comb)* | 623 | **623 (100.00%)** | 3 (0.48%) | **+99.52 pp** | **179 (100.00%)** | 0 (0.00%) |
| `17_FALSO_24B_DITHER` *(micro-dither)* | 623 | **623 (100.00%)** | 2 (0.32%) | **+99.68 pp** | **179 (100.00%)** | 0 (0.00%) |
| `18_UPSCALE_96K_24B` | 623 | **623 (100.00%)** | 439 (70.47%) | **+29.53 pp** | **179 (100.00%)** | 124 (69.27%) |
| **TOTAL FAKES (`02-18`)** | **9,345** | **9,324 (99.78%)** | **7,270 (77.80%)** | **+21.98 pp** | **2,683 (99.93%)** | **2,202 (82.01%)** |

*(In Round 3, an additional 29 local arenas totaling 6,749 FLACs including
Windows Media Foundation `08_AAC_MF_256` were also run with `Engine 17.1` vs
`FLAC Detective 2.6.1 (+ML)`: FV detected **6,316 / 6,352 (99.43%)** fakes
including **392 / 397 (98.74%)** on `08_AAC_MF_256`, vs FD **4,856 / 6,352
(76.45%)** and **347 / 397 (87.41%)** on `08_AAC_MF_256`, in `41.7 min` vs
`84.1 min`.)*

---

## Where FLAC Detective excels

FLAC Detective is the natural choice when you want a **multi-format Python
ecosystem scanner with conservative false-positive tuning**:

1. **Multi-container support:** Scans FLAC, WAV, ALAC (`.m4a`), APE and Musepack
   in one pass, and decodes 32-bit integer FLACs via `ffmpeg`.
2. **Higher specificity on tricky short/modern clean mixes:** In the Mega-Arena
   clean controls, FLAC Detective scored slightly higher specificity on
   `MUSDB18-HQ` (`98.67%` vs `96.67%`) and 20-second `clean_soxr_48k` clips
   (`96.80%` vs `92.80%`), and tied `100.00%` on `MAESTRO v3` and the 179-track
   blind CD holdout.
3. **Workflow integrations:** `pip install`, Docker images (`amd64`/`arm64`),
   Windows Explorer context menu (`--install-context-menu`), `beets` plugin for
   automatic tagging on import, and non-destructive repair of unreadable FLAC
   streams (`--repair-in-place`).

---

## Where FLAC VERIFIER excels

FLAC VERIFIER is the natural choice when you want a **zero-setup Windows desktop
studio, broad fullband/AI/24-bit detection without ML weights, bounded streaming
RAM, and archival PDF reports**:

1. **Fullband lossy, WMA, Hi-Res upscale, AI & 24-bit algebraic recall:** On
   46 verified CDs (`9,345` fakes), `Engine 17.3` caught **99.78%** of fakes
   (**99.93%** on the frozen blind holdout) vs **77.80%** for FLAC Detective
   `2.6.1 (+ML)`, with decisive leads on `MP3 320` (`99.84%` vs `83.47%`),
   `WMA 192` (`99.52%` vs `67.58%`), `96k/24b` upscales (`100.00%` vs `70.47%`),
   `24-bit` gain-comb & micro-dither (`100.00%` vs `< 0.5%`), and blind AI/neural
   attacks (`97.70%` vs `60.70%`, including `DAC 44k` `100%` vs `0.8%` and
   `NovaSR 48k` `96%` vs `0%`).
2. **Over 2x faster with bounded streaming memory:** Finished the 18,257-file
   Mega-Arena in `91.7 min` vs `198.1 min` (`2.16x` faster) with **0 OOM errors**
   at 24-30 workers on 32 GB RAM.
3. **Bit-exact `STREAMINFO MD5` verification:** Hashes reconstructed PCM bytes
   against the 128-bit MD5 in `STREAMINFO` in the same streaming pass; corrupt
   or truncated files are caught deterministically outside scoring.
4. **Native Desktop Studio + local WebAssembly browser app + archival PDF:**
   Installs without Python or admin privileges, indexes multi-album collections
   in SQLite WAL with offline WebP covers and `720x320` Magma Canvas
   spectrograms (matching PDF exports 1:1), and also runs locally in any modern
   browser via Pyodide.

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
