# FLAC VERIFIER: Evolution of a Forensic Audio Engine

From Engine 9.0 to 17.6, September to December 2026 (78 days, 12 historical milestones, 5,299 evaluation files)

---

## Executive Summary: The Sensitivity Paradox

Making a forensic audio detector catch more altered files is relatively
straightforward; keeping it from accusing genuine recordings is the hard part.
Across 78 days and 12 historical releases of **FLAC VERIFIER**, that tension
defined the engineering arc: first making the detector stronger made it too
aggressive, driving false alarms up to `37.41%` on clean audio; then teaching it
restraint let detection climb above `99%` while false alarms fell to `2.50%`.

All 12 frozen tags (from the initial Python release `eb2b4a3` / `Engine 9.0` to
the current pure-Rust release `v4.1.4` / `Engine 17.6`) were evaluated
retrospectively on identical cloud hardware (**Google Cloud `n2-highcpu-32`**,
32 vCPUs, Intel Xeon @ 2.80 GHz, 32 GB RAM, Ubuntu 22.04 LTS `x86_64`) over a
frozen corpus of **`5,299` distinct evaluation files** spanning `33` scenarios
and `6` forensic families (`0` development CDs included), totaling **`63,588`
historical file evaluations (`12 x 5,299`)** plus **`5,299` additional
album-coherence evaluations (`68,887` total)**.

### Opening vs Current Engine (`Engine 9.0` vs `Engine 17.6`, Standalone, 30 Workers)

| Metric (`n = 5,299` distinct evaluation files) | `eb2b4a3` (`Engine 9.0`, Python) | `v4.1.4` (`Engine 17.6`, Pure Rust) | Net Delta |
|---|---:|---:|---:|
| **Balanced Accuracy** | `52.81%` | **`98.45%`** | **`+45.64 pp`** |
| **True Positive Rate (TPR, `n = 4,580`)** | `28.71%` | **`99.41%`** | **`+70.70 pp`** |
| **True Negative Rate (TNR, `n = 719`)** | `76.91%` | **`97.50%`** | **`+20.59 pp`** |
| **False Positive Rate (FPR, `n = 719`)** | `23.09%` *(historical peak `37.41%` at `13.0`)* | **`2.50%`** | **`-20.59 pp`** |
| **AI / Neural Recall (`n = 1,000`)** | `11.10%` | **`97.60%`** | **`+86.50 pp`** |
| **`MAESTRO v3` Solo-Piano TNR (`n = 140`)** | `22.86%` *(low `9.29%` at `9.7`)* | **`100.00%`** | **`+77.14 pp`** |

### The TPR vs FPR Arc (6 Key Inflection Milestones)

| Milestone | Engine | Default Mode | TPR (`n = 4,580`) | FPR (`n = 719`) | Balanced Acc | What Changed |
|---|---|---|---:|---:|---:|---|
| `eb2b4a3` | `9.0` (Python) | `center` (`45 s`) | `28.71%` | `23.09%` | `52.81%` | Spectral cutoff + basic bit-depth baseline |
| `v2.9.0` | `13.0` (Python) | `center` (`45 s`) | `89.63%` | **`37.41%`** | `76.11%` | Filterbank lattices + SBR + AAC KBD peak recall, uncalibrated FP surge |
| `v2.9.8` | `14.4` (Python) | `full` (`60 s` active) | `90.81%` | `22.95%` | `83.93%` | Full-track active selection + tightened soft heuristics restore CDs/MUSDB |
| `v2.11.1` | `15.1` (Python) | `full` (`60 s` active) | `88.62%` | `4.45%` | `92.09%` | Solo-piano decay guard rescues `MAESTRO` (`-2.19 pp` transient TPR dip) |
| `v2.13.0` | `17.0` (Python) | `full` (`60 s` active) | `98.25%` | `2.92%` | `97.67%` | Dedicated neural vocoder & 2D spectral-folding detectors launch |
| `v4.1.4` | `17.6` (Rust) | `full` (`60 s` active) | **`99.41%`** | **`2.50%`** | **`98.45%`** | Pure-Rust Engine `17.6`: `1.70x` faster than Python `17.3`, `-68.2%` RSS |

### `Engine 17.6` (`v4.1.4`) Verified Confusion Matrix (`n = 5,299`, Standalone)

Under the experimental binary mapping, the positive class (`FAKE`) groups
`SUSPICIOUS` and `PROBABLE UPSCALE` outputs and represents detected spectral,
container, or neural alteration rather than an inference of intentional fraud.
Across all `5,299` files, `Engine 17.6` recorded **`0` execution failures** (`0`
errors, `0` `indeterminate`, `0` OOM events) and **`45` classification errors**
(`27` false negatives + `18` false positives), for an overall accuracy of
**`5,254 / 5,299` (`99.15%`)**:

| Ground Truth | Predicted `FAKE` (`SUSPICIOUS` / `PROBABLE UPSCALE`) | Predicted `CLEAN` (`GENUINE` / `PROBABLY LOSSLESS`) | Execution Failures (`ERROR` / `indeterminate`) | Total |
|---|---:|---:|---:|---:|
| **Altered (`FAKE`)** | **`4,553` (TP, `99.41%`)** | `27` (FN, `0.59%`) | `0` | `4,580` |
| **Authentic (`CLEAN`)** | `18` (FP, `2.50%`) | **`701` (TN, `97.50%`)** | `0` | `719` |
| **Total** | `4,571` | `728` | **`0`** | **`5,299`** |

*Exact error composition at `Engine 17.6`:* `24` of the `27` false negatives are
AI / neural clips (`11` `encodec_48k_24k`, `7` `ood_novasr_48k`, `4`
`flashsr_mp3_128`, `1` `flashsr_aac_128`, `1` `ood_vocos_44k_spliced`), plus `2`
Classic Lossy tracks (`1` `02_MP3_128`, `1` `12_OPUS_128_44K`) and `1` Modern
track (`1` `R3_AAC_320_FULLBAND`). All `18` false positives occur in short 20 s
Round 1A clips (`9` `clean_soxr_48k`, `4` `clean_20s`) and studio mixes (`5`
`musdb18hq`), with **`0` false positives** on `MAESTRO v3` (`140/140`) and **`0`
false positives** on the 15-CD holdout (`179/179`).

---

## The Four Acts

![Figure 01: The full forensic trajectory across all families from Engine 9.0 to 17.6](assets/evolution/figure_01_forensic_trajectory.png)

### Act I (`9.0` to `10.0`): Beyond the Spectral Cutoff

**The problem:** Early lossless verifiers relied primarily on frequency-ceiling
cutoffs (`< 88%` of Nyquist) and zero-bit checks. That worked on low-bitrate
transcodes and naive zero-padded containers, but left high-bitrate lossy codecs
and dithered 24-bit repackages largely invisible.

- **`eb2b4a3` (`v1.0.0`, Engine `9.0`, Python, 2026-09-16):** Shipped bit-exact
  `STREAMINFO MD5` verification, block-wise streaming I/O, basic 24-bit depth
  checks, and a `< 88%` Nyquist cutoff rule. It passed `98.88%` of standard CD
  originals and caught `95.53%` of `96 kHz` upscales, but caught only `1.12%` of
  standard `MP3 320`, `1.12%` of `Vorbis Q8`, `1.12%` of fullband LAME `MP3 320`,
  and `1.12%` of `HE-AAC v1 SBR`, while missing `100/179` 24-bit gain-comb files
  and condemning `102/140` genuine `MAESTRO v3` solo-piano recordings as
  `PROBABLE UPSCALE` (`52.81%` Balanced Accuracy).
- **`v2.2.0` (Engine `9.7`, Python, 2026-10-22):** Modularized the engine and
  added Vectors 1 to 6 (Mid/Side asymmetry, STFT cutoff jitter and MDCT holes,
  Hi-Res morphology, 24-bit quantization comb, Opus `20 kHz` shelf, and Gibbs
  clipping). Fake 24-bit recall jumped from `81.38%` to **`100.00%`**, Classic
  Lossy more than doubled (`22.85% -> 54.30%`), Modern/SBR rose `17.41% ->
  48.42%`, and Peak RSS fell `-34.2%` (`6.81 -> 4.48 GB`). The cost showed up
  immediately on acoustic piano: `MAESTRO v3` TNR dropped to its historical floor
  of **`9.29%`** (`119/140` hard `PROBABLE UPSCALE` condemnations).
- **`v2.6.0` (Engine `10.0`, Python, 2026-11-10):** Added `LSB8` interior
  occupancy for boundary micro-dither, the `24.0 kHz` DAT Nyquist brickwall,
  upper-band `20 kHz` psychoacoustic modulation, and dynamic Mid/Side collapse.
  Overall TPR surged **`+22.01 pp`** (`50.44% -> 72.45%`), lifting Classic Lossy
  to `87.49%` and Modern/SBR to `78.03%`. **Unvarnished regression:** the
  uncalibrated `20 kHz` modulation and dynamic M/S heuristics pushed clean TNR
  down by `-11.82 pp` (`75.24% -> 63.42%`, cutting 15-CD holdout TNR from
  `100.00%` to `83.80%` and `MUSDB18-HQ` from `87.33%` to `69.33%`), while
  tighter Hi-Res analogue rules temporarily dipped `Fake 96k` recall from
  `95.53%` to `89.94%`.

**Next bottleneck:** Spectral heuristics alone could not cleanly separate
full-bandwidth high-bitrate transcodes (`LAME --lowpass -1`, `AAC 320`, `Vorbis`,
`Opus`, `HE-AAC SBR`) from genuine masters without tripping on normal recordings.

---

### Act II (`11.0` to `14.4`): Breaking the Fullband Illusion

**The problem:** Modern high-bitrate encoders preserve energy up to `20-22 kHz`
(or synthesize high frequencies via SBR), erasing the classic frequency cliff.
Catching them reliably required inverting the encoders' own transform lattices
and reviewing active blocks across the entire track.

- **`v2.7.0` (Engine `11.0`, Python, 2026-11-11):** Introduced Phase 11
  orthogonal lapped-transform lattice inversion (`MDCT-1024` for Vorbis/AAC,
  `PQMF-576` for MP3, and `CELT-960` for Opus). The spectral-cutoff barrier
  broke immediately: `04_MP3_320` reached **`100.00%`**, `10_VORBIS_Q8` climbed
  `78.77% -> 99.44%`, and genuine fullband **`R3_MP3_320_LAME_FULLBAND`
  (`--lowpass -1`)** jumped `+47.48 pp` (`51.40% -> 98.88%`) with zero added
  false positives (`TNR` unchanged at `63.42%`).
- **`v2.9.0` (Engine `13.0`, Python, 2026-11-11):** Combined same-day Phase 12
  (seamless HE-AAC QMF SBR and Musepack `PQMF-32`) and Phase 13 (MPEG-4 AAC
  `KBD` α=4 window, multi-family corroboration gate, spectral stationarity guard,
  and 32-bit `PCM_32` streaming). **`R3_HE_AAC_64_SBR`** reached **`100.00%`**
  (up from `71.51%`), **`R3_AAC_320_FULLBAND`** jumped `82.68% -> 97.77%`,
  **`R3_MP3_320_LAME_FULLBAND`** hit **`100.00%`**, and Modern/SBR reached
  **`99.26%`**. Incidental AI recall climbed to `58.70%` (`dac_44k_full`
  `99.20%`), but clean FPR remained at its historical peak of **`37.41%`**
  (`TNR 62.59%`).
- **`v2.9.8` (Engine `14.4`, Python, 2026-11-15):** Switched factory default
  spectral mode from `center` (`45 s` window) to **`full`** (`60 s` of
  highest-energy active blocks selected across the track), paired with native
  `<i2`/`<i4` streaming decode, L2-tiled STFT, 44.1 kHz `CELT-960`, clipped
  Hi-Res skirts, and tightened soft-heuristic thresholds. Clean TNR rebounded
  **`+14.46 pp`** (`62.59% -> 77.05%`), restoring the 15-CD holdout to
  **`100.00%`** and `MUSDB18-HQ` to **`96.00%`**, while `Fake 96k` recovered to
  `96.65%` and Peak RSS dropped `6.25 -> 5.22 GB` despite scanning full tracks.

**Next bottleneck:** Standard studio mixes and CDs were now protected, but
genuine acoustic solo-piano recordings (`MAESTRO v3`, `16.43%` TNR) still looked
like low-ceiling transcodes, and neural bandwidth extension (`NovaSR`, `Vocos`,
`BigVGAN2`) sat outside classical codec physics.

---

### Act III (`15.1` to `17.3` Python): Defending Authenticity

**The problem:** Genuine solo-instrument recordings roll off smoothly below
`12 kHz` without artificial cutoffs, while AI super-resolution models splice
high-frequency textures above compressed audio that evade conventional MDCT
probes.

![Figure 02: MAESTRO v3 solo-piano verdict migration across four eras](assets/evolution/figure_02_maestro_specificity.png)

- **`v2.11.1` (Engine `15.1`, Python, 2026-11-23):** Combined Engine `15.0`
  (`MDCT-512` AC-3/E-AC-3, Hi-Res decimation bridge, noise-shaped 16-in-24
  dither, `MSC`/`IPD` stereo coupling) with Engine `15.1` (fractional-sample
  TDAC refinement and the `5.8-13.5 kHz` band-envelope solo-piano decay guard).
  **`MAESTRO v3` TNR jumped `+75.71 pp` (`16.43% -> 92.14%`, `129/140`)** with
  hard `PROBABLE UPSCALE` condemnations falling from `110` to **`0`**, cutting
  global FPR from `22.95%` to **`4.45%`** (`Bal. Acc 92.09%`). **Unvarnished
  trade-off:** refusing to condemn low-ceiling solo piano dropped AI recall from
  `60.10%` to `51.60%` (`encodec_48k_24k` `96.80% -> 83.20%`, `dac_44k_full`
  `100.00% -> 88.80%`) and `14_WMA_192` from `100.00%` to `91.62%` (overall TPR
  `-2.19 pp`, `90.81% -> 88.62%`).
- **`v2.13.0` (Engine `17.0`, Python, 2026-11-24):** Added dedicated AI / neural
  forensics: transposed-convolution spectral-comb detection, 2D Gram matrix
  `spectral_folding_bwe`, sub-splice `8.5-14.8 kHz` `MDCT-1024`, and guarded
  low-ceiling SBR from `5.5 kHz`. **AI / Neural recall surged `+44.00 pp`**
  (`51.60% -> 95.60%`; `ood_novasr_48k` jumped from **`0.00%`** to **`96.00%`**)
  while `MAESTRO v3` simultaneously climbed to `97.86%` (`Bal. Acc 97.67%`).
- **`v3.0.2` (Engine `17.3`, Python, 2026-11-29):** Final Python release,
  incorporating Engine `17.2` (`MDCT-2048` WMAv2, commensurate `1,200 Hz`
  EnCodec 48 kHz comb, unclipped Hi-Res brickwall unmasking, and `4.5-5.8 kHz`
  solo-piano decay) plus Engine `17.3` continuous Hi-Res calibration. Every
  Act III trade-off closed: **`14_WMA_192` returned to `100.00%`**, **`Fake 96k`
  reached `100.00%`**, **`encodec_48k_24k` recovered `82.40% -> 91.20%`** (`AI`
  `97.70%`), and **`MAESTRO v3` hit `100.00%` (`140/140`)**.

**Next bottleneck:** Runtime efficiency. Stacking 17 generations of deterministic
DSP inside CPython and NumPy pushed 30-worker throughput down to **`6.51 trk/s`**
(`13.56 min` wall time) and `5.85 GB` Peak RSS.

---

### Act IV (`17.3` Rust to `17.6`): Rebuilt in Rust

**The problem:** Python process-pool memory duplication and interpreter overhead
capped throughput on large libraries and forced heavy desktop/browser bundles.
Rewriting Engine `17.3` in pure Rust aimed to recover speed and slash memory
without sacrificing numerical parity.

![Figure 03: Engine 17.3 head-to-head Python v3.0.2 vs Pure Rust v4.0.0](assets/evolution/figure_03_python_vs_rust.png)

- **`v4.0.0` (Engine `17.3`, Pure Rust, 2026-11-30):** Complete rewrite of
  Engine `17.3` in pure Rust with **zero external runtime dependencies** (no
  Python runtime, `ffmpeg`, or external C DSP libraries; Rust crates are declared
  in `Cargo.toml`), native RFC 9639 FLAC streaming, runtime AVX2+FMA FFT/STFT and
  lattice kernels, and an LPT thread pool. Against Python `v3.0.2` on the exact
  same VM, it achieved **`5,298 / 5,299` (`99.98%`) binary agreement** and
  **`5,297 / 5,299` (`99.96%`) raw 4-level agreement** (reaching the corpus's
  peak Balanced Accuracy of **`98.48%`**, `+1 TP` on `flashsr_mp3_128`), while
  lifting throughput **`+70.5%` (`1.71x`: `6.51 -> 11.10 trk/s`)** and slashing
  Peak process-tree RSS by **`-68.4%` (`5.85 -> 1.85 GB`, `3.16x` less RAM)**.
- **`v4.1.2` (Engine `17.5`, Pure Rust, 2026-12-02):** Exact bridge release to
  [`docs/COMPARISON.md`](COMPARISON.md) (annotated tag `35f2ec9` points directly
  to commit `7374109`, `0` diff). Adds Engine `17.4` tag-aware album coherence
  and conservative multi-block `spectral_folding_bwe` guards (to prevent
  localized studio reverb/reflections from condemning clean masters) plus Engine
  `17.5` cross-surface forensic evidence alignment. **Observed trade-off:** on
  this corpus, the multi-block `spectral_folding_bwe` guard traded `2` short
  solo-piano `ood_novasr_48k` clips (`96.00% -> 94.40%`), shifting Balanced
  Accuracy slightly from `98.48%` (`v4.0.0`) to **`98.45%`** (`v4.1.2`) at
  `11.05 trk/s` and `1.85 GB` Peak RSS.
- **`v4.1.4` (Engine `17.6`, Pure Rust, 2026-12-03):** Adds continuous
  `native_24bit_analog_floor` calibration for warm 24-bit analog tape transfers
  and sanitized Diagnostic JSON reporting. Across all `5,299` evaluation files,
  `v4.1.4` showed **`5,299 / 5,299` (`100.00%`) observed verdict parity** with
  `v4.1.2` (`11.06 trk/s`, `1.86 GB` Peak RSS). Because this evaluation corpus
  does not include a dedicated warm 24-bit analog-tape clean split, this result
  confirms absence of regressions on these `33` scenarios rather than serving as
  an isolated validation of the new 24-bit analog-tape calibration itself.

![Figure 04: Throughput and Peak process-tree RSS across all 12 eras at 30 workers](assets/evolution/figure_04_efficiency_timeline.png)

---

## Scope & Generalization Limits

- **Workload specificity:** All metrics reflect the `33` scenarios and `8` neural
  generators represented in this corpus. They do not guarantee universal
  detection of future codecs, unseen neural architectures, or novel mastering
  chains outside these distributions.
- **Retrospective self-benchmark:** This document measures FLAC VERIFIER against
  its own historical releases under identical hardware. It makes no comparative
  claims against third-party tools; head-to-head multi-tool benchmarks live in
  [`docs/COMPARISON.md`](COMPARISON.md).
- **Factory defaults vs microbenchmarking:** Chapters 1 to 5 ran in their
  historical default `center` (`45 s`) mode while Chapters 6 to 12 ran in their
  default `full` (`60 s` active blocks) mode. Throughput changes across that
  boundary reflect real out-of-the-box behavior rather than an identical-workload
  microbenchmark.

---

## Complete Evidence Tables

### Master Evolution Table (`n = 5,299` Distinct Evaluation Files, Standalone, 30 Workers)

**Family-Macro Recall** is the unweighted mean TPR across the 5 altered families
(`Classic Lossy`, `Modern Fullband & SBR`, `Fake 24-bit`, `Fake Hi-Res 96k`, and
`AI / Neural`).

> Reported 95% Wilson confidence intervals are computed at the individual-file level. Because multiple evaluation files originate from shared audio sources, these intervals do not account for within-source dependence and may underestimate uncertainty.

| # | Tag | Engine | Lang | Default Mode | TPR (`4,580`) [95% CI] | TNR (`719`) [95% CI] | FPR | Bal. Acc | Macro F1 | Family-Macro Recall | MAESTRO v3 (`140`) | Wall Time | trk/s | Peak RSS | Exec Err |
|---:|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | `eb2b4a3` (`1.0.0`) | `9.0` | Python | `center` | `28.71%` [27.42, 30.04] | `76.91%` [73.69, 79.84] | `23.09%` | `52.81%` | `33.88%` | `45.65%` | `22.86%` | `6.36 min` | `13.88` | `6.81 GB` | `0` |
| 2 | `v2.2.0` | `9.7` | Python | `center` | `50.44%` [48.99, 51.88] | `75.24%` [71.96, 78.26] | `24.76%` | `62.84%` | `48.01%` | `61.85%` | `9.29%` | `6.88 min` | `12.84` | `4.48 GB` | `0` |
| 3 | `v2.6.0` | `10.0` | Python | `center` | `72.45%` [71.13, 73.72] | `63.42%` [59.84, 66.86] | `36.58%` | `67.93%` | `59.37%` | `75.41%` | `15.00%` | `6.53 min` | `13.53` | `5.36 GB` | `0` |
| 4 | `v2.7.0` | `11.0` | Python | `center` | `81.05%` [79.89, 82.16] | `63.42%` [59.84, 66.86] | `36.58%` | `72.23%` | `65.71%` | `81.84%` | `15.00%` | `6.68 min` | `13.22` | `6.57 GB` | `0` |
| 5 | `v2.9.0` | `13.0` | Python | `center` | `89.63%` [88.71, 90.48] | `62.59%` [58.99, 66.05] | `37.41%` | `76.11%` | `73.22%` | `89.18%` | `15.00%` | `7.36 min` | `12.00` | `6.25 GB` | `0` |
| 6 | `v2.9.8` | `14.4` | Python | `full` | `90.81%` [89.94, 91.61] | `77.05%` [73.84, 79.98] | `22.95%` | `83.93%` | `79.41%` | `91.13%` | `16.43%` | `8.15 min` | `10.84` | `5.22 GB` | `0` |
| 7 | `v2.11.1` | `15.1` | Python | `full` | `88.62%` [87.67, 89.51] | `95.55%` [93.78, 96.83] | `4.45%` | `92.09%` | `82.46%` | `89.26%` | `92.14%` | `11.00 min` | `8.03` | `5.43 GB` | `0` |
| 8 | `v2.13.0` | `17.0` | Python | `full` | `98.25%` [97.83, 98.59] | `97.08%` [95.58, 98.08] | `2.92%` | `97.67%` | `96.07%` | `98.10%` | `97.86%` | `11.76 min` | `7.51` | `5.83 GB` | `0` |
| 9 | `v3.0.2` | `17.3` | Python | `full` | `99.43%` [99.17, 99.61] | **`97.50%`** [96.08, 98.41] | **`2.50%`** | `98.46%` | `98.24%` | `99.50%` | **`100.00%`** | `13.56 min` | `6.51` | `5.85 GB` | `0` |
| 10 | `v4.0.0` | `17.3` | **Rust** | `full` | **`99.45%`** [99.20, 99.63] | **`97.50%`** [96.08, 98.41] | **`2.50%`** | **`98.48%`** | **`98.28%`** | **`99.52%`** | **`100.00%`** | **`7.95 min`** | **`11.10`** | **`1.85 GB`** | `0` |
| 11 | `v4.1.2` | `17.5` | **Rust** | `full` | `99.41%` [99.14, 99.59] | **`97.50%`** [96.08, 98.41] | **`2.50%`** | `98.45%` | `98.20%` | `99.48%` | **`100.00%`** | `7.99 min` | `11.05` | **`1.85 GB`** | `0` |
| 12 | `v4.1.4` | `17.6` | **Rust** | `full` | `99.41%` [99.14, 99.59] | **`97.50%`** [96.08, 98.41] | **`2.50%`** | `98.45%` | `98.20%` | `99.48%` | **`100.00%`** | `7.99 min` | `11.06` | `1.86 GB` | `0` |

### 6-Family Accuracy Matrix Across All 12 Chapters (`n = 5,299`, Standalone)

| Tag | Clean All (`719`) | R1A 20s (`250`) | MAESTRO v3 (`140`) | MUSDB18 (`150`) | R2 Holdout CD (`179`) | Classic Lossy (`1,790`) | Modern & SBR (`1,074`) | Fake 24-bit (`537`) | Fake 96k (`179`) | AI / Neural (`1,000`) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `eb2b4a3` (`9.0`) | `76.91%` | `82.80%` | `22.86%` | `91.33%` | `98.88%` | `22.85%` | `17.41%` | `81.38%` | `95.53%` | `11.10%` |
| `v2.2.0` (`9.7`) | `75.24%` | `87.20%` | `9.29%` | `87.33%` | `100.00%` | `54.30%` | `48.42%` | `100.00%` | `95.53%` | `11.00%` |
| `v2.6.0` (`10.0`) | `63.42%` | `72.40%` | `15.00%` | `69.33%` | `83.80%` | `87.49%` | `78.03%` | `100.00%` | `89.94%` | `21.60%` |
| `v2.7.0` (`11.0`) | `63.42%` | `72.40%` | `15.00%` | `69.33%` | `83.80%` | `95.64%` | `89.01%` | `100.00%` | `89.94%` | `34.60%` |
| `v2.9.0` (`13.0`) | `62.59%` | `70.80%` | `15.00%` | `68.67%` | `83.24%` | `97.99%` | `99.26%` | `100.00%` | `89.94%` | `58.70%` |
| `v2.9.8` (`14.4`) | `77.05%` | `83.20%` | `16.43%` | `96.00%` | `100.00%` | `99.44%` | `99.44%` | `100.00%` | `96.65%` | `60.10%` |
| `v2.11.1` (`15.1`) | `95.55%` | `93.60%` | `92.14%` | `96.67%` | `100.00%` | `98.60%` | `99.44%` | `100.00%` | `96.65%` | `51.60%` |
| `v2.13.0` (`17.0`) | `97.08%` | `94.80%` | `97.86%` | `96.67%` | `100.00%` | `98.44%` | `99.81%` | `100.00%` | `96.65%` | `95.60%` |
| `v3.0.2` (`17.3` Py) | **`97.50%`** | **`94.80%`** | **`100.00%`** | **`96.67%`** | **`100.00%`** | **`99.89%`** | **`99.91%`** | **`100.00%`** | **`100.00%`** | `97.70%` |
| `v4.0.0` (`17.3` Rs) | **`97.50%`** | **`94.80%`** | **`100.00%`** | **`96.67%`** | **`100.00%`** | **`99.89%`** | **`99.91%`** | **`100.00%`** | **`100.00%`** | **`97.80%`** |
| `v4.1.2` (`17.5` Rs) | **`97.50%`** | **`94.80%`** | **`100.00%`** | **`96.67%`** | **`100.00%`** | **`99.89%`** | **`99.91%`** | **`100.00%`** | **`100.00%`** | `97.60%` |
| `v4.1.4` (`17.6` Rs) | **`97.50%`** | **`94.80%`** | **`100.00%`** | **`96.67%`** | **`100.00%`** | **`99.89%`** | **`99.91%`** | **`100.00%`** | **`100.00%`** | `97.60%` |

### Spotlight Scenarios: Modern Fullband, SBR, Classic & AI Inflections

| Tag | `04_MP3_320` (`179`) | `10_VORBIS_Q8` (`179`) | `14_WMA_192` (`179`) | `R3_MP3_320_LAME_FULLBAND` (`179`) | `R3_AAC_320_FULLBAND` (`179`) | `R3_HE_AAC_64_SBR` (`179`) | `R3_OPUS_320_48K` (`179`) | `R3_AC3_384_48K` (`179`) | `dac_44k_full` (`125`) | `encodec_48k_24k` (`125`) | `ood_novasr_48k` (`125`) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `eb2b4a3` (`9.0`) | `1.12%` | `1.12%` | `5.59%` | `1.12%` | `1.12%` | `1.12%` | `29.05%` | `50.28%` | `17.60%` | `43.20%` | `1.60%` |
| `v2.2.0` (`9.7`) | `77.65%` | `18.44%` | `77.09%` | `15.08%` | `2.23%` | `38.55%` | `75.98%` | `97.21%` | `13.60%` | `56.80%` | `0.00%` |
| `v2.6.0` (`10.0`) | `91.06%` | `78.77%` | `98.32%` | `51.40%` | `66.48%` | `71.51%` | `92.18%` | `98.88%` | `17.60%` | `100.00%` | `0.00%` |
| `v2.7.0` (`11.0`) | `100.00%` | `99.44%` | `98.32%` | `98.88%` | `82.68%` | `71.51%` | `93.30%` | `98.88%` | `17.60%` | `100.00%` | `0.00%` |
| `v2.9.0` (`13.0`) | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `97.77%` | `100.00%` | `99.44%` | `100.00%` | `99.20%` | `100.00%` | `0.00%` |
| `v2.9.8` (`14.4`) | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `96.65%` | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `96.80%` | `0.00%` |
| `v2.11.1` (`15.1`) | `100.00%` | `100.00%` | `91.62%` | `100.00%` | `97.21%` | `100.00%` | `100.00%` | `99.44%` | `88.80%` | `83.20%` | `0.00%` |
| `v2.13.0` (`17.0`) | `100.00%` | `100.00%` | `89.94%` | `100.00%` | `99.44%` | `100.00%` | `100.00%` | `99.44%` | `100.00%` | `82.40%` | `96.00%` |
| `v3.0.2` (`17.3` Py) | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `99.44%` | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `91.20%` | `96.00%` |
| `v4.0.0` (`17.3` Rs) | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `99.44%` | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `91.20%` | `96.00%` |
| `v4.1.2` (`17.5` Rs) | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `99.44%` | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `91.20%` | `94.40%` |
| `v4.1.4` (`17.6` Rs) | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `99.44%` | `100.00%` | `100.00%` | `100.00%` | `100.00%` | `91.20%` | `94.40%` |

### Raw 4-Level Severity Migration (`MAESTRO v3` & Fake 24-bit)

Every release distinguishes 4 substantive verdict levels (`GENUINE LOSSLESS`,
`PROBABLY LOSSLESS`, `SUSPICIOUS`, `PROBABLE UPSCALE`) separately from
`indeterminate` / read errors (`0` observed across all chapters).

| Tag | `MAESTRO v3` (`n=140`) GEN / PROB_L / SUSP / UPSCALE | 24-bit Gain-Comb (`n=179`) CLEAN / SUSP / UPSCALE | 24-bit Micro-Dither (`n=179`) CLEAN / SUSP / UPSCALE |
|---|---:|---:|---:|
| `eb2b4a3` (`9.0`) | `3` / `29` / `6` / **`102`** | **`100`** / `77` / `2` | `0` / **`100`** / `79` |
| `v2.2.0` (`9.7`) | `0` / `13` / `8` / **`119`** | `0` / `111` / `68` | `0` / `0` / **`179`** |
| `v2.6.0` (`10.0`) | `0` / `21` / `7` / `112` | `0` / `110` / `69` | `0` / `0` / **`179`** |
| `v2.9.8` (`14.4`) | `1` / `22` / `7` / `110` | `0` / `117` / `62` | `0` / `0` / **`179`** |
| `v2.11.1` (`15.1`) | `1` / **`128`** / `11` / **`0`** | `0` / `117` / `62` | `0` / `0` / **`179`** |
| `v2.13.0` (`17.0`) | `1` / **`136`** / `3` / **`0`** | `0` / `117` / `62` | `0` / `0` / **`179`** |
| `v3.0.2` to `v4.1.4` | `1` / **`139`** / **`0`** / **`0`** | `0` / `117` / `62` | `0` / `0` / **`179`** |

### Head-to-Head Parity: Python vs Pure Rust (`v3.0.2` to `v4.1.4`, 30 Workers)

| Comparison | Raw 4-Level Agreement | Binary Agreement | Throughput Delta | Peak RSS Delta | Exact File-Level Divergences |
|---|---:|---:|---:|---:|---|
| **`v3.0.2` (Py `17.3`) vs `v4.0.0` (Rust `17.3`)** | **`5,297 / 5,299` (`99.96%`)** | **`5,298 / 5,299` (`99.98%`)** | **`6.51 -> 11.10 trk/s` (`+70.5%`, `1.71x`)** | **`5.85 -> 1.85 GB` (`-68.4%`, `3.16x` less RAM)** | `1` binary diff (`round1a/flashsr_mp3_128`, Python `GENUINE LOSSLESS` -> Rust `PROBABLE UPSCALE`, `+1 TP`) + `1` same-side diff (`round2/03_MP3_V0`, `PROBABLE UPSCALE` -> `SUSPICIOUS`). |
| **`v4.0.0` (Rust `17.3`) vs `v4.1.2` (Rust `17.5`)** | `5,297 / 5,299` (`99.96%`) | `5,297 / 5,299` (`99.96%`) | `11.10 -> 11.05 trk/s` (`-0.4%`) | `1.85 -> 1.85 GB` (`0.0%`) | `2` binary diffs (`round1a/ood_novasr_48k` on 2 solo-piano clips, `PROBABLE UPSCALE` -> `PROBABLY LOSSLESS`), reflecting the conservative multi-block `spectral_folding_bwe` guard introduced in Engine `17.4`. |
| **`v4.1.2` (Rust `17.5`) vs `v4.1.4` (Rust `17.6`)** | **`5,299 / 5,299` (`100.00%`)** | **`5,299 / 5,299` (`100.00%`)** | `11.05 -> 11.06 trk/s` (`+0.1%`) | `1.85 -> 1.86 GB` (`+0.5%`) | **`0` diffs** across all `5,299` files (observed verdict parity on this evaluation corpus). |

### Bonus Run Note: `v4.1.4` Album Coherence (`3,759` Album Files + `1,540` Standalone)

To quantify album-level coherence without contaminating the standalone series, a
separate 13th run executed **`v4.1.4` (`Engine 17.6`, 30 threads)** across all
`5,299` files while enabling `--batch --workers 30` (`apply_album_coherence`)
exclusively on the **`3,759` files organized across `315` album directories**
(`15` held-out CDs x `21` Round 2 and Round 3 scenarios), keeping the non-album
Round 1A (`1,250`) and Round 1B (`290`) sets standalone.

- **Exact verdict delta:** **`0` flips (`5,299 / 5,299 = 100.00%` identical raw
  and binary verdicts: `99.41%` TPR, `97.50%` TNR, `98.45%` Balanced Accuracy)**.
  Because standalone `v4.1.4` already achieved `179/179 (100.00%)` on the 15
  held-out clean CDs and `>= 99.89%` on Round 2/3 altered files, coherence had no
  remaining false positives to rescue in this subset. (On the broader 46-CD
  Mega-Arena 2.0 archive in [`docs/COMPARISON.md`](COMPARISON.md), which includes
  harder archival/acoustic CDs, album coherence added `+6 TN` and `+7 TP`, or
  `+0.30 pp` Balanced Accuracy.)
- **Wall-time overhead:** Spawning `315` per-album `--batch` subprocesses added
  process-tail latency (`14.01 min`, `6.30 trk/s`, `1.40 GB` Peak RSS) versus the
  single continuous `--analyze --workers 30` LPT pool (`7.99 min`, `11.06 trk/s`,
  `1.86 GB` Peak RSS).

---

## Experimental Protocol, Split Provenance & Reproducibility

- **Corpus structure (`5,299` distinct evaluation files, `33` scenarios, `0` DEV
  CDs; multiple variants derive from shared source recordings):**
  - **Round 3 Modern Surgical (`1,074` files, `6` scenarios x `179` held-out CD
    tracks):** Strictly post-hoc unseen test split generated on Dec 2 to 4, 2026
    after `v4.0.0` and `v4.1.2` were frozen (`R3_MP3_320_LAME_FULLBAND` encoded
    via `lame --silent --lowpass -1 -b 320` and SHA-256 verified distinct from
    `04_MP3_320`, `R3_AAC_320_FULLBAND`, `R3_HE_AAC_64_SBR`, `R3_OPUS_256_48K`,
    `R3_OPUS_320_48K`, and `R3_AC3_384_48K`).
  - **Round 2 15-CD Holdout (`2,685` files, `15` unique scenarios x `179`
    tracks):** Held-out physical CDs strictly disjoint from the 31 development
    CDs (`01_ORIGINAL`, `10` Classic Lossy scenarios = `1,790`, `3` Fake 24-bit
    scenarios = `537`, `1` Fake Hi-Res `96k` scenario = `179`; duplicate
    `05_MP3_320_FULLBAND` excluded). Aggregate holdout checks were reported during
    `v2.13.1` to `v2.13.2` release validation while tuning remained on the
    separate 31-CD development set.
  - **Round 1A (`1,250` files: `1,000` AI / neural across 8 generators + `250`
    clean 20 s controls) & Round 1B (`290` files: `140` `MAESTRO v3` + `150`
    `MUSDB18-HQ`):** Frozen external evaluation corpora with zero overlap with the
    31 development CDs. Transparency note: these splits are frozen benchmarks
    rather than strictly unseen across every late release, as aggregate failure
    modes observed in Engine `17.0`/`17.1` on `neural_clips_test125` (EnCodec on
    solo piano) and `MAESTRO v3` (`4.5-5.8 kHz` decay) directly motivated the
    `1,200 Hz` EnCodec comb and lower solo-piano decay calibration in Engine
    `17.2` (`v2.13.2`). All 12 git tags were frozen prior to executing this
    retrospective arena.
- **Hardware, concurrency & cache control:** Google Cloud `n2-highcpu-32`
  (32 vCPUs Intel Xeon @ 2.80 GHz, 32 GB RAM, Ubuntu 22.04 LTS, Linux
  `6.8.0-1074-gcp`). Uniform `30` workers across all 12 eras (`30` spawned
  Python worker processes with LPT file-size scheduling and
  `OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1 MKL_NUM_THREADS=1`, Python `3.10.12`,
  NumPy `2.2.6`, SciPy `1.15.3`, SoundFile `0.14.0`; `30` Rust threads via
  `--analyze --workers 30`, `rustc 1.100.1`, runtime AVX2+FMA). Historic code was
  extracted untouched via `git archive` and executed with **application-level
  track caches disabled** (`--no-cache` / `use_cache=False`; OS page cache was
  not manually flushed between chapters).
- **Peak RSS methodology & reconciliation with `docs/COMPARISON.md`:** Here, Peak
  RSS is sampled every `0.5 s` across the entire process tree (`/proc/<pid>/status`
  `VmRSS`). The `3.09 GB` (`3,089 MB`) Peak RSS listed for Engine `17.3` in
  [`docs/COMPARISON.md`](COMPARISON.md) came from an earlier pre-release `phase5c`
  (`v0.1.0`) binary executed on **Debian 12 (`Linux 6.1.0-56-cloud-amd64`)**,
  measured via `/usr/bin/time -v` (`ru_maxrss` kernel high-water mark) across all
  46 CDs (`11,508` files, peaking on the `1,168`-file *Clair Obscur: Expedition
  33* OST batch from the 31-CD block). On identical Ubuntu 22.04 LTS
  (`6.8.0-1074-gcp`) hardware and tagged releases, `v4.0.0` (`1.85 GB`), `v4.1.2`
  (`1.85 GB`), and `v4.1.4` (`1.86 GB`) exhibit virtually identical Peak RSS
  (matching `v4.1.2`'s `1.83 GB` in Mega-Arena 2.0 on Ubuntu 22.04).
- **Bridge provenance (`v4.1.2`):** Annotated tag `v4.1.2` (`35f2ec9`) points
  directly to commit `7374109` benchmarked in [`docs/COMPARISON.md`](COMPARISON.md)
  (`0` diff in `crates/` and across the full repository).
