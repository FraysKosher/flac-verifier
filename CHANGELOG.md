# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [4.4.1] - 2026-12-29

### Added

- **Container-Hygiene Smart View `ID3 Wrapper (FLAC)` (`crates/flac-verifier-desktop`, thanks to `@simbun`):**
  - Added a dedicated `"nonstandard_wrapper"` smart tag and sidebar Forensic View (`ID3 Wrapper (FLAC)` in EN / `Etiquetas ID3 (FLAC)` in ES) surfacing FLAC tracks wrapped in legacy ID3v2/ID3v1 tags so WiiM / DLNA collectors can locate and clean them up while keeping their authenticity verdicts (`GENUINE LOSSLESS`) intact and out of `Needs Review`.
  - Includes a one-time idempotent startup SQLite backfill (`smart_tags_v441_backfill`) so existing libraries populate immediately on upgrade without rescanning.
- **Informative `Encoder` (`meta.vendor`) Field across Desktop, Web, PDF, and Diagnostic JSON:**
  - Exposed sanitized `meta.vendor` (scrubbed for local paths and control characters, capped at 128 chars, strictly informational and never used in scoring) in `diagnostic.rs`, per-track PDF telemetry (`ENCODER` row in `report_pdf.rs`), Desktop Track Inspector (`library_db.rs::get_track`, `ui_v3/app.js`, `ui_v3/i18n.js`), and Web Track Inspector (`web/app.js`, `web/i18n.js`).
- **Standalone Quick Drop `Missing` Reconciliation on `Rescan` (`crates/flac-verifier-desktop/src/library_db.rs`, `scan_manager.rs`):**
  - Extended `enqueue_all_roots_scan()` to reconcile standalone albums promoted from Quick Drop (`root_id IS NULL`) when their parent drive/mount is verified online (`standalone_parent_mount_online`), marking deleted/emptied folders `is_missing = 1` and restoring `is_missing = 0` when they reappear without false alerts on unplugged USB drives or offline NAS shares.

### Changed

- **Expanded `Forensic Views > Corrupt MD5` to `Corrupt / Decode Errors` (`crates/flac-verifier-desktop`, thanks to `@simbun`):**
  - Broadened the `corrupt_md5` smart view (renamed `Corrupt / Decode Errors` in EN / `Corruptos / Errores` in ES) to include both `STREAMINFO` / WavPack MD5 mismatches AND mid-stream frame CRC-8/CRC-16 corruption or truncated-stream decode errors via `smart_tags_json` (preserving the `idx_tracks_sidebar_cover` index-only scan and auto-backfilling existing DBs), while strictly excluding `--no-md5` (`absent`), digital silence, `cancelled`, and all four non-corrupt container rejections (`Lossy AAC (.m4a)`, `WavPack hybrid (no .wvc)`, unsupported non-ALAC `.m4a`, and WavPack DSD).
- **Explicit Dynamic Range Method Labeling (`DR (peak/RMS)`) across Desktop, Web, and PDF (`crates/flac-verifier-core/src/report_pdf.rs`, `ui_v3/`, `web/`, thanks to `@dtc`):**
  - Clarified DR labels, tooltips, and the PDF cover methodology note to state explicitly that the informational DR value measures a **windowed mono peak-to-RMS crest factor (loudest 20% of 3 s blocks; differs from TT-DR / EBU R128 LRA)** without changing the underlying calculation.

### Verification

- **Engine & Schema Freeze (`ENGINE_VERSION = "18.0"`, `SCHEMA_VERSION = 3` unchanged):** verified `0` bytes changed in core DSP modules (`spectral.rs`, `hires.rs`, `lattice.rs`, `pillars.rs`, `fft.rs`, `bits.rs`, `verdict.rs`), requiring zero library rescans for existing users.
- **Expanded Test Suite:** **279 native Rust tests** on Windows (`278` on Unix; `225` core tests with `--features lab-telemetry`), strict zero-warning Clippy (`-D warnings`), rebuilt `wasm32 +simd128` release binary (`web/flac_verifier_wasm.wasm`), and **64 passing Web Node/WASM tests** (`58` core/WASM/scheduler/UI/i18n + `6` bilingual SEO/guide checks, plus `1` optional skipped corpus parity test).

## [4.4.0] - 2026-12-27

### Added

- **Multi-Format Lossless Support on Frozen Engine `18.0` (`crates/flac-verifier-core`, zero C/DSP dependencies, single-pass bounded-memory streaming):**
  - **Unified format abstraction (`audio_io.rs`):** introduced `AudioFormat` (`Flac`, `Wav`, `Aiff`, `Alac`, `WavPack`), `PcmStreamLayout`, magic-byte container sniffing, and unified planar streaming dispatch while keeping `spectral.rs`, `hires.rs`, `lattice.rs`, `pillars.rs`, `fft.rs`, and `bits.rs` 100% untouched (`0` bytes changed; `ENGINE_VERSION = "18.0"`, `SCHEMA_VERSION = 3` unchanged).
  - **Pure-Rust WAV / RF64 (`wav_io.rs`) & AIFF / AIFC (`aiff_io.rs`):** added streaming planar decoders supporting 8/16/24/32-bit integer PCM, 32-bit IEEE float PCM (`is_float_pcm = true` with `FLOAT_PCM_BDI_SKIPPED_NOTE` so float containers never trigger false `fake_24bit` findings), `WAVE_FORMAT_EXTENSIBLE`, RF64 (`ds64`), AIFC (`NONE`, `sowt`, `fl32`), RIFF `LIST INFO` / ID3v2 tags, and bounded embedded cover art (`<= 25 MiB`).
  - **Apple Lossless ALAC `.m4a` + explicit AAC-in-`.m4a` detection (`alac_io.rs`):** added a bounded pure-Rust ISO-BMFF atom walker (`depth <= 16`, `moov <= 64 MiB`, `ilst <= 32 MiB`, `covr <= 25 MiB`, `1 <= frame_length <= 65_536`) paired with `symphonia` (`default-features = false`, `alac` codec only, zero C dependencies) for 16/24/32-bit mono/stereo/multichannel planar streaming, `ilst` metadata tags, and `covr` artwork extraction. Fast header probing (`probe_m4a_codec_reader`, `is_lossless_m4a_path`) distinguishes genuine ALAC from lossy AAC (`mp4a`) inside `.m4a`: Desktop library scans silently skip AAC `.m4a` files (just like `.mp3`), while Quick Drop, CLI, and Web surface a clear bilingual `"Lossy AAC inside .m4a container (not ALAC lossless)"` notice with an exact `"M4A (AAC)"` container label.
  - **Pure-Rust WavPack `.wv` / `.wvc` with native MD5 verification (`wavpack_io.rs`, 0 new crates):** added a 100% pure-Rust streaming v4/v5 WavPack decoder covering `fast`, `normal`, `high`, and `very high` lossless modes, mono/stereo/`JOINT_STEREO`/`FALSE_STEREO`/multichannel, 8/16/24/32-bit integer and 32-bit IEEE float PCM, APEv2 tags + `Cover Art (Front)` (`<= 25 MiB`) + ID3v1 fallback, single-pass native MD5 verification (`ID_MD5_CHECKSUM` `0x26`, `AudioFormat::WavPack.supports_md5() == true`), combined on-disk `.wv` + `.wvc` lossless decoding, and explicit rejection of standalone hybrid lossy `.wv` streams (`"WavPack hybrid lossy stream (missing .wvc correction file)"`).
  - **Container-aware Stream Integrity (`Md5Status::NotSupported`):** added `not_supported` MD5 state (`Not supported by container (WAV/AIFF/ALAC)`) across core results, PDF reports, Desktop Studio, and Web UI (`EN` / `ES`) so containers without native checksums are distinguished honestly from FLAC/WavPack streams with absent or mismatched MD5 hashes.
- **Full Desktop, CLI, PDF & Web WASM SIMD128 Integration (`crates/flac-verifier-cli`, `crates/flac-verifier-wasm`, `crates/flac-verifier-desktop`, `web/`):**
  - Enabled `.wav`, `.aif`/`.aiff`, `.m4a` (ALAC), and `.wv` across CLI (`--path`, `--analyze`, `--batch`, `--pdf`, `--png`), Desktop file pickers, Quick Drop, `discover_albums`, cover extraction, SQLite caching (with zero-overhead `format` and `is_float_pcm` track projections), multi-format PDF cover/methodology labels, and Web drag-and-drop / `<input accept>` (skipping macOS AppleDouble `._*` stubs) with bilingual `EN` / `ES` labels and `flac_verifier_wasm.wasm` SIMD128 (`1,414,765` B raw / `479,764` B gzip-9, `~469 KB`).

### Fixed

- **Live-Scan Scroll Preservation in Desktop Studio (`crates/flac-verifier-desktop/ui_v3/app.js`, thanks to `@rccarguy`):**
  - Updated `flushLibraryViewRefresh()` to pass `{ preserveScroll: true }` to `refreshCurrentView()`, preserved and clamped `#viewport.scrollTop` right before DOM replacement (after async IPC queries resolve) across Albums Grid/List, Album Detail, All Tracks, and Needs Review, and extended live scroll preservation to Quick Drop `scheduleQuickDropRender()` and terminal/PDF refresh handlers so active background scans never snap the viewport back to the top.

### Verification

- **5-Format Bit-Exact Parity (`FLAC == WAV == AIFF == ALAC == WavPack`):** verified across 10 real tracks (16-bit/44.1 kHz, 24-bit/96 kHz, genuine lossless, and MP3 transcodes) via `ffmpeg` + `flac-verifier-rs --analyze --mode full --no-cache` with **`0` differences** in `veredicto`, `score`, `esp.finding_codes`, `dr`, and `bdi` effective resolution (`md5.estado = match` on FLAC and WavPack with `0x26`, `not_supported` on WAV/AIFF/ALAC, and explicit AAC-in-`.m4a` control detection).
- **Engine Freeze & Test Suite (`ENGINE_VERSION = "18.0"`, `SCHEMA_VERSION = 3` unchanged):** verified `0` bytes changed in `spectral.rs`, `hires.rs`, `lattice.rs`, `pillars.rs`, `fft.rs`, and `bits.rs`, expanding automated coverage to **276 native Rust tests** on Windows (`275` on Unix; `224` core tests with `--features lab-telemetry`), strict zero-warning Clippy, `wasm32 +simd128` release build, and **63 passing Web Node/WASM tests** (`57` core/WASM/scheduler/UI/i18n + `6` bilingual SEO/guide checks, plus `1` optional skipped corpus parity test).

## [4.3.2] - 2026-12-27

### Fixed

- **Linux WebKitGTK 2.42+ Black-Window Rendering on Startup (`crates/flac-verifier-desktop/src/main.rs`, `src/lib.rs`, thanks to `u/PvXig`):**
  - Defaulted `WEBKIT_DISABLE_DMABUF_RENDERER=1` at the very start of `main()` on Linux (before GTK/WebKitGTK initializes or any threads are spawned) to prevent blank/black windows on affected Linux GPU drivers and compositors (reported on Debian 13).
  - Preserved any explicit non-empty user override (`WEBKIT_DISABLE_DMABUF_RENDERER=0`, `1`, or custom values), logged the startup decision when debug logging is enabled, updated the stale doc-comment (`Engine 17.6` -> `Engine 18.0`), and added cross-platform unit test coverage (`linux_webkit_dmabuf_default_respects_user_overrides`).
- **Verification & Engine Freeze (`ENGINE_VERSION = "18.0"`, `SCHEMA_VERSION = 3` unchanged):**
  - Zero-byte diff across `crates/flac-verifier-core/`, `crates/flac-verifier-cli/`, `crates/flac-verifier-wasm/`, and `web/flac_verifier_wasm.wasm`.
  - Expanded test coverage to **239 native Rust tests** on Windows (`238` on Unix) and **56 passing Web Node/WASM tests** (`50` core/WASM/scheduler/UI/i18n + `6` bilingual SEO/guide checks, plus `1` optional skipped corpus parity test).

## [4.3.1] - 2026-12-21

### Added

- **Large-Library Triage UX for Desktop Studio (`crates/flac-verifier-desktop`, `ui_v3/`, thanks to `u/blinker57`):**
  - **Albums scroll preservation & last-opened highlight:** opening an album detail view now records the exact `#viewport.scrollTop`, active `rootFilter`, `pill`, `search`, sort mode, and Grid/List layout; returning via `#btn-back`, mouse side Back button, or `Alt+Left` restores the exact filter context and clamped scroll position without jumping to the top, falls back to `scrollIntoView({ block: "center", behavior: "instant" })` when Grid/List mode or layout height changes, handles deleted/pruned albums safely, and highlights the last-opened card or row with `.is-last-opened` (distinct from `.is-selected`) until the user clicks empty space, presses `Escape`, switches sidebar sections, or selects/opens another album.
  - **High-contrast scrollbar ergonomics in dark and light themes:** added dedicated `--scrollbar-track`, `--scrollbar-thumb`, `--scrollbar-thumb-hover`, and `--scrollbar-thumb-active` theme tokens, increased scrollbar width to `11px` (`12px` in `#viewport`), made the thumb clearly visible at rest with `min-height: 44px` / `min-width: 44px` for 2,000+ album libraries (without `scrollbar-width: thin`), and prevented unwanted horizontal scroll in `#viewport`.
  - **Per-album issue percentage and deterministic `issue_pct` sorting (SQLite schema `v3` unchanged):** exposed `issue_count = flagged_count + suspicious_count` and `issue_pct` (safe `0.0` when `track_count = 0`) in `LibraryDb::get_album` and `LibraryDb::query_albums`, added `"issue_pct"` to `VALID_ALBUM_SORTS` and `query_albums_limited` with deterministic tie-breakers (`issue_pct`, `issue_count`, `flagged_count`, `artist`, `title`, `id`), added the `Issue %` / `% de problemas` sort option (descending by default, reversible via `#btn-albums-sort-dir` and the List table header), and displayed clean rounded percentages (`<1%` for sub-1% boxsets) with detailed tooltips in both Albums Grid badges and Albums List rows while keeping clean albums uncluttered.
- **Verification & Engine Freeze (`ENGINE_VERSION = "18.0"`, `SCHEMA_VERSION = 3` unchanged):**
  - Zero-byte diff across `crates/flac-verifier-core/`, `crates/flac-verifier-cli/`, `crates/flac-verifier-wasm/`, and `web/flac_verifier_wasm.wasm`.
  - Expanded test coverage to **238 native Rust tests** on Windows (`237` on Unix) and **56 passing Web Node/WASM tests** (`50` core/WASM/scheduler/UI/i18n + `6` bilingual SEO/guide checks, plus `1` optional skipped corpus parity test).

## [4.3.0] - 2026-12-18

### Added

- **Desktop Missing-Album Reconciliation on `Rescan` (`crates/flac-verifier-desktop`, SQLite schema `v3`, thanks to `u/blinker57`):**
  - Added chained SQLite schema migration `v1 -> v2 -> v3` (`is_missing`, `missing_since`, `idx_albums_is_missing`) that upgrades existing `v2` databases additively without re-running the `v1 -> v2` table rebuild or losing composite `album_key` identities or `Reviewed` history.
  - Added root-scoped missing-album reconciliation during `Rescan` (`LibraryDb::reconcile_root_missing_albums`) guarded by `fs::read_dir(root_path).is_ok()` so offline SMB/NAS/external drives never falsely flag albums as missing; albums that reappear on disk clear `is_missing` automatically.
  - Added dimmed `Missing` badges in Desktop Album Grid/List, contextual `Prune missing albums` action (`fv_prune_missing_albums` IPC command + cover/PDF cache cleanup), and `up_to_date` UI refresh/toasts with full `EN` / `ES` localization.
- **Forensic UX Clarity across Desktop & Web (`crates/flac-verifier-desktop/ui_v3/`, `web/`):**
  - Added `EN` / `ES` contextual guidance in Desktop and Web Track Inspectors when a file fails with `truncated FLAC stream`, explaining early EOF / cut downloads and how to cross-check with `flac -t` or foobar2000 Verify Integrity (leaving the core decoder untouched; thanks to `u/Thomas_the_chemist`).
  - Clarified `PROBABLY LOSSLESS` (`Prob. Lossless`) chips and inspector headers as a **Pass** (not a warning) with tooltips and subtitle hints, and added concise *Forensic Evidence* micro-help explaining why acoustic notes appear on passing tracks (thanks to `u/blinker57` and `u/NicholasLabbri`).

### Changed

- **Forensic Engine bumped from `17.6` to `18.0` (`crates/flac-verifier-core`, validated candidate `0000`: Engine `17.7` audit fixes + `H02.1` + `NH1.1`):**
  - **Engine `17.7` forensic audit fixes (Fixes 1-5):** hardened spectral ceiling, filterbank lattice, and Hi-Res boundary edge cases alongside `ScoreLedger` evidence-family consistency, backed by permanent characterization tests (`audit_176_characterization.rs`) and a workspace `fuzz/` harness (`fuzz_bits`, `fuzz_diagnostic_pdf`, `fuzz_fft`, `fuzz_flac_io`, `fuzz_hires`).
  - **Hi-Res / DSD Stage 0.1 & 0.2 V1 protection (`H02.1`, `hires.rs`, `spectral.rs`, `verdict.rs`):** decoupled observability from pair-level evaluation and added the Stage 0.2 V1 stopband/jump guard to prevent double-penalizing genuine Hi-Res / DSD studio roll-offs and `kaiser12` ultrasonic transitions.
  - **Non-finite numerical hardening (`NH1.1`, `spectral.rs`, `hires.rs`, `lattice.rs`, `pillars.rs`, `bits.rs`, `verdict.rs`):** hardened internal DSP and scoring paths against `NaN` and `+/-Inf` inputs while preserving exact behavior on valid FLAC streams, covered by permanent tests (`numerical_hardening.rs`, `c7_contract.rs`, `e18_candidate_0000_contract.rs`). Preserves the documented residual `C7` direct-API boundary (`c7_contract.rs`).
  - **Compile-time gated `lab-telemetry` feature (`crates/flac-verifier-core`, `crates/flac-verifier-cli`):** added an opt-in `#[cfg(feature = "lab-telemetry")]` diagnostic channel (`esp._lab`) with verified 100% A/B parity (`0` diffs across all `6,422` blind `TEST` tracks once `_lab` is stripped).
  - **Pre-release synchronization (`4.3.0` / `ENGINE_VERSION = "18.0"`):** updated workspace crate versions, `tauri.conf.json`, `updater.rs`, `installer/flac_verifier.iss`, `.github/workflows/release.yml`, Desktop/Web UI labels, and rebuilt `web/flac_verifier_wasm.wasm` (`SIMD128`, `117` `0xfd` functions, `1,228,596 B` raw / `~402 KB` gzip-9).

### Verification & Known Trade-offs

- **Blind single-shot holdout validation (`TEST`, `n = 6,422` tracks across `C = 61` lineage-disjoint connected components, `0` lineage overlaps with development sets):** passed all Tier 1 and Tier 2 acceptance gates (`OUTCOME = GO`, `46/46` Tier 2 readings, `0/6,422` verdict/score/finding-code discordances vs `17.7` and `17.6`; `TEST_CLEAN` `TNR_no_strong = TNR_strict = 97.541%` component-macro / `99.190%` micro with `0` abstentions and `0` new strong alerts; `POS_STRICT` `TPR_any = 99.330%`, `TPR_strong = 85.730%`). Honest statistical bounds: `C = 61 < 2,995` does not certify a binomial `FPR < 0.1%`, and `TEST_CLEAN` contains `0` native `> 48 kHz` clean tracks.
- **Multi-architecture parity & performance trade-off:** verified exact `218/218` parity on native `ARM64 NEON` vs `Windows x86_64` (`217/217` vs `Linux x86_64`) and `WASM32` scalar / SIMD128 (`0` new discrepancies beyond previously characterized cross-platform edge cases). Measured local single-track analysis overhead is `+2.31%` vs `17.7` (`+2.77%` vs `17.6`; `+6.46%` on mono `n = 15`) with near-identical peak RSS (`+0.023 MiB` median), explicitly accepted as an engineering trade-off for numerical robustness.
- **Test coverage:** expanded to **237 native Rust tests** on Windows (`236` on Unix; `192` core tests with `--features lab-telemetry`), strict zero-warning Clippy, byte-identical `wasm32 +simd128` release build, and **54 passing Web Node/WASM tests** (`48` core/WASM/scheduler/UI/i18n + `6` guide/SEO, plus `1` optional skipped corpus parity test).

## [4.2.3] - 2026-12-08

### Added

- **Client-Side `EN` / `ES` Localization (`crates/flac-verifier-desktop/ui_v3/`, `web/`, `settings.rs`):**
  - Added full client-side English (default) and Spanish (`i18n`) dictionaries across Desktop Studio (`ui_v3/i18n.js`, 485 keys) and Web (`web/i18n.js`, 171 keys) with natural Spanish audio forensic terminology, covering navigation, verdicts/labels, tooltips, modals, `forensic_evidence()` lines, album coherence summaries, and interactive spectrogram overlay markers.
  - Added language selectors in Desktop Settings (`#sel-settings-language`, persisted via `V3Settings.language` + `fv_lang`) and the Web topbar (`#lang`, persisted via `fv_lang` with `SecurityError` hardening), dynamically updating `<html lang>` and live re-rendering active views, tables, modals, and spectrograms without losing scan state or reloading.
  - Added `cargo:rerun-if-changed=ui_v3` in `crates/flac-verifier-desktop/build.rs` and an embedded-asset verification test (`tauri_context_embeds_all_ui_v3_assets_including_i18n`) confirming `ui_v3/i18n.js` loads in the compiled binary; updated `web/sw.js` (`BRAND_REV = 'v8'`) to pre-cache `./i18n.js`.
  - Preserved `crates/flac-verifier-core` (`ENGINE_VERSION = "17.6"`), forensic finding codes, PDF/PNG core reports, and public JSON/NDJSON protocol keys untouched.

### Fixed

- **WebKitGTK / WKWebView `Shift+Click` Native Blue Text Selection (`crates/flac-verifier-desktop/ui_v3/`, fixes #33):**
  - Added `-webkit-user-select: none;` alongside `user-select: none;` on `html, body` and selectable track/album row and list elements in `ui_v3/styles.css` (preserving normal text selection in `input`, `textarea`, `.ev-item`, and modal path pills).
  - Added `e.preventDefault()` on `Shift+mousedown` and `window.getSelection()?.removeAllRanges()` in `Shift+Click` range selection handlers across track tables, album grids, and album lists in `ui_v3/app.js`.
- **Windows Silent Installer `/AUTORELAUNCH` Gating for WinGet (`installer/flac_verifier.iss`, `crates/flac-verifier-desktop/src/updater.rs`):**
  - Gated silent `[Run]` GUI relaunch in `installer/flac_verifier.iss` behind `ShouldAutoRelaunch` (`/AUTORELAUNCH`) so unattended package-manager installs (such as `winget install --silent`) do not unexpectedly spawn the foreground GUI, while keeping `ie4uinit.exe -show` icon cache refresh intact in `CurStepChanged`.
  - Updated `INNO_SILENT_UPDATE_ARGS` in `updater.rs` so the built-in 1-click auto-updater explicitly passes `/AUTORELAUNCH`, with alignment tests against `installer/flac_verifier.iss` and `.github/workflows/release.yml`.

## [4.2.2] - 2026-12-06

### Added

- **1-Click CC0 Web Demo Comparison (`web/samples/`, `web/`):**
  - Added a prominent **Try an example** CTA next to the Web Quick Drop zone that fetches two bundled 12-second 16-bit / 44.1 kHz CC0 1.0 audio fixtures (`demo_lossless_reference.flac` and `demo_mp3_320_transcode.flac`, from Cacotopos - "Vortex of leaves") and runs Engine `17.6` locally in WebAssembly SIMD128.
  - Added a post-demo comparison callout highlighting that both files pass `STREAMINFO MD5` integrity (`Verified (MD5 match)`) while only `demo_mp3_320_transcode.flac` triggers `PROBABLE UPSCALE` (`PQMF-576 (MP3)` lattice + `20 kHz` shelf), auto-selects the transcode track for immediate spectrogram inspection, and provides post-demo CTAs to analyze user files or download the Desktop app.
  - Updated `web/sw.js` (`BRAND_REV = 'v6'`) for runtime caching of `/samples/` and `web/tools/assemble.sh` to bundle `web/samples/` into the static GitHub Pages output.
- **Bulk Track Review Actions & Multi-Selection UX (`crates/flac-verifier-desktop`, fixes #33):**
  - Added `LibraryDb::set_tracks_reviewed(&[i64], bool, Option<&str>)`, Tauri command `fv_set_tracks_reviewed`, and `tauri-bridge.js` `set_tracks_reviewed` to mark or restore multiple tracks in a single SQLite transaction while preserving per-track notes (`note: None`), updating album `reviewed_count` aggregates and sidebar counts atomically.
  - Added `Click` / `Ctrl+Click` / `Cmd+Click` / `Shift+Click` track range selection, right-click `#track-ctx-menu` context menu, subtle `#tracks-select-bar` bulk action toolbar, and `Esc` / click-outside dismissal across `Needs Review`, `All Tracks` (including forensic smart filters), and `Album Detail`.

### Changed

- **FLAC Decoder Resilience & Actionable Decode Errors (`crates/flac-verifier-core`, `crates/flac-verifier-wasm`, fixes #32, `ENGINE_VERSION = "17.6"` unchanged):**
  - Added unified `FlacWrapperInfo` and `FlacSliceReader` virtual stream slicing in `flac_io.rs` so non-standard leading ID3v2 headers (with optional footer flags and 64 MiB syncsafe cap) and trailing 128-byte ID3v1 `TAG` trailers are skipped safely without corrupting `STREAMINFO MD5`, `audio_data_offset`, or spectrogram bounds, surfacing a non-penalizing notice in `notes` while leaving `eval.score` and `ENGINE_VERSION = "17.6"` untouched.
  - Fixed mid-stream `claxon::Error::Unsupported` (such as Rice escape `11111` / verbatim residual partitions) fallback into the pure-Rust RFC 9639 decoder (`decode_rfc9639_frames(..., skip_initial_samples)`) with zero sample double-counting across both `stream_flac_blocks_reader_cancellable` and `stream_flac_planar_cancellable`.
  - Classified `FlacIoError` failures into clear actionable messages distinguishing truncated streams (`truncated FLAC stream ...`) from damaged bitstream/CRC frames (`corrupt FLAC bitstream ...; tolerant media players may skip damaged audio`).
  - Rebuilt `web/flac_verifier_wasm.wasm` with `+simd128` so browser WASM includes the full ID3v2/ID3v1 and Rice-escape decoder resilience fixes.
- **Desktop Review Queue Scroll Preservation & Smart Advancement (`crates/flac-verifier-desktop/ui_v3/`):**
  - Preserved `#viewport.scrollTop` across track selection, inspector updates, and review state transitions inside `renderVirtualizedTrackTable` and `applyTracksReviewed`.
  - Added smart advancement in `Needs Review`: reviewing the currently inspected track advances cleanly to the next remaining unreviewed track at the same list position without jumping to the top, while reviewing another track via right-click keeps the currently inspected track open.
- **2-Axis Visual Clarity: Stream Integrity (MD5) vs Origin Analysis (`web/`, `ui_v3/`, `report_pdf.rs`):**
  - Separated `Stream Integrity (MD5)` (`Verified (MD5 match)`, `Corrupt (MD5 mismatch)`, `Not embedded (no MD5)`, `Not verifiable at bit depth`) from `Origin Analysis` (`No lossy evidence detected`, `Lossy or upscale evidence detected`, `Review recommended`, `Inconclusive`) across the Web Inspector, Web FAQ, Desktop Track Inspector, and pure-Rust PDF 1.4 reports (`ORIGIN ANALYSIS - VERDICT`, `STREAM INTEGRITY (MD5)`).
  - Added the mandatory provenance caveat explaining that a valid MD5 proves uncorrupted container storage rather than lossless provenance and that no detected artifacts does not rule out every transparent lossy master, plus a highlighted notice when a track has `MD5 match` alongside `PROBABLE UPSCALE` or `SUSPICIOUS`.

## [4.2.1] - 2026-12-06

### Changed

- **Full-Stack Performance & Throughput Architecture (`ENGINE_VERSION = "17.6"` unchanged, 0 forensic regressions):**
  - **Mega-Arena 2.0 (`n2-highcpu-32`, 32 vCPUs Intel Xeon Cascade Lake, Debian 12, `11,508` timed archive):** completed all `11,508` real FLAC files in **`11.87 min` (`712.5 s`, `16.15 trk/s`)** — **`+54.7%` faster** than `v4.1.2` (`18.38 min` / `10.44 trk/s`), **`1.66×`** faster than `v4.0.0` Rust `17.3` (`19.73 min`), **`3.94×`** vs Python `17.3` (`46.81 min`), **`6.03×`** vs LAC `2.0.5` (`71.69 min`), **`9.61×`** vs FLAC Detective `2.6.1 (+ML)` (`114.07 min`; **`10.05×`** in Round 2), and **`16.8×`** higher per-track throughput than `auCDtect -m0`. Peak RSS on 30 threads dropped **`-35.5%`** on the same Debian 12 OS/glibc (`3,089 MiB -> 1,991 MiB`, `-1,098 MiB`).
  - **Single-Pass Planar Decoding & Phase 1 Fusion (`flac_io.rs`, `bits.rs`, `lib.rs`):** introduced `stream_flac_planar_cancellable` over cache-hot planar channel slices fusing `STREAMINFO MD5`, AccurateRip (`vpmuludq`), DR, clipping, forensic bit-depth accumulators, STFT, and spectrogram capture in a single pass (eliminating the interleaved 2 MiB slab and redundant passes); added slicing-by-8 CRC-8/CRC-16, unrolled RFC 9639 LPC/Rice decoding, and single-open combined header + Vorbis + cover metadata reads.
  - **Portable Runtime SIMD (`AVX2`, `aarch64 NEON`, `wasm32 simd128`) & Plan Caching (`fft.rs`, `spectral.rs`, `hires.rs`):** added bounded LRU caches for RFFT/DCT-4/Radix-2 plans, batched 4-stereo-frame R2C unpacking (`r2c_batch4_stereo_unpack_and_accum`), new runtime-detected **ARM64 NEON** kernels across 8 core modules (validated natively on Apple Silicon CI), `wasm32` `simd128` DSP kernels, and `O(N)` `percentile_in_place` — preserving non-FMA IEEE-754 rounding discipline where needed for bit-exact parity.
  - **Pillars, Lattice, Spectrograms & Reports (`pillars.rs`, `lattice.rs`, `spectrogram.rs`, `report_png.rs`, `report_pdf.rs`):** added reusable `LatticeWorkspace` arenas, bit-exact `O(N log k)` dual-heap `sliding_median_edge`, `OnceLock` `rfft_36` tables, cache-friendly PQMF-576, SIMD decimation/quantization (`maxPixelDiff = 0`), vectorized PNG Sub filter + slicing-by-8 CRC-32, and direct PDF serialization without hot-loop `format!`.
  - **Work-Stealing Batch, Cache & Single-Pass CLI (`batch.rs`, `cache.rs`, `verdict.rs`, `cli/main.rs`):** raised default worker ceiling to `MAX_WORKERS = 16`, moved cache probing inside parallel workers with work-stealing LPT dispatch, indexed `apply_album_coherence` with `HashMap`, eliminated `Value::clone()` on cache writes, and captured spectrograms in a single pass for CLI `--png`/`--pdf` (**`3.01×`** faster end-to-end on `--png --pdf`, **`8.40×`** faster warm batch cache).
  - **WebAssembly SIMD128 & Web UI (`flac-verifier-wasm`, `web/`):** added a reusable bounded `8 MiB` input buffer (`fv_ensure_input_buf`), zero-copy `gridBytes` transfer, bounded worker prefetch, and `rAF` + `DocumentFragment` table rendering (**`1.32×`–`1.56×`** faster WASM analysis, **`11×`–`46×`** faster DOM table rendering; `web/flac_verifier_wasm.wasm` is `~378 KB` gzip-9 / `1,114 KB` raw due to the new `simd128` kernels and CRC tables).
  - **Desktop Studio & `ui_v3/` (`scan_manager.rs`, `library_db.rs`, `covers.rs`, `spectrogram_bridge.rs`, `ui_v3/`):** 2-album lookahead work-stealing scan pool with immediate track-level Pause/Resume, Windows `THREAD_PRIORITY_BELOW_NORMAL` background workers + 1-thread Desktop Auto headroom (keeping on-demand planar spectrograms responsive during active scans), accurate Stopped/incremental Rescan UX, single-pass `.specz` capture when `library_pdf = true` (**`3.49×`–`3.76×`** faster root scan & cold PDF), single-open cover/metadata reads, SQLite `prepare_cached` + consolidated WAL transactions, and `rAF` event coalescing + `Uint32Array` Magma LUT in `ui_v3/`.
  - **Packaging & Docs (`release.yml`, `bug_report.yml`, `README.md`, `CONTRIBUTING.md`, `docs/REFERENCE.md`):** aligned Linux AppImage release asset naming to `FLAC_Verifier_4.2.1-x86_64.AppImage` per AppImageHub conventions (PR #13121), modernized `.github/ISSUE_TEMPLATE/bug_report.yml` for Tri-OS Rust/Web/CLI targets, and refreshed contributor/reference docs to Engine `17.6` (`v4.2.1`).
  - **Verification:** verified track-by-track A/B parity across **8,407 real FLAC files** against `v4.2.0` (`0` diffs in `veredicto`, `score`, `finding_codes`, `familias_evidencia_lossy`, `md5`, `accuraterip`, `bdi`, `clip`, `silence`, `coherencia_album`, and `meta`; `SpectrogramGrid maxPixelDiff = 0` and byte-identical PNGs), and expanded test coverage to **168 native Rust tests** (Windows; 167 Unix) and **30 Web Node/WASM tests** with strict Rust `1.100` zero-warning Clippy (`as_chunks`).

## [4.2.0] - 2026-12-05

### Added

- **"Falcon Precision" Visual Identity & Offline Typography (`assets/brand/`, Desktop `ui_v3/`, Web & Icons):**
  - Replaced the legacy `Logo/` asset folder with a complete vector SVG identity kit (`assets/brand/`) featuring the 360° Falcon mark, geometric `FLAC VERIFIER` wordmarks, adaptive light/dark SVG favicon, 7-layer Windows `icon.ico`, 11-chunk macOS `icon.icns`, and refreshed `web/social-preview.png`.
  - Bundled 100% offline **Inter** (`latin` + `latin-ext`) and **JetBrains Mono** WOFF2 variable fonts in both Desktop (`ui_v3/fonts/` under strict `font-src 'self'` CSP) and Web (`web/fonts/` with `assemble.sh` packaging and `sw.js` `BRAND_REV = 'v5'` cache eviction).
  - Updated Desktop and Web themes to Obsidian Ink (`#101113`) dark & editorial paper light surfaces with Signal Orange (`#F15A24`) precision accents, matching Windows DWM titlebar tinting, and added `build.rs` `rerun-if-changed` directives for icon/config rebuilds.
- **Single-Pass WebAssembly Endpoint (`crates/flac-verifier-wasm`, `web/`):**
  - Added `fv_analyze_and_spectrogram` (`analyzeFlacAndSpectrogram`) to decode and analyze a track plus build its `720×320` spectrogram grid in a single bounded-memory pass, eliminating redundant second-pass decoding in Web Workers while keeping legacy endpoints intact.
- **AUR Publish Workflow (`.github/workflows/aur.yml`, credit to `@weiss-d`, #29):**
  - When a stable release is published, CI automatically updates the Arch Linux AUR package [`flac-verifier-bin`](https://aur.archlinux.org/packages/flac-verifier-bin), verifies the release SHA-256 checksums, test-builds with `makepkg`, runs `flac-verifier-rs --version`, and pushes cleanly when `AUR_SSH_PRIVATE_KEY` is configured.

### Changed

- **Swiss Editorial Pure-Rust PDF 1.4 Forensic Reports (`crates/flac-verifier-core/src/report_pdf.rs`, `library_db.rs`):**
  - Redesigned cover, per-track telemetry, and overall summary pages with pure PDF 1.4 vector Falcon mark & `FLAC` wordmark, modal album format line, executive audit conclusion, 3-column methodology note, plain-language verdict guide, prominent framed Magma spectrograms, and clean track display titles stripping disc/track prefixes (`01-12 ... .flac`) across both album and single-file reports while preserving numeric song titles (`1989`, `7 Rings`, `2-Step`).
  - Parallelized spectrogram decode, RGB render, and zlib level-2 compression across tracks via `std::thread::scope`, cutting 12-track PDF generation from `573.6 ms -> 24.5 ms` (**23.4×**) cached and `1,378.0 ms -> 169.2 ms` (**8.1×**) uncached.
- **Core DSP, FLAC I/O, Web & Desktop SQLite Performance Pass (zero forensic regression, `ENGINE_VERSION = "17.6"` preserved):**
  - **DSP & Pillars (`fft.rs`, `pillars.rs`, `spectral.rs`, `lattice.rs`):** added runtime-detected AVX2+FMA and WASM SIMD128 radix-4 FFT/RFFT kernels (**3.31×** faster `RFFT4096`), replaced 3× 524K FFT decimation with a `OnceLock`-cached polyphase FIR filter (**56.8×** faster on `262k` blocks), fused `track_hires_unclip` into STFT windowing with guarded `prod8_log10`, and added AVX2+FMA PQMF MDCT-36 + 48 kHz subband caching + zero-copy `score_pqmf_576_subbands`.
  - **FLAC I/O, Accumulators & Reports (`flac_io.rs`, `bits.rs`, `batch.rs`, `lib.rs`, `spectrogram.rs`, `report_png.rs`):** added `const` CRC-8/16/32 lookup tables, unrolled RFC 9639 Rice/LPC decoders, single-open `64 KiB` `BufReader` streaming, stack-chunked MD5, sparse `fixed_mode` spectrogram extraction, and buffer reuse — yielding **+55% to +76% real-world throughput** (`241.4 MB/s` vs `155.7 MB/s` across 89 real Mega-Arena FLACs / `2.66 GB` with `0/89` verdict, score, finding-code, or MD5 diffs).
  - **Web/WASM (`web/`):** zero-copy typed array views, Largest-Processing-Time (LPT) worker dispatch preserving natural track order, and tuned default worker pool (**+68% to +77% MB/s**, `maxPixelDiff = 0`, `~338 KB` gzip-9).
  - **Desktop SQLite & UI (`library_db.rs`, `main.rs`, `covers.rs`, `spectrogram_bridge.rs`, `ui_v3/`):** added 3 idempotent covering indexes for existing v2 databases, replaced O(A×T) correlated subqueries with grouped `LEFT JOIN`s, cached prepared statements, moved pill counts and command-palette `LIMIT` into SQL (500-album / 6,000-track load `~2,928 ms -> 1.77 ms`, `Ctrl+K` `378 ms -> 4.6 ms`), added opaque JPEG cover fast-path, and delegated DOM events in `ui_v3/`.
  - Expanded test coverage to **131 native Rust tests** (Windows; 130 Unix) and **27 Web Node/WASM tests** with strict zero-warning Clippy across native and `wasm32` targets.

## [4.1.4] - 2026-12-03

### Added

- **Sanitized Diagnostic JSON & Guided Verdict Issue Reporting (`crates/flac-verifier-core/src/diagnostic.rs`, WASM, Desktop & Web):**
  - Added a shared privacy-first diagnostic builder (`schema: "flac-verifier-diagnostic-v1"`) for single tracks and full albums that strictly strips all local drive letters, usernames, parent folders, UNC paths, spectrogram paths, and audio data, while respecting the `#24` folder-name privacy toggle.
  - Added **Copy Diagnostic JSON** and **Report Verdict Issue...** in the Track Inspector, plus **Save Album Diagnostic JSON** (`<Album> - Diagnostic.json`) and **Report Album Issue...** in Album Detail and Quick Drop across both Desktop and Web (running strictly inside Rust/WASM).
  - Added a 3-step guided **Report Verdict Issue** modal with a pre-filled GitHub Issue Form URL builder (`verdict-report.yml`) that embeds single-track diagnostic JSON directly in the URL when `<= 6,500` characters, falls back cleanly to clipboard/attachment guidance for albums or oversized tracks, short-circuits strictly in `offline_mode = true` by displaying the copyable URL in plain text, and lists `flac-verifier@pm.me` for private reporting.
  - Added structured GitHub Issue Forms (`.github/ISSUE_TEMPLATE/verdict-report.yml`, `bug-or-feature.yml`, `config.yml`) and documented `flac-verifier@pm.me` in `SECURITY.md` and `README.md`.

### Changed

- **Forensic Engine bumped from `17.5` to `17.6` (`crates/flac-verifier-core`, fixes remaining 24-bit analog tape false positives in #17, credit to `@9acca9` / `@SonoIO9`):**
  - Added `native_24bit_analog_floor` in `spectral.rs` and a multi-layer gate in `verdict.rs` to recognize genuine warm / high-DR 24-bit/44.1-48 kHz analog tape transfers whose continuous broadband tape hiss runs smoothly up to Nyquist (`0.975-0.995 Nyq` in `(-85, -45] dBFS`, `NoCutoff`, smooth edge `< 35 dB/kHz`, non-rising across upper bands, `ratio >= 0.15`, `var_high <= 12 dB^2`, active 24-bit LSBs, and zero confirmed codec/noise-shaped signatures).
  - Aligned `ContainerNotBacked` evidence tier symmetry: keeps `HardProof` when `far_cutoff` is detected and uses `SoftBlocking` when `category != "far_cutoff"` so uncorroborated dark tracks with active 24-bit LSBs cannot jump directly to `PROBABLE UPSCALE`.
  - Validated with real `ffmpeg` adversarial tests (MP3 128/192/V0/320, AAC, Vorbis, Opus, WMA, vintage-through-MP3, 44.1->48 upsamples, and 16-in-24 zero-pad/gain-comb/micro-dither/SBM/TPDF) and rebuilt `web/flac_verifier_wasm.wasm` for Engine `17.6` (115 native Rust tests + 26 Node/WASM tests).

## [4.1.3] - 2026-12-03

### Added

- **Multi-architecture static Linux CLI release archives (`.github/workflows/release.yml`):**
  - Added standalone static Linux CLI archives (`flac-verifier-cli-<ver>-x86_64-unknown-linux-musl.tar.gz` and `flac-verifier-cli-<ver>-aarch64-unknown-linux-musl.tar.gz`, bundled with `LICENSE`) built natively on `ubuntu-24.04` and `ubuntu-24.04-arm`, verified with `file`/`ldd` and native `--version` smoke tests, and included in `SHA256SUMS.txt` for Docker (Debian/Alpine), NAS, and Raspberry Pi setups.
  - Preserved the existing `flac-verifier-cli-<ver>-x86_64-unknown-linux-gnu.tar.gz` archive for backwards compatibility.

### Changed

- **macOS release workflow stability (`.github/workflows/release.yml`):**
  - Pinned `build-macos` CI runner to `macos-15` and added a 3-attempt retry loop (with 5 s delay and preserved exit code) for transient `hdiutil` DMG creation failures.
- **CLI & Docker download documentation (`README.md`, `docs/REFERENCE.md`, `CONTRIBUTING.md`):**
  - Documented the static Linux `x86_64-musl` and `aarch64-musl` CLI archives and local musl build commands for Docker (Debian/Alpine), NAS, and Raspberry Pi deployments.

## [4.1.2] - 2026-12-02

### Added

- **Quick Drop "Recently Checked" management (`crates/flac-verifier-desktop`, fixes #28, credit to `@Barough`):**
  - Added a per-item remove (`×`) button on each row and a **Clear all** button in the Quick Drop **Recently Checked** header backed by `LibraryDb::remove_recent_quick_drop` and `LibraryDb::clear_recent_quick_drops`.
  - Both actions modify only the `recent_quick_drops` history table in SQLite and never delete audio files on disk or indexed albums in your Library.

### Changed

- **Forensic Engine bumped from `17.4` to `17.5` (`crates/flac-verifier-core`, `crates/flac-verifier-wasm`, Desktop & Web):**
  - Full forensic honesty and cross-surface coherence audit across Core verdicts, `forensic_evidence()`, `apply_album_coherence()`, PDF/PNG reports, Desktop SQLite/spectrograms/UI, and Web WASM without altering DSP thresholds or scoring.
  - Replaced the raw `spectral_folding_detected` check in `COHERENCE_FORBIDDEN_SPEC_KEYS` with `has_confirmed_spectral_folding()`, preventing exempted sub-ceiling acoustic mirroring from blocking lossless album coherence quorums while keeping global BWE folding blocked.
  - Made `esp.finding_codes` from `flac-verifier-core` authoritative in Desktop `library_db`, `spectrogram_bridge`, `report_png`, and Quick Drop normalization so exempted flags never hijack `primary_finding`, smart tags, or spectrogram markers.
  - Standardized `indeterminate` handling (`score —`, explicit skip explanation, `indeterminate_count` on albums), accurate offline CDDA AccurateRip `sector_aligned` checks, DSD profile frequency bands (`40-80 kHz` / `23-40 kHz` / `24-40 kHz`), EnCodec neural comb phrasing, `GainComb24` formatting, and Web UI presentation (`web/display.js` with `ok` tone for `PROBABLY LOSSLESS` and separated `CORRUPT MD5` / `INDETERMINATE` states).
  - Rebuilt the `wasm32-unknown-unknown` SIMD128 `web/flac_verifier_wasm.wasm` bundle for Engine `17.5` and added regression tests across Core, PDF/PNG, Desktop, and Web (111 Rust tests + 25 Web/WASM tests).

## [4.1.1] - 2026-12-02

### Fixed

- **Scrollable Settings & Updates modal on compact or high-DPI screens (`crates/flac-verifier-desktop/ui_v3/index.html`, `styles.css`):**
  - Vertically centered `#settings-modal`, `#add-root-modal`, and `#activity-modal` (`.modal-center`) and constrained `.settings-box` / `.add-root-box` / `.activity-box` to `max-height: calc(100vh - 40px)` with pinned headers/footers and `overflow-y: auto` on `.settings-body`.
  - Fixes a regression introduced in `v4.1.0` where adding the new report-privacy toggles (especially with the custom PDF folder picker expanded) pushed the **Application updates / Check now** section below the viewport with no scrollbar on 768p/1080p scaled displays.
- **Dynamic Engine version in release `latest.json` manifest (`.github/workflows/release.yml`):**
  - Read `ENGINE_VERSION` directly from `crates/flac-verifier-core/src/lib.rs` when generating the `notes` string in `latest.json` instead of keeping a hardcoded `"Engine 17.3"` literal.

## [4.1.0] - 2026-12-02

### Added

- **Report & Export Path Privacy Controls (Engine 17.4 / Desktop / CLI, fixes #24, credit to `@Barough`):**
  - Added two persistent Settings toggles (`report_include_drive_path`, **off by default**, and `report_include_folder_names`, **on by default**) governing local path disclosure across **PDF reports**, **CSV/JSON library exports**, and the **CLI** (`--include-drive-path`, `--hide-folder-names`).
  - By default, PDF reports now display only the album folder name (or track filename for single-file audits) instead of full drive letters, mount roots, or usernames; disabling folder names hides directory names too (falling back to album tags or filenames), and private JSON exports omit `file_key` and `spec_cache_path`.
- **SQLite Schema v2 with Flat Multi-Album Folder Splitting & Full-Library `Ctrl+K` Search (Desktop, fixes #25, credit to `@svs0z`):**
  - Migrated `library.db` cleanly in-place (`SCHEMA_VERSION` 1 -> 2, preserving all roots, albums, tracks, review flags, notes, and Quick Drop history with zero data loss) by introducing a composite `albums.album_key UNIQUE` column while making `folder_key` non-unique.
  - Flat directories containing tracks tagged with multiple distinct Vorbis `ALBUM` tags now split into independent albums with modal metadata inference (title, artist, year, and modal `sample_rate`/`bit_depth` instead of `last()`/`MAX()` stitching) and per-group embedded artwork extraction.
  - Backed the `Ctrl+K` Command Palette with a debounced SQLite search (`fv_search_library`) across all indexed albums and tracks, and extended `Albums` search (`query_albums`) to match track titles and featured artists.
  - Added `Disc N` section headers in `Album Detail` when multiple discs are present.

### Changed

- **Forensic Engine bumped from `17.3` to `17.4` (`crates/flac-verifier-core`, `crates/flac-verifier-wasm`, fixes #25 & #26):**
  - **Tag-aware album coherence (`apply_album_coherence`):** extracts Vorbis `ALBUM` tags during header parsing on both native targets and `wasm32-unknown-unknown` and groups coherence quorums by `(normalized_folder_key, normalized_album_tag)` (isolating untagged tracks from tagged groups), preventing flat multi-album folders from cross-rescuing or cross-convicting unrelated albums.
  - **Conservative `spectral_folding_bwe` guards (`pillars.rs`, `verdict.rs`, credit to `@EndzE`):**
    - On full tracks with `>= 2` eligible analysis blocks (`>= 32768` frames), `probe_spectral_folding_from_chosen` now requires multi-block persistence around the same pivot (`±350 Hz`) so localized studio effects (such as a 24 kHz vocal reverb active only during quiet vocal passages) do not condemn a full-bandwidth lossless master, while preserving direct 1-block detection on short clips and 100% recall on global BWE attacks.
    - Isolated sub-ceiling spectral mirroring (`techo_hz <= pivot_hz + 500 Hz`) on smooth acoustic/archival roll-off tracks with zero other codec signatures is now recorded as an informational technical note rather than a `HardProof` penalty, preserving the acoustic exemption and preventing false `LossyCodec` album-coherence convictions on sibling tracks.
  - Rebuilt the `wasm32-unknown-unknown` SIMD128 `web/flac_verifier_wasm.wasm` bundle for Engine `17.4`.
- **AccurateRip CDDA summary phrasing (`library_db.rs`):** refined album summaries to `"CDDA sector-aligned (AccurateRip CRC computed)"` with singular/plural and verdict-aware wording (`verified lossless` vs `probably lossless`).

### Fixed

- **Track artist display (`ui_v3/app.js`, #25):** `All Tracks` and `Track Inspector` now prefer `track.artist` over `album_artist`, and `Album Detail` displays individual track artists on compilations, soundtracks, or whenever a track artist differs from the album artist.
- **Multi-disc SQLite track sorting (`library_db.rs`, #25):** tracks missing `DISCNUMBER` now sort alongside Disc `01` (`COALESCE(CAST(NULLIF(t.disc_number, '') AS INTEGER), 1)`) instead of sorting ahead of Disc `01`.
- **Footer `Rescan` for Quick-Drop-promoted albums (`scan_manager.rs`, #25):** `enqueue_all_roots_scan` now incrementally checks standalone albums (`root_id IS NULL`) when no Library Folders are connected.
- **CI macOS queue timeouts (`.github/workflows/ci.yml`):** added `paths-ignore` for pure documentation edits (`README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `AGENTS.md`, `LICENSE`, `docs/**`) and explicit `timeout-minutes: 45` on `rust-workspace`.

## [4.0.2] - 2026-12-01

### Fixed

- **UTF-8 char-boundary panic on Unicode library paths (`crates/flac-verifier-desktop/src/paths.rs`, `updater.rs`):**
  - Fixed a panic in `normalize_path()` (`end byte index 8 is not a char boundary`) triggered when scanning libraries containing paths where a multi-byte UTF-8 character (such as a typographic apostrophe `’` `U+2019`, CJK characters, or emoji) straddles byte index `8` (for example `D:\Bob’s\...` or `M:\80s’ Hits\...`).
  - Replaced raw `&str` prefix slicing (`clean[..8]`) with raw-byte comparison (`clean.as_bytes().get(..8)`) before slicing in both `paths.rs` (`\\?\UNC\`) and `updater.rs` (`https://`).
  - Added Unicode multi-byte boundary regression tests (`normalize_path_handles_multibyte_utf8_across_byte_8_boundary` in `paths.rs` and non-ASCII URL prefix checks in `updater.rs`).

## [4.0.1] - 2026-11-30

### Fixed

- **Windows 1-click auto-updater silent launcher failure (`crates/flac-verifier-desktop/src/updater.rs`):**
  - Removed the conflicting `DETACHED_PROCESS` (`0x0000_0008`) `CreateProcessW` flag when spawning the hidden `powershell.exe` PID-wait wrapper (`CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW` with `Stdio::null()` is now used exclusively, while keeping `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` only for the direct GUI Inno Setup fallback).
  - Previously, combining `DETACHED_PROCESS` with `CREATE_NO_WINDOW` denied Windows PowerShell 5.1's `ConsoleHost` a console host, causing `powershell.exe` to exit silently with status `0` before executing `-Command` — leaving the verified installer on disk without installing the update.
  - Added a real Windows integration regression test (`windows_powershell_launcher_executes_script_with_spaces_in_path` in `crates/flac-verifier-desktop/tests/updater_security.rs`) that executes `powershell.exe` with the exact production creation flags over a temp directory containing spaces and verifies SHA-256 handoff via `FV_UPD_PATH` / `FV_UPD_SHA`.
  - *Upgrade note:* users upgrading from `v3.0.2` or `v4.0.0` (which both shipped with the `DETACHED_PROCESS` launcher bug) must run `FLAC_Verifier_Setup_4.0.1-win64.exe` manually once; 1-click silent auto-updates work automatically from `v4.0.1` onward (preserving `%APPDATA%\FLAC Verifier\library.db` with zero re-scans).

## [4.0.0] - 2026-11-30

### Added

- **Pure-Rust Engine 17.3 (`crates/flac-verifier-core`)**:
  - Complete native rewrite of FLAC VERIFIER Engine `17.3` with **zero external DSP or C dependencies** (preserving all Engine `17.3` scoring formulas, thresholds, and JSON protocol keys 1:1).
  - Native **RFC 9639 8/16/24/32-bit integer FLAC** streaming decoder without `ffmpeg`, including a bounded `MAX_FLAC_FRAME_BYTES` (`16 MiB`) frame memory guard against crafted streams.
  - Runtime **AVX2 + FMA** accelerated real FFT/STFT and lapped-transform lattice inversion (`PQMF-576`, `MDCT-1024` Vorbis/AAC KBD, `MDCT-2048` WMAv2, `MDCT-512` AC-3/E-AC-3, `PQMF-32`, `CELT-960`), neural vocoder / 2D spectral-folding BWE detectors, and seamless QMF SBR.
  - Pure-Rust **PDF 1.4 archival report generator** (`report_pdf.rs`) and **Magma PNG spectrogram encoder** (`report_png.rs`) with zero `reportlab` or `Pillow` runtime dependency.
  - Isolated per-track JSON cache under `cache_rs` and an LPT-scheduled multi-threaded worker pool (`batch.rs`).
- **Tri-OS Tauri v2 Desktop Studio (`crates/flac-verifier-desktop`)**:
  - Single native executable (~14 MB on Windows vs ~32.5 MB PyInstaller bundle), reusing `ui_v3/` over native OS WebViews with zero Python runtime or `flac_motor.exe` subprocess.
  - Tri-OS packaging via GitHub Actions (`.github/workflows/release.yml`): **Windows x64** per-user Inno Setup 6 installer (`FLAC_Verifier_Setup_4.0.0-win64.exe`, auto-cleaning obsolete v3 PyInstaller files on upgrade) + Portable ZIP (`FLAC_Verifier_4.0.0-win64-portable.zip`), **macOS Universal** `.dmg` (Apple Silicon + Intel, CI-built/unsigned), and **Linux x86_64** `.AppImage` + `.deb` (CI-built/unsigned).
  - Seamless **zero-rescan migration from v3.0.x**: reuses existing `%APPDATA%\FLAC Verifier\library.db` SQLite WAL database directly and reads v3 `.webp` cached album covers backwards-compatibly while writing new v4 thumbnails as `.jpg`.
- **Multi-OS Native CLI (`crates/flac-verifier-cli`)**:
  - Standalone ~2 MB `flac-verifier-rs` binary for Windows, macOS (`aarch64` & `x86_64`), and Linux (`x86_64`) implementing the full `motor_flac.py` NDJSON streaming protocol (`--path`, `--mode`, `--workers`, `--no-cache`, `--png`, `--pdf`, `--output-dir`, `--version`).
- **Rust WebAssembly SIMD128 Web App (`crates/flac-verifier-wasm`, `web/`)**:
  - Replaced the ~33 MB Pyodide + Emscripten `flac32` runtime with a ~301 KB gzip (`~892 KB` raw) pure-Rust `wasm32-unknown-unknown` SIMD128 build with native 16/24/32-bit RFC 9639 FLAC decoding, WASM album coherence, Canvas Magma spectrograms, upfront SIMD128 feature detection, and content-hashed Service Worker caching.
- **Tri-OS CI & Draft Release automation (`.github/workflows/`)**:
  - Added cross-platform CI (`windows-latest`, `ubuntu-22.04`, `macos-14`) running `cargo test --workspace --release` and `cargo clippy --workspace --all-targets -- -D warnings`, a dedicated `wasm32` size/test job, static Rust/WASM GitHub Pages deploy, and a unified `SHA256SUMS.txt` + Draft Release workflow.

### Security

- **Hardened WinHTTP & IPC boundaries (`crates/flac-verifier-desktop`)**:
  - Zero external HTTP/TLS crates: Windows auto-updater uses native WinHTTP (Schannel/CryptoAPI) with fail-closed `WINHTTP_OPTION_REDIRECT_POLICY_NEVER`, per-hop strict HTTPS port-443 validation against the official GitHub Releases allowlist, RFC 3986 relative redirect resolution, and CRL/OCSP revocation checking.
  - Constant-time streaming SHA-256 verification before launching the installer, plus a detached PowerShell PID-wait wrapper that receives paths and digests solely via environment variables (`FV_UPD_PATH`, `FV_UPD_SHA`) — immune to quote/command injection — and deletes tampered files on mismatch.
  - Strict Tauri IPC path authorization (`is_authorized_external_pdf`, UNC share root checks, `validate_release_page_url` allowlist), `offline_mode = true` enforced on all platforms (Windows, macOS, Linux), and multi-candidate isolated WebView2 profiles.

### Fixed

- **Silent NumPy numerical/platform quirk eliminated vs v3.0.2**:
  - Replaced implicit NumPy `dtype` / platform-dependent integer casting (such as 64-bit vs 32-bit `reduceat` bin edges and silent floating-point/clipping edge behavior in Python/NumPy) with explicitly typed Rust arithmetic, IEEE-754 round-half-to-even parity, and explicit finite-value JSON sanitization — achieving **340/340** exact verdict parity on the validation benchmark and **99.92%–100.00%** track-by-track parity across the 11,508-file Mega-Arena (with 1 fewer false positive on `01_ORIGINAL` [`99.36%` vs `99.20%`] and +1 AI catch in Round 1A [`97.80%` vs `97.70%`]).

### Legacy

- The final Python implementation (`v3.0.2`) is preserved untouched on the archived **`v3-python-legacy`** branch.

## [3.0.2] - 2026-11-29

### Fixed

- **WebAssembly / Pyodide `reduceat` compatibility (`_motor_espectral.py`, fixes #18, credit to `@melo-foundation`):**
  switched `np.maximum.reduceat` bin-edge arrays from `dtype=np.int64` to
  `dtype=np.intp` so 32-bit `wasm32` Pyodide builds no longer raise `TypeError`
  on safe index casting and degrade every web verdict to `INDETERMINATE`
  (desktop 64-bit output is byte-identical; `ENGINE_VERSION` remains `"17.3"`).
- **Windows auto-updater `.NET Framework` `KeyError: 'master'` shutdown race (`gui_v3.py`, `updater.py`):**
  made `pywebview`'s WinForms `BrowserForm.on_close` idempotent so duplicate
  `WM_CLOSE` / `FormClosed` callbacks never raise `KeyError: 'master'`, updated
  `FlacVerifierApi.install_update()` to stop workers and close SQLite before
  launching setup, and added PID-wait + `/CLOSEAPPLICATIONS` handling in
  `updater.launch_installer()` so Inno Setup replaces files cleanly without
  colliding with the exiting desktop process.
- **Windows TLS `CERTIFICATE_VERIFY_FAILED` fallback (`updater.py`):**
  added a strict Windows `WinHTTP` (Schannel/CryptoAPI) fallback when OpenSSL
  raises `SSLCertVerificationError` on systems missing cached root CAs,
  preserving full certificate/hostname verification, per-redirect GitHub host
  allowlist checks, and mandatory `SHA-256` verification with zero new runtime
  dependencies.
- **5 new regression unit tests** (`test_updater.py`, `test_gui_v3.py`,
  `test_estructura.py`), bringing the suite from **515** to **520 tests**.

## [3.0.1] - 2026-11-28

### Added

- **Post-scan PDF generation in Quick Drop (`scan_manager.py`, `gui_v3.py`, `ui_v3/`)**:
  when Quick Drop finishes without `Generate PDF report` pre-checked, the results
  header now shows a **`Generate PDF`** button that exports PDF reports from
  the completed results / engine cache without re-analyzing audio, respects the
  saved `album` vs `custom` PDF destination preference, flips to **`Open PDF`**
  on completion, and displays a clickable toast.
- **Friendly `Startup view` preference & Quick Drop onboarding (`gui_v3.py`, `ui_v3/`)**:
  added `Startup view: Auto (Quick Drop when library is empty) | Quick Drop | Albums`
  in Settings (`settings.json`). Fresh installs (`0` indexed albums) now open
  directly into **Quick Drop** with a discreet optional *"Want to index a full
  collection? Add Library Folder…"* card and explicit wording clarifying that
  dropping a file or folder runs a one-off audit without indexing the library.
  Quick Drop also persists its last `PDF destination`, custom folder path,
  `Workers`, and `Generate PDF report` toggle across sessions.
- **Portable SMB / NAS launch support (`FLAC_Verifier.exe.config`, `flac_verifier.spec`, `build.py`)**:
  ships `FLAC_Verifier.exe.config` (`<loadFromRemoteSources enabled="true"/>`)
  directly beside `FLAC_Verifier.exe` so `pythonnet` / `clr_loader` loads
  cleanly from mapped network drives (`Z:\`) and UNC shares (`\\NAS\...`)
  without `.NET` remote-assembly sandboxing errors.
- **Offline `.specz` spectrogram cache reuse (`spectrogram_bridge.py`, `library_db.py`, `gui_v3.py`, `ui_v3/app.js`)**:
  persists each track's `.specz` cache path in `library.db` and resolves cached
  spectrograms (by saved path or `file_size`/`file_mtime`) even when the
  external drive or SMB share is disconnected; when uncached and offline, shows
  the expected storage root (e.g. `Z:\`) in the offline notice.
- **AppleDouble (`._*.flac`) sidecar filter & macOS updater guard (`motor_flac.py`, `library_db.py`, `verificar_flac.py`, `gui_v3.py`)**:
  ignores macOS AppleDouble resource-fork sidecars matching both the `._`
  prefix and the `00 05 16 07` magic header (`_is_appledouble_stub`) without
  hiding genuine corrupt `.flac` files, and disables the Windows `.exe`
  auto-updater when `sys.platform == "darwin"`.
- **Remove individual albums from Library (`library_db.py`, `gui_v3.py`, `ui_v3/`)**:
  added `LibraryDB.remove_album()` and `FlacVerifierApi.remove_album()` with
  orphan cover pruning, exposed via right-click context menu and a hover `⋯`
  button on Albums Grid cards and List rows plus a discreet `Remove from
  library` button in Album Detail — always behind an explicit confirmation
  dialog stating that audio files on disk are never deleted (with a rescan note
  for albums under connected Library Folders).
- **14 new regression unit tests** (`test_scan_manager.py`, `test_gui_v3.py`,
  `test_library_db.py`, `test_blindaje.py`, `test_empaquetado.py`,
  `test_estructura.py`, `test_informe_pdf.py`), bringing the suite from **501**
  to **515 tests**.

### Changed

- **High-resolution `720×320` interactive spectrogram, HiDPI Canvas & cancelable next-track prefetch (`_motor_espectral.py`, `spectrogram_bridge.py`, `gui_v3.py`, `ui_v3/spectrogram.js`, `ui_v3/app.js`)**:
  upgraded the v3.0 Inspector and Lightbox spectrogram grid from `256×160` to
  `720×320` (`PNG_FULLTRACK_COLS × PNG_FULLTRACK_ROWS`, `FVSP02` `.specz` cache
  with graceful offline `FVSP01` fallback and fast `zlib level=1` compression)
  for pixel-for-pixel parity with the PDF PNG, optimized
  `_FullTrackSpectrogramAccumulator` to slice only target FFT windows directly
  into FFT buffers (skipping unused regions of streaming blocks), switched
  `ui_v3/spectrogram.js` to HiDPI `devicePixelRatio` sizing with a cached
  offscreen Magma raster and `imageSmoothingQuality = "high"`, and added
  debounced cancelable prefetch for the next album track.

- **Clearer topbar Export menu & native English Quick Drop labels (`ui_v3/`, `web/index.html`)**:
  turned the topbar `Export` button into a popover menu (`Export current audit
  view` → `CSV spreadsheet (.csv)` and `JSON report (.json)` with telemetry
  descriptions and tooltip) and refined Quick Drop button labels to native
  English (`Select folder…` / `Select .flac…` in Desktop v3, `Choose folder` in
  the Web app).

- **Unified full-track `-130..0 dBFS` Magma PNG spectrogram for PDF / CLI / Web (`_motor_espectral.py`, `motor_flac.py`, `spectrogram_bridge.py`)**:
  PNG spectrograms embedded in PDF reports and exported via CLI (`--pdf` /
  `--png`) or the browser web app now render the same full-track `00:00`–`MM:SS`
  timeline, absolute `[-130, 0] dBFS` scale (no peak normalization), and Magma
  palette as the Desktop v3.0 interactive Canvas Lightbox, sharing a single
  streaming `_FullTrackSpectrogramAccumulator` with bounded memory and updating
  `render_fingerprint()` so stale `-80 dB` cached PNGs refresh automatically
  without changing `ENGINE_VERSION` (`17.3`) or any forensic measurement.
- **Smooth real-time track-by-track scan progress (`scan_manager.py`, `gui_v3.py`, `ui_v3/`)**:
  tracks global `tracks_done / tracks_total` and `progress_pct` across queued
  albums, emits immediate start and per-track updates (bypassing throttle on
  album boundaries), removes the `4%` visual floor, and displays live album,
  active track, global track count, active worker count, and a continuous
  animated progress bar in the sidebar footer and Scan Activity modal.
- **Clickable PDF confirmation toasts (`ui_v3/app.js`, `ui_v3/styles.css`)**:
  generating a PDF from the Forensic Inspector, Album Detail, or Quick Drop now
  displays a confirmation toast with direct **`Open PDF`** and **`Show in
  folder`** buttons.
- **Technical cleanup & Engine `17.3` reference sync (`docs/REFERENCE.md`, `flac_verifier.spec`, `_motor_espectral.py`, `README.md`)**:
  synchronized `docs/REFERENCE.md` with Engine `17.2`/`17.3` (`NYQUIST_BRICKWALL = 0.55`,
  `ALIASING_MIRROR = 0.40`, `HIRES_NO_ULTRASONIC` `SOFT_BLOCKING -0.30`,
  `MDCT-2048 (WMA)`, `celt_lattice_snr`, `1,200 Hz` EnCodec 48 kHz comb,
  `HIRES_UPSCALE_CUTOFF`, and `Engine 17.3` in *Known physical limits*);
  standardized `"celt_lattice_snr"` across all early returns of
  `_eval_lapped_codec_grid` (zero scoring or calculation changes; `ENGINE_VERSION`
  remains `"17.3"`); cleaned up `flac_verifier.spec` header and duplicate
  WebView2 filter; and added a brief Windows Defender / SmartScreen FAQ to
  `README.md`.

## [3.0.0] - 2026-11-27

### Added

- **Native Edge WebView2 desktop studio (`gui_v3.py` + `ui_v3/`)**:
  replaces CustomTkinter as the default desktop application with a three-pane
  studio workspace (persistent sidebar, virtualized album/track workspace, and
  slide-over Forensic Inspector) featuring live Dark/Light theme switching
  synchronized with the Windows 11 DWM title bar, native `pywebview`
  drag-and-drop with full Windows paths, `Ctrl+K` Command Palette, keyboard
  navigation (`Up`/`Down`/`Esc`), and concise tooltips on forensic codec terms.
- **Persistent SQLite WAL library manager (`library_db.py` + `covers.py`)**:
  indexes multi-album root folders into `%APPDATA%\FLAC Verifier\library.db`
  (or `<app_dir>\data\library.db` in portable mode when `portable.flag` is
  present) with Windows case-insensitive path deduplication, atomic per-album
  commits, incremental scans, offline `320×320` WebP cover art extraction
  (`METADATA_BLOCK_PICTURE` -> sidecar -> deterministic SVG sleeve), global
  forensic views (`Lossy Transcodes`, `Hi-Res Upscaled`, `Fake 24-bit`,
  `AI / Neural`, `Corrupt MD5`, `Reviewed / Ignored`), audit notes, automatic
  outdated-engine re-verification banners, and CSV/JSON exports.
- **Background scan orchestrator & Quick Drop v2 parity (`scan_manager.py`)**:
  streams Engine `17.3` NDJSON events album-by-album with Pause/Resume/Cancel
  and clean Windows process-tree shutdown, alongside a dedicated Quick Drop
  lane preserving `Generate PDF report`, `PDF destination` (*Save in each album
  folder* / *Save in custom folder…*), and one-click *Add to Library*.
- **Interactive Canvas spectrogram (`spectrogram_bridge.py` + `ui_v3/spectrogram.js`)**:
  generates presentation-only, on-demand `256×160` uint8 dBFS Magma spectrograms
  cached as zlib `.specz` files (~15–30 KB) with `Full` / `Upper` zoom,
  real-time `kHz · dBFS · mm:ss` crosshair, and toggleable Engine `17.3`
  forensic evidence overlays (labeling 44.1/48 kHz Hi-Res upsamples as
  `Source Nyquist cut-off` rather than `Codec cut-off` and suppressing CD-limit
  warnings on verified analogue/DSD Hi-Res masters).
- **Per-user Windows installer & 1-click SHA-256 auto-updater (`updater.py`, `installer/flac_verifier.iss`, `.github/workflows/release-windows.yml`)**:
  builds `FLAC_Verifier_Setup_3.0.0-win64.exe` (Inno Setup 6, no admin rights,
  preserves `library.db` across upgrades), `FLAC_Verifier_3.0.0-win64-portable.zip`,
  `SHA256SUMS_3.0.0.txt`, and `latest.json`. The in-app updater strictly
  enforces HTTPS on an explicit GitHub Releases allowlist, verifies `SHA-256`
  before launch, and includes an *Offline mode* toggle in Settings.
- **49 new unit tests** (`test_library_db.py`, `test_covers.py`,
  `test_scan_manager.py`, `test_gui_v3.py`, `test_updater.py`,
  `test_empaquetado.py` v3 checks, and Engine `17.3` Hi-Res/attribution/coherence
  regressions), bringing the suite from **452** to **501 tests**.

### Changed

- **Frozen Windows bundle slimmed down (`flac_verifier.spec`, `main.py`, `build.py`)**:
  retired `customtkinter`, `tkinterdnd2`, and Tcl/Tk completely from the frozen
  Windows executables while keeping `gui.py` available in source mode via
  `--legacy-gui` and keeping `theme.py` for `informe_pdf.py`.
- **Engine `17.3` Hi-Res calibration, album coherence & forensic message audit (`_motor_espectral.py`, `_motor_veredicto.py`, `informe_pdf.py`, `verificar_flac.py`, `library_db.py`, `spectrogram_bridge.py`, `ui_v3/`)**:
  - Eliminates the 1-bin `22,050 Hz` verdict cliff on `>= 88.2 kHz` Hi-Res tracks:
    uncorroborated `< 22.05 kHz` warm masters without a brickwall or lossy codec
    now land at `SUSPICIOUS` (`50%`) instead of `0–10% PROBABLE UPSCALE`, while
    borderline `22.05–23.0 kHz` ceilings score smoothly (`~77% PROBABLY LOSSLESS`)
    and `NYQUIST_BRICKWALL` carries `-0.55` so genuine 44.1/48→96 kHz upsamples
    consistently reach `PROBABLE UPSCALE`.
  - Adds a stopband guard on the generic `worse_slope < -28.0` brickwall branch,
    widens `continuous_steep_rolloff` slope tolerance to `-23 dB/kHz` for smooth
    ultrasonic roll-offs (`-73..-91 dBFS` monotonic decay), and guards Hi-Res
    M/S joint-stereo fusion on brickwall upsamples with `delta_cutoff < 1,100 Hz`.
  - Separates lossless `44.1/48 kHz` source Nyquist limits (`20.5–24.8 kHz`,
    `hires_upscale_cutoff`) from `lossy codec signature` across the engine, PDF
    report, CLI, spectrogram markers, and SQLite smart tags (`Hi-Res Upscaled`
    only, never `Lossy Transcodes`), and removes contradictory Hi-Res notes.
  - Adds pure-acoustic clean album quorum (rescuing isolated low-ceiling acoustic
    tracks on vintage/acoustic CDs) and Hi-Res brickwall album quorum
    (`convicted_hires_upscale`), while fixing `library_db.py` finding-code, LSB,
    and coherence extraction. Preserves `340/340` (`100.0%` sensitivity /
    `100.0%` specificity) on `tests/benchmark_validacion.py`.

## [2.13.2] - 2026-11-26

### Added

- **`MDCT-2048 (WMA)` lapped-transform lattice family (`_motor_espectral.py`, engine `17.2`)**:
  adds `CodecLatticeFamily.MDCT_2048_WMA` with cached 4096-sample Sine window,
  2048-sample hop, and 128-sample block-switching subgrid (gated to primary and
  first secondary probe with sub-threshold noise isolated from `mdct_lattice_snr`),
  raising `WMAv2 192 kbps` detection across 46 physical CDs from `94.70%` to
  `99.52%` (`100.00%`, `179/179` on the frozen blind holdout).
- **Commensurate `1,200 Hz` EnCodec 48 kHz stride-comb detector (`_detect_encodec_48k_comb_1200`) & sub-splice low-mid `MDCT-1024` (`3.5–9.5 kHz`)**:
  detects exact `48000 / 40 = 1,200.000 Hz` transposed-convolution harmonics
  via `n_fft = 15,360` (`df = 3.125 Hz`) and `100 Hz` sliding-median detrending
  with sub-harmonic synth (`100/200/400 Hz`) and stationarity guards, plus a
  zero-extra-FFT `3.5–9.5 kHz` `MDCT-1024` band for AI-spliced solo-instrument
  tracks. On the frozen `neural_clips_test125` blind holdout (`1,250` clips),
  `encodec_48k_24k` rose `81.60% -> 91.20%` (`MAESTRO` `2/14 -> 12/14`),
  `ood_vocos_44k_spliced` rose `92.00% -> 99.20%` (`MAESTRO` `5/14 -> 13/14`),
  total neural attack recall reached **`97.70%` (`977/1,000`)**, and short-clip
  clean controls stayed unchanged (`0` new false positives).
- **Active unclipped-frame Hi-Res brickwall & `CELT-960` unmasking**:
  accumulates musically active unclipped frames (`|x| < 0.995`, RMS `> -40 dBFS`)
  so inter-sample clipping from loudness-war CD masters no longer masks
  `22.05/24 kHz` brickwalls on `96k/24b` upscales (`97.27% -> 100.00%`,
  `623/623`) or `CELT-960` grids on `Opus 128k -> 44.1 kHz` (`96.79% -> 98.88%`,
  `99.44%` on the blind holdout).
- **5 deterministic Engine `17.2` forensic tests** in `tests/test_forense_riguroso.py`
  bringing the suite from **447** to **452 tests**.

### Changed

- **Opus `sub_lattice` selectivity, dark IQR coherence & solo-piano `4.5–5.8 kHz` acoustic decay (`_motor_veredicto.py`, `_motor_espectral.py`)**:
  exports dedicated `celt_lattice_snr` so non-CELT noise-floor MDCT peaks no
  longer corroborate `opus_20k_cutoff`, raises `_allows_dark_sparse_iqr_rescue`
  noise-floor tolerance to `mdct_lattice_snr < 5.5`, and extends
  `subceiling_clean_acoustic_decay` to `4.5–5.8 kHz` (keeping low brickwalls
  flagged from `4.5 kHz`). Specificity improved across all clean corpora:
  **`100.00%` (`140/140`)** on `MAESTRO v3`, **`100.00%` (`179/179`)** on
  frozen blind CDs (`99.93%`, `2,683/2,685` on blind CD fakes), and
  **`99.20%` (`618/623`)** originals / **`99.78%` (`9,324/9,345`)** fakes across
  all 46 physical CD albums (`340/340` synthetic validation benchmark).

## [2.13.1] - 2026-11-25

### Added

- Web version at https://frayskosher.github.io/flac-verifier/: choose an album folder in desktop Chromium or Firefox. 32-bit FLAC files are analyzed. The first load downloads about 33 MB.
- Web version: the engine downloads once and later loads start from the local cache.

### Changed

- **Acoustic low-centroid & full-band Opus guard calibration (engine `17.1`)**:
  - Clear sub-20 dB `opus_20k_cutoff` steps and suppress sub-threshold
    `mdct_lattice_snr` corroboration when real spectral energy extends above
    `20.6 kHz` into Nyquist (eliminating false flags on full-band pop/electronic
    masters while preserving 100% detection of `Opus 256k` and `WMAv2 192k`).
  - Add optional `smooth_acoustic` crest exemption to `_classify_from_clip_stats`
    / `_ClippingAccumulator.classify` so clean uncut acoustic recordings with
    `ceiling_hz >= 0.70 * nyquist` and zero codec signatures are not accused of
    `gibbs_lossy_clipping`.
  - Extend `subceiling_clean_acoustic_decay` across `13.5 kHz .. 0.88 * nyquist`
    via coarse band-envelope descent (recovering solo voice/nylon-guitar albums
    whose tracks sit in `10.9–19.2 kHz`) and harden `low_centroid_smooth_iqr`
    against `stereo_phase_coupling`, `modulacion_psicoacustica_20k`, `SBR`,
    `neural_vocoder`, and `spectral_folding` while adding a dark smooth-acoustic
    branch (`centroid < 750 Hz`, `edge < 18 dB/kHz`, `IQR <= 1,350 Hz`).
  - Validated on the artist-disjoint `DEV` corpus (`415/420` post-coherence,
    `0` Wave 2 false positives; `157/157` real-audio adversarial transcodes
    caught), the `340/340` synthetic validation benchmark, and a one-shot frozen
    blind holdout (`test`: `57/57` `100%`; `test_wave2`: `122/122` `100%`
    specificity, `99/100` `99.0%` adversarial sensitivity).

## [2.13.0] - 2026-11-24

### Added

- **Neural vocoder transposed-convolution detector (`_detect_neural_vocoder_artifacts`, `_motor_espectral.py`, engine `17.0`)**:
  detects periodic high-frequency spectral combs (`50–250 Hz` quefrency spacing,
  `Z >= 8.5` or `>= 10.5`) paired with phase-locked upper-band STFT synthesis
  (`phase_coh_diff >= 0.08` / `>= 0.04`, pure NumPy + `pypocketfft`, zero `scipy`
  imports) across `44.1/48 kHz` and `2:1`/`4:1` integer-decimated Hi-Res
  (`88.2–192 kHz`) tracks, with multi-block borderline fallback and `HARD_PROOF`
  `FindingCode.NEURAL_VOCODER_ARTIFACTS` (`-0.55`).
- **2D Gram time-domain spectral-folding BWE detector (`_detect_spectral_folding_2d`, `_motor_espectral.py`)**:
  detects mirrored upper-band spectral trajectories around dynamic `4.0–16.0 kHz`
  pivot frequencies via a single O(1) BLAS SGEMM Gram matrix (`36`-bin local
  whitened reflection, `(r >= 0.31 and Z >= 8.0) or (r >= 0.22 and Z >= 21.0)`),
  with Hi-Res integer decimation, multi-block borderline fallback, and
  `HARD_PROOF` `FindingCode.SPECTRAL_FOLDING_BWE` (`-0.55`).
- **Sub-splice mid-band `MDCT-1024` lattice probe (`_eval_lapped_codec_grid`, `_motor_espectral.py`)**:
  reuses fullband `MDCT-1024` frames to inspect the untouched `8.5–14.8 kHz`
  mid-band (`Z >= 10.5` integer / `>= 11.0` fractional) when AI bandwidth
  extension splices smooth incoherent high frequencies above a lossy AAC/Vorbis
  base, without feeding mid-band noise into sub-threshold `mdct_lattice_snr`.
- **Guarded low-ceiling SBR QMF unlock (`_probe_sbr_qmf_from_chosen`, `_motor_espectral.py`)**:
  lowered the seamless HE-AAC SBR entry floor from `14.5 kHz` to `5.5 kHz` with
  a low-ceiling selectivity gate (`sbr_qmf_correlacion >= 0.34 or sbr_qmf_z >= 15.0`
  when `techo_hz < 14.5 kHz`), catching dark solo-piano seamless SBR transcodes
  while keeping zero false positives on genuine acoustic recordings.
- **Expanded test & benchmark coverage**: added 2 deterministic forensic tests
  (`test_61`–`test_62` in `tests/test_forense_riguroso.py`, bringing the suite
  from **441** to **443 tests**) and expanded `tests/benchmark_validacion.py`
  from **320** to **340 tracks** (**41** families: added `FAKE 26` neural vocoder
  SR comb & AI-spliced `MDCT-1024` and `FAKE 27` time-domain spectral-folding
  BWE & dark solo-piano SBR, **100.0% sensitivity / 100.0% specificity**).

### Changed

- **Engine, schema & version bump (`16.0` -> `17.0`, `CACHE_SCHEMA_VERSION` `2.9.0` -> `2.10.0`, version `2.12.0` -> `2.13.0`)**:
  added 8 additive neutral keys to `esp` (`neural_vocoder_detected`,
  `vocoder_phase_coh_diff`, `vocoder_hf_comb_z`, `vocoder_comb_spacing_hz`,
  `spectral_folding_detected`, `spectral_folding_corr`, `spectral_folding_z`,
  `spectral_folding_pivot_hz`), wired both flags into album coherence, quorum
  guards, clipping attribution, and `forensic_evidence`, and synced all version
  metadata and documentation.

## [2.12.0] - 2026-11-24

### Added

- **Isolated narrowband spike filter (`_ceiling_without_isolated_spike`, `_motor_espectral.py`, engine `16.0`)**:
  strips up to two isolated narrowband interference spikes (e.g. `15.734 kHz`
  NTSC CRT horizontal-scan leakage) inside `10.0 kHz .. 0.88 * Nyquist` on
  `<= 48 kHz` tracks whenever the spike sits above a continuous `>= 1,500 Hz`
  dead void below `-60 dB` with `>= 12 dB` prominence, while leaving
  `>= 0.88 * Nyquist` shimmer, harmonic synth drones, and broadband brickwalls
  untouched.
- **Half-sample `+0.50` KBD probe & full 10-block fractional TDAC refinement (`P1-1 v2`, `_motor_espectral.py`)**:
  upgraded `MDCT-1024` fractional-sample TDAC refinement from `6` to `10`
  blocks and added an `allow_half_probe=True` `+0.50` sample KBD probe (with
  selective `+/-0.25` refinement when `max(z1024_trig, z_half_trig) >= 4.5`),
  strictly restricted to the primary block-0 call in
  `_probe_lapped_codec_lattice()` so fallback channels/blocks and Hi-Res
  decimation keep zero extra cost on clean tracks.
- **Expanded regression coverage**: added 3 deterministic regression/adversarial
  tests (`test_58`–`test_60` in `tests/test_forense_riguroso.py`), bringing the
  automated suite from **438** to **441 tests** while keeping the 320-track
  real-encoder validation benchmark at **100.0% sensitivity / 100.0% specificity**.

### Fixed

- **Hardened `psychoacoustic_mod_20k` thresholds (`_motor_espectral.py`)**:
  raised Branch 1 `drp_med` from `24.0` to `42.0 dB` and Branch 3 spread from
  `30.0` to `34.0 dB`, eliminating false positives on clean CD masters
  (`drp_med <= 36.8 dB`, `drp_iqr <= 28.7 dB`) while preserving deep
  frame-adaptive `> 20 kHz` modulation detection.
- **Relaxed `gentle_fullband_crests` guard (`_motor_bits.py`, `motor_flac.py`)**:
  raised the uncut full-band transition-edge guard from `18.0` to `25.0 dB/kHz`
  and restricted `has_codec_sig` cut-off jitter blocking to extreme jitter
  (`iqr_corte_hz > 1800.0 Hz`) so advisory jitter (`550–1800 Hz`) no longer
  disables the analog crest guard.
- **Fixed Rule 4 monotonicity inversion (`_motor_veredicto.py`)**:
  exempted smooth acoustic tracks (`acoustic_exemption`) in
  `0.70 <= rel_ceiling < 0.88` with `ratio <= 0.01` from the Rule 4 high/mid
  energy vote penalty so smooth `16.7–18.8 kHz` acoustic tracks no longer score
  lower (`0.55 SUSPICIOUS`) than darker `< 15.4 kHz` acoustic tracks
  (`0.75 PROBABLY LOSSLESS`).

### Changed

- **Engine & version bump (`15.1` -> `16.0`, version `2.11.1` -> `2.12.0`, `CACHE_SCHEMA_VERSION = "2.9.0"` unchanged)**:
  bumped `ENGINE_VERSION` to invalidate older caches, kept the JSON protocol
  schema unchanged (`2.9.0`), and synced `main.py`, `pyproject.toml`,
  `version_info.txt`, and documentation.

## [2.11.1] - 2026-11-23

### Added

- **Selective fractional-sample TDAC refinement (`P1-1`, `_motor_espectral.py`, engine `15.1`)**:
  added pure-NumPy / `pypocketfft` linear-phase fractional shifting (`_fractional_shift_f32`)
  and zero-overhead borderline refinement (`-0.25`, `+0.25`, `+0.50` samples)
  for `MDCT-1024`, `PQMF-576`, and `MDCT-512 (AC-3/E-AC-3)` with 2-tap
  adjacent-offset pair boosting and single-shift mismatched-window fallback.
  Catches sub-sample delayed `AAC 320`, `MP3 320`, and `Vorbis -q9` transcodes
  while keeping `0 ms` overhead on clean tracks (`Z < 5.0`).
- **Offline streaming AccurateRip v1/v2 CRCs (`_motor_bits.py`, `motor_flac.py`)**:
  added O(1)-memory `_AccurateRipAccumulator` and array counterpart
  `compute_accuraterip_crcs` for Red Book CDDA PCM (`16/44.1/2ch`), computing
  `v1`/`v2` (middle), `v1_first`/`v2_first` (skipping first 2,939 frames),
  `v1_last`/`v2_last` (excluding final 2,940 frames), and `sector_aligned`
  (`total_frames % 588 == 0`) under additive `result["accuraterip"]`.
- **Informative FLAC `vendor` string & diagnostic pre-echo/MGD metrics (`motor_flac.py`, `_motor_espectral.py`)**:
  exposed Vorbis-comment `vendor` in `meta["vendor"]` and strictly finite,
  bounded-cost diagnostic `pre_echo_ratio_db` and `mgd_hf_dispersion` keys in
  `esp` (purely additive in Engine `15.1`, zero scoring impact).
- **Expanded test & benchmark coverage**: added 5 regression/adversarial tests
  (bringing the automated suite from **433** to **438 tests**) and expanded
  `tests/benchmark_validacion.py` from **290** to **320 tracks** (39 families,
  100.0% sensitivity / 100.0% specificity) covering clean discrete-harmonic
  solo piano (`5.8–10.2 kHz`, TPDF & noise-shaped dither), percussive
  beat-locked studio mixes, and fractional-delay (`+0.25/+0.50`) laundered
  `AAC 320` & `MP3 320` fullband transcodes.

### Fixed

- **Band-envelope solo-piano acoustic decay guard (`_motor_espectral.py`, `_motor_veredicto.py`)**:
  added `_coarse_envelope_descent_db_khz()` (adjacent-band P75/P50 envelope
  descent), widened `subceiling_clean_acoustic_decay` to `5.8–13.5 kHz` with
  noise-shaped dither tolerance (`> 17.5 kHz`), extended the low-band brickwall
  and lapped-codec lattice entry floor down to `5.5 kHz`, lowered
  `_is_clean_album_support_track()` acoustic support floor to `0.25`, and
  guarded sub-12 kHz solo pianos against false `sfb21` and note-pitch IQR
  triggers while keeping all `ffmpeg` transcodes, `16/22.05 kHz` sinc upscales,
  and `16-in-24` zero-padded solo pianos caught.
- **Hardened `PQMF-32 (Musepack)` lattice detector (`_motor_espectral.py`)**:
  added split-half temporal consistency (`half >= 4` frames per half,
  `min(r_h1, r_h2) >= 3.5`), complex DFT phase coherence (`>= 0.70`), and
  MAD-floored robust background scaling (`z_mpc_rob >= 8.0`,
  `r_mpc_floored >= 7.5`), eliminating false positives on percussive and
  beat-locked studio mixes while preserving `7/7` detection on Musepack SV7/SV8.

### Changed

- **Engine & cache schema bump (`15.0` -> `15.1`, schema `2.8.0` -> `2.9.0`, version `2.11.0` -> `2.11.1`)**:
  bumped `ENGINE_VERSION`, `CACHE_SCHEMA_VERSION`, `main.py`, `pyproject.toml`,
  `version_info.txt`, and documentation.

## [2.11.0] - 2026-11-23

### Added

- **AC-3 / E-AC-3 `MDCT-512` (KBD $\alpha = 5$) filterbank lattice detector (`_motor_espectral.py`, engine `15.0`)**:
  added `CodecLatticeFamily.MDCT_512_AC3 = "MDCT-512 (AC-3/E-AC-3)"` with a
  pure-NumPy Kaiser-Bessel Derived (`np.i0`) 512-sample window (`hop = 256`,
  32 blocks, `Z >= 10.0`), ordered before `PQMF-32` so AC-3 and E-AC-3
  transcodes at `44.1/48 kHz` (`192–640 kbps`, even with `-cutoff 23500` in
  16-bit FLAC) are caught deterministically with accurate family attribution.
- **Pure-NumPy Hi-Res lapped-lattice decimation bridge (`88.2–192 kHz`, `_motor_espectral.py`)**:
  added integer Kaiser-FIR FFT decimation (`2:1` / `4:1`) and a cached
  `147/320` polyphase FIR bank (`96 -> 44.1 kHz`, reused after `2:1`
  decimation for `192 -> 44.1 kHz`) with phase-locked sample-index alignment
  and a single-block latency cap. Full-bandwidth `MP3 320`, `AAC 320`,
  `Vorbis -q9`, `Opus 256`, and `AC-3` transcodes upsampled into Hi-Res
  containers — even when masked by synthetic ultrasonic hiss above `22 kHz` —
  now trigger `mdct_lattice_detected` (`HARD_PROOF`) without `scipy` imports.
- **Quiet-block 16-in-24 noise-shaped dither guard (`_motor_espectral.py`, `_motor_veredicto.py`)**:
  added `noise_shaped_16_in_24` (plus diagnostic fields `quiet_hf_slope_db`,
  `quiet_hf_flatness`, `quiet_hf_floor_dbfs`) and
  `FindingCode.NOISE_SHAPED_16_IN_24` (`SOFT_BLOCKING`, `-0.30`) using
  P10-calibrated per-bin floor estimation on quiet blocks (`-92..-40 dBFS`
  RMS) so POW-r / Shibata / F-weighted 16-bit dither re-exported into 24-bit
  cannot hide behind `native_24bit_hf_tail`.
- **Inter-channel MSC & IPD high-frequency stereo coupling detector (`_motor_espectral.py`, `_motor_veredicto.py`)**:
  computed float64 cross-spectral magnitude-squared coherence (`MSC`) and
  inter-channel phase difference (`IPD`) inside the existing STFT L2 tile with
  a sliding `1 kHz` coherence-cliff scan over `6.0–18.5 kHz`, exposing English
  diagnostic keys (`msc_lo`, `msc_hi`, `msc_step_hf`, `ipd_phase_lock_hf`,
  `stereo_phase_coupling`) and `FindingCode.STEREO_PHASE_COUPLING`
  (`SOFT_BLOCKING`, `-0.25`, evaluated via `elif` after `sospecha_joint_stereo`).
- **Expanded test & benchmark coverage**: added 5 regression/adversarial tests
  (bringing the automated suite from **428** to **433 tests**) and expanded
  `tests/benchmark_validacion.py` from **260** to **290 tracks** (36 families)
  covering 24/44.1 warm high-DR masters, AC-3/E-AC-3 16-bit transcodes,
  Hi-Res upsampled transcodes with ultrasonic hiss masks, and noise-shaped
  16-in-24 dither.

### Changed

- **Engine & cache schema bump (`14.8` -> `15.0`, schema `2.7.0` -> `2.8.0`, version `2.10.6` -> `2.11.0`)**:
  bumped `ENGINE_VERSION`, `CACHE_SCHEMA_VERSION`, `main.py`, `pyproject.toml`,
  `version_info.txt`, and documentation; integrated `noise_shaped_16_in_24`
  and `stereo_phase_coupling` into album-coherence rescue and batch-cleanliness
  guards (`_motor_veredicto.py`).
- **Unlocked codec family attribution on `far_cutoff` tracks (`_motor_espectral.py`)**:
  removed the `clase_corte != "far_cutoff"` skip before lattice probing (keeping
  `ceiling_val >= 7000 Hz`) so `128–192 kbps` transcodes report their exact
  encoder family alongside the artificial cut-off.

### Fixed

- **16-bit grid tolerance parity (`_motor_bits.py`)**: aligned the float64
  fallback paths in `_StreamingBitDepthAccumulator` to `< 12.5 / 256.0`
  (`~0.048828`, matching the integer `int24` tolerance `(active + 12) & 0xFF <= 24`).
- **24-bit / 44.1 kHz warm studio master exemption (`_motor_espectral.py`, `_motor_veredicto.py`)**:
  extended `native_24bit_hf_tail` to `44.1 kHz` with a strict `<= -105 dBFS`
  converter stopband check and credited Rule 3 for verified `>= 95%` Nyquist
  24-bit ADC edges, eliminating standalone false positives on warm 24/44.1
  analog/synth studio masters while keeping `noise_shaped_16_in_24` blocked.

## [2.10.6] - 2026-11-22

### Changed

- **License migration to GNU AGPLv3+ (`AGPL-3.0-or-later`)**: relicensed the
  project from MIT to the GNU Affero General Public License v3.0 or later
  (`AGPL-3.0-or-later`), updated `LICENSE`, `pyproject.toml`, `README.md`,
  `docs/COMPARISON.md`, and bundled `LICENSE` in the PyInstaller distribution
  (`flac_verifier.spec`). Releases `v2.10.5` and earlier remain under the MIT
  terms under which they were published.
- **Application version bump (`2.10.5` -> `2.10.6`)**: updated `main.py`,
  `pyproject.toml`, `version_info.txt`, `README.md`, `SECURITY.md`,
  `docs/COMPARISON.md`, and `docs/VALIDATION.md` (`ENGINE_VERSION = "14.8"`
  and `CACHE_SCHEMA_VERSION = "2.7.0"` unchanged).

## [2.10.5] - 2026-11-22

### Added

- **Explicit state-machine enums & value objects across all layers**:
  introduced `BitStorageTier` and `DOP_MARKER_PAIRS` (`_motor_bits.py`),
  `SpectralMode` (`_motor_cache.py`), `FftBackendKind`, `DsdProfile`,
  `HiresMorphology`, and `HiresAssessment` (`_motor_espectral.py`),
  `AlbumCoherenceAction`, `AlbumQuorumKind`, and `AlbumQuorumDecision`
  (`_motor_veredicto.py`), `_CliOrderBuffer` (`verificar_flac.py`),
  `ThemeMode` and `set_mode()` (`theme.py`), `_RenderCounters`
  (`informe_pdf.py`), `PdfDestinationMode`, `BatchQueueState`, and
  `_ButtonUiSpec` (`gui.py`), and `CheckOutcome` (`comprobar_ejecutable.py`).
- **State-machine invariant test coverage**: added 12 focused regression tests
  across `tests/test_cache_y_paralelo.py`, `tests/test_blindaje.py`,
  `tests/test_forense_riguroso.py`, `tests/test_informe_pdf.py`,
  `tests/test_gui.py`, and `tests/test_empaquetado.py`, bringing the automated
  suite from **416** to **428 tests** with zero changes to forensic thresholds,
  scores, or verdicts (`ENGINE_VERSION = "14.8"`, `CACHE_SCHEMA_VERSION = "2.7.0"`).

### Changed

- **Application version bump (`2.10.4` -> `2.10.5`)**: updated `main.py`,
  `pyproject.toml`, `version_info.txt`, and documentation while preserving
  `ENGINE_VERSION = "14.8"` and `CACHE_SCHEMA_VERSION = "2.7.0"` unchanged
  (no cache invalidation or verdict drift).
- **Staged spectral post-processing & pure quorum evaluation (`_motor_espectral.py`, `_motor_veredicto.py`)**:
  decomposed post-STFT guards into `_apply_stationary_and_ms_guards`,
  `_probe_lapped_codec_lattice`, and `_probe_sbr_qmf_from_chosen`, extracted
  `_opus_corroboration_flags` and `_evaluate_album_quorum`, and enforced all
  four `VerdictCap` ranks in `_ScoreLedger.evaluate()`.
- **CLI & post-build checker ergonomics (`verificar_flac.py`, `main.py`, `comprobar_ejecutable.py`, `gui.py`)**:
  wrapped CLI folder listing in `retry_io`, emitted a clear notice when `--pdf`
  enables spectrogram PNG generation, centralized `--gui`/`-g` flag dispatch in
  `main.py`, added injectable `frozen`/`executable` parameters to
  `gui.engine_path()`, and distinguished `PASS`, `SKIP`, and `FAIL` outcomes in
  `comprobar_ejecutable.py`.

### Fixed

- **PDF import-order palette & lazy stream slicing (`informe_pdf.py`)**:
  pinned `OK_TONE`, `WARN_TONE`, `BAD_TONE`, `UNKNOWN_TONE`, and `DANGER_TONE`
  explicitly to the `"dark"` semantic hue source so importing `informe_pdf`
  while `theme.MODE == "light"` preserves >= 4.5:1 print contrast; made
  `_LazyStream` materialize remaining elements on open slices (`[:]`, `[1:]`).
- **Cache validation, temp-file concurrency & PNG hydration (`_motor_cache.py`, `motor_flac.py`, `_motor_espectral.py`)**:
  fixed `"notas"` -> `"notes"` list validation in `read_cache_entry()`,
  normalized `mode=None` via `SpectralMode.coerce`, added thread IDs to atomic
  cache temp filenames, eliminated duplicate cache JSON reads on
  `METRICS_HIT_NEEDS_PNG`, made `render_png_only()` idempotent with
  `effective_stereo` support, and closed process pools deterministically on
  early generator exit.
- **Accumulator, I/O backoff & GUI state invariants (`_motor_bits.py`, `motor_flac.py`, `gui.py`)**:
  prevented `ForensicBitsAccumulator.result()` from flipping `FAILED` to
  `COMPLETED` and released `_bitmap_hi16` on full-24-bit promotion; prevented
  unthrottled double-reads inside `_read_sf_block_with_retry()` backoff loops;
  reset spectrogram caches before fresh GUI runs; deferred hero layout during
  `_retheme()` instead of dropping it; removed duplicate PDF checkbox triggers
  and duplicate `_detail_visible` state; and bounded `_cancelled_run_ids`.

## [2.10.4] - 2026-11-22

### Added

- **Clean digital solo-acoustic decay exemption (`_motor_espectral.py`, engine `14.8`)**:
  added `subceiling_clean_acoustic_decay` (folded into `decaimiento_acustico_suave`)
  for clean digital solo-instrument recordings (such as solo piano masters with
  a `-60 dB` ceiling in `7.5-10.5 kHz`, low spectral centroid, smooth
  pre/post-ceiling decay with post-ceiling slope `< 16 dB/kHz`, and a silent or
  noise-shaped digital floor without analog tape hiss).
- **Dedicated low-band brickwall detector (`6.5-12.5 kHz`, `_motor_espectral.py`)**:
  added a fixed-width `~500 Hz` low-band cutoff pass (leaving the existing
  `>= 12 kHz` step scan untouched) and lowered `_gradient_edge_db_khz`'s lower
  clamp from `8000 Hz` to `5500 Hz`, ensuring `16/22.05 -> 44.1 kHz` sinc
  resamples and low-bitrate codec brickwalls (`MP3 64`, `AAC 64/96`, `Vorbis -q1`)
  are classified deterministically as `far_cutoff` (`HARD_PROOF`).
- **Schema `2.7.0` diagnostics & codes (`_motor_veredicto.py`, `_motor_espectral.py`)**:
  added `FindingCode.ALBUM_LOSSY_CONSISTENCY` (24 canonical `FindingCode`
  members total, emitted on shallow copy in `apply_album_coherence`'s lossy
  conviction branch) and exposed `esp["psycho_detector_error"]` when
  `PsychoacousticSTFTAccumulator` records an internal runtime failure (omitted
  on clean runs).
- **Typed domain enums & value objects (`_motor_bits.py`, `_motor_espectral.py`, `_motor_veredicto.py`, `motor_flac.py`, `verificar_flac.py`)**:
  introduced `Verdict`, `Md5Status`, `LsbStatus`, `CutoffClass`,
  `CodecLatticeFamily`, `EvidenceTier`, `AccumulatorState`, `CacheStatus`,
  `StreamEventType`, `CutoffAssessment`, `ScoreEvaluation`, `BatchTask`, and
  `CliTarget`, plus `functools.lru_cache` on deterministic DSP filterbank
  windows.
- **Expanded adversarial & state-machine test coverage**: added 10 tests across
  `tests/test_blindaje.py`, `tests/test_cache_y_paralelo.py`,
  `tests/test_forense_riguroso.py`, `tests/test_gui.py`, and
  `tests/test_protocolo.py` (including `test_47_clean_digital_solo_piano_vs_lowband_fakes_and_schema_270`),
  bringing the automated suite from **406** to **416 tests**.

### Changed

- **Engine & cache schema bump (`motor_flac.py`)**: raised `ENGINE_VERSION`
  from `"14.7"` to **`"14.8"`**, `CACHE_SCHEMA_VERSION` from `"2.6.0"` to
  **`"2.7.0"`**, and application version to **`"2.10.4"`** (`main.py`,
  `pyproject.toml`, `version_info.txt`).
- **Evidence-tier calibration (`_motor_veredicto.py`)**: `_ScoreLedger` now
  tracks `has_hard_proof` explicitly via `EvidenceTier.HARD_PROOF` and scores
  an isolated, uncorroborated `LOW_SPECTRAL_CEILING` as
  `EvidenceTier.SOFT_BLOCKING` (capped at `SUSPICIOUS`, `score >= 0.50`, never
  `PROBABLE UPSCALE` without a cutoff, codec signature, or second evidence
  family).

### Fixed

- **Unicode non-decimal digits in natural sorting (`gui.py`, `motor_flac.py`)**:
  switched `natural_sort_key()` from `str.isdigit()` to `str.isdecimal()` so
  folder and track names containing isolated non-decimal Unicode digits (such
  as `²` in `"Album2²"` or `①` in `"①01 - Intro.flac"`) no longer raise
  `ValueError` during `int()` conversion, while preserving numeric sorting for
  fullwidth decimal digits (`"０１"`). Thanks to `@chropic` (PR #15).
- **Streaming I/O & state-machine invariants (`motor_flac.py`, `_motor_bits.py`, `_motor_veredicto.py`)**:
  fixed closed-handle seek after reopen failure in `_read_sf_block_with_retry`,
  unified 32-bit fallback handling (`offset == 0` only), enforced strict
  `error XOR veredicto` on late exceptions, enforced terminal state guards on
  streaming accumulators, and made `apply_album_coherence` strictly idempotent
  across repeated calls.

## [2.10.3] - 2026-11-21

### Added

- Typed `FindingCode(str, Enum)` covering all 23 canonical forensic penalty
  codes in `_motor_veredicto.py` (re-exported in `motor_flac.py`), recorded in
  `esp["finding_codes"]` by `_ScoreLedger` and evaluated deterministically by
  `_deserves_album_coherence` (with automatic fallback to legacy substring
  matching when `finding_codes` is absent or out of sync).
- Observable runtime failure diagnostics (`sbr_detector_error` and
  `mdct_detector_error`) in `_detect_sbr_qmf_replication`,
  `_eval_lapped_codec_grid`, and `_detect_lapped_codec_grid` fallback paths
  (`_motor_espectral.py`), omitted on clean execution.
- Privacy-safe `--real-corpus [MANIFEST_JSON]` real-album validation mode in
  `tests/benchmark_validacion.py` (defaulting to gitignored `.local_corpus.json`),
  combinable with `--check`, non-mutating, and gracefully skipping missing
  manifests or unmounted paths.
- 4 focused unit tests in `tests/test_forense_riguroso.py` bringing the
  automated suite from **402** to **406 tests**: `FindingCode` emission across
  `calculate_score`, typed album coherence rescue & shallow-copy clearing with
  legacy fallback, detector error diagnostics & fallback propagation, and
  `--real-corpus` manifest pass/mismatch/skip behaviour.

### Changed

- Raised `CACHE_SCHEMA_VERSION` to **`"2.6.0"`** (`motor_flac.py`) for the new
  `esp["finding_codes"]` field while keeping `ENGINE_VERSION = "14.7"` unchanged
  (zero changes to scores or verdicts), and bumped application version to
  **`2.10.3`** (`main.py`, `pyproject.toml`, `version_info.txt`).
- Consolidated physical exemption predicates in `_motor_veredicto.py` into
  single-source helpers (`_has_clean_active_24bit_lattice`,
  `_is_codec_clean_core`, `_allows_dark_sparse_iqr_rescue`,
  `_allows_24b_dark_vhs_rescue`) while keeping every scoring edge case
  bit-identical.
- Internal code and test hygiene: removed dead `"CONFIRMED LOSSY"` literal in
  `_is_lossy_codec_quorum_track`, renamed `_BlockAnalysis._dr_slope` to
  `_dr_remainder`, renamed `gives` to `dh` in `_spectral_metrics`, and removed
  built-in `input` variable shadowing in `_motor_cache.py`,
  `tests/test_cache_y_paralelo.py`, and `tests/test_estructura.py`.

## [2.10.2] - 2026-11-21

### Added

- Deterministic regression test `test_46_dark_ambient_analog_tape_subceiling_decay_and_uncut_crest_guard`
  in `tests/test_forense_riguroso.py` bringing the automated suite from **401**
  to **402 tests**: verifies sub-10.5 kHz dark ambient analog tape decay,
  rejects digital-floor upscales and upper-band MDCT transcodes hidden below a
  low musical ceiling, and guards isolated full-scale analog transient crests on
  uncut full-band masters.

### Changed

- Raised `ENGINE_VERSION` to **`"14.7"`** (`motor_flac.py`) and application
  version to **`2.10.2`** (`main.py`, `pyproject.toml`, `version_info.txt`).
- Lowered the clean album support quorum floor for `decaimiento_acustico_suave`
  tracks in `_is_clean_album_support_track` (`_motor_veredicto.py`) from `55%`
  to `35%` of Nyquist to stay consistent with the `7.5 kHz` sub-ceiling analog
  floor lower bound.

### Fixed

- **Dark ambient / analog tape sub-ceiling false positive (`_motor_espectral.py`)**:
  recognised genuine low-centroid (`< 1200 Hz`) tracks whose `-60 dB` relative
  activity contour crosses early (`7.5–10.5 kHz`) while calibrated dBFS/bin
  analog tape/preamp hiss (`> -82 dBFS/bin`) tapers smoothly across
  `12–21.7 kHz` with no cut-off (`subceiling_analog_floor` inside
  `decaimiento_acustico_suave`). Thanks to `@cizzop` for reporting and providing
  the spotless EAC CD rip of *Godspeed You! Black Emperor — Yanqui U.X.O.*
  (`02 - 09‐15‐00, Part 2.flac`).
- **Upper-band lapped-codec coverage below low musical ceilings (`_motor_espectral.py`)**:
  lowered the `_detect_lapped_codec_grid` entry floor to `7.0 kHz` and added a
  fullband (`12.0–20.5 kHz` + `CELT-960`) fallback probe when adaptive passband
  analysis on `7.0–17.5 kHz` tracks finds no lattice, catching high-bitrate
  `MP3`, `AAC`, `Vorbis`, and `Opus` transcodes that hide inside the sub-ceiling
  tape-hiss band.
- **Full-band uncut analog transient crest guard (`_motor_bits.py`, `motor_flac.py`)**:
  isolated 1–2 sample `0 dBFS` peaks on uncut full-band masters (`no_cutoff`,
  ceiling `>= 88%` of Nyquist, transition gradient `< 18 dB/kHz`, zero codec
  signatures) no longer trigger `clipping_reconstruccion_lossy` (`Gibbs
  ringing`), restoring album quorum consistency on dynamic analog recordings
  such as Track 03 (`rockets fall on Rocket Falls.`) of *Yanqui U.X.O.*.

## [2.10.1] - 2026-11-16

### Added

- Non-mutating `--check` mode and explicit per-family generator backend reporting
  (`ffmpeg`, `dsp_fallback`, `native_dsp`) in `tests/benchmark_validacion.py`.
- 18 targeted regression tests bringing the automated suite from **383** to
  **401 tests**: multichannel (`>2` channels) analysis and PNG rendering,
  zero-energy spectral guard, `L = -R` anti-phase rescue, normalized album
  folder grouping, malformed cache JSON & corrupted PNG header isolation,
  mode-scoped PNG filenames & atomic temp replacement, fresh caller path
  stamping, mid-stream decode/truncation guards, per-channel bounded
  `_ClippingAccumulator` (`L/R/L` isolation, boundary streaks, `<2 MiB` heap),
  silence & MD5-mismatch short-circuiting, `build.verify()` non-zero exit check,
  CLI indeterminate summary output, `informe_pdf.generate` robustness, POSIX
  process-group tree cleanup, and GUI multi-album partial failure tracking.

### Changed

- Raised `ENGINE_VERSION` to **`"14.6"`** (`motor_flac.py`),
  `CACHE_SCHEMA_VERSION` to **`"2.5.0"`** (`motor_flac.py`), and application
  version to **`2.10.1`** (`main.py`, `pyproject.toml`, `version_info.txt`).
- Replaced the per-file `self._clip_lengths` Python list in `_BlockAnalysis` with
  a bounded `O(channels)` per-channel `_ClippingAccumulator` (`_motor_bits.py`),
  dropping 4-minute alternating clipping peak heap from `53.55 MiB` to
  `0.27 MiB` while keeping `O(1)` scaling across track length.
- Short-circuited `_BlockAnalysis.result()` before BDI, ForensicBits, STFT, and
  PNG generation on digital silence and `STREAMINFO MD5` mismatches.

### Fixed

- **Multichannel & anti-phase spectral blindness (`_motor_espectral.py`)**:
  multichannel (`>=3` ch) FLACs no longer discard Centre/Surround channels when
  Front L/R are silent, out-of-phase (`L = -R`) stereo blocks no longer score
  `-inf` activity or lose Hi-Res/SBR/MDCT detection, and `_spectral_metrics` now
  rejects all-floor signals via a zero-energy guard instead of reporting
  `ceiling = Nyquist` (`GENUINE LOSSLESS`).
- **Cache, PNG & path hardening (`_motor_cache.py`, `motor_flac.py`,
  `_motor_veredicto.py`)**: malformed cache JSON roots or non-dict nested fields
  degrade cleanly to `MISS`, PNG spectrograms are mode-scoped and written
  atomically with 8-byte PNG signature validation on read, cache hits refresh
  caller `ruta`/`archivo`, album coherence normalizes folder paths, mid-stream
  `sf.SoundFile` failures (`offset > 0`) no longer splice into `s32` fallback,
  and `_hydrate_cached_png` uses a fresh accumulator with sample-count checks.
- **Clipping boundary & cross-channel streaks (`_motor_bits.py`)**: fixed
  `_streaks` losing `previous_count` when the next block begins with `starts[0] > 0`,
  and prevented alternating single-sample `L, R, L` peaks from merging into false
  clipping runs.
- **CLI, PDF, build & GUI lifecycle**: `build.py:verify()` raises `SystemExit`
  on non-zero `--version` exits; `verificar_flac.py` includes indeterminate count
  in folder summaries; `informe_pdf.generate()` guards `indice_original` sorting
  and pre-build path resolution inside `try/except`; `gui.py` isolates POSIX
  subprocesses (`start_new_session=True` / `os.killpg`) and surfaces partial
  multi-album batch failures as `RunState.ERROR`; `tests/benchmark_validacion.py`
  fixes the unchecked Vorbis `-q10` overwrite bug.

## [2.10.0] - 2026-11-16

### Storage & PDF Output

- Moved default per-track cache entries (`CACHE_SCHEMA_VERSION = "2.4.0"`,
  `ENGINE_VERSION = "14.5"` unchanged) and working PNG spectrograms out of music
  folders into the OS user cache directory (`%LOCALAPPDATA%\FLAC_Verifier\cache\`,
  `~/Library/Caches/FLAC_Verifier/cache/`, or
  `$XDG_CACHE_HOME/flac-verifier/cache/`), keyed by a 16-char SHA-256 hash of the
  normalized album path so identically named tracks from different albums never
  collide (`_motor_cache.py`, `_motor_espectral.py`, `motor_flac.py`). Added
  `FLAC_VERIFIER_CACHE_DIR` to redirect the cache root when needed.
- Added `--output-dir PATH` across `motor_flac.py`, `main.py`, `informe_pdf.py`,
  and the left sidebar in `gui.py` so PDF reports can be written outside
  read-only NAS/ZFS/seedbox folders using disambiguated filenames
  (`<Album>_flac_verifier_report.pdf`, falling back to `<Parent>_<Album>` and
  numeric suffixes on collision). In the GUI, **Generate PDF report** now starts
  unchecked by default and reveals explicit **Save in each album folder** vs
  **Save in custom folder...** destination options when enabled. Read-only
  album PDF write errors continue to emit non-blocking `aviso` events without
  aborting batches.

### GUI Multi-Album Queue, Live Filters & Viewport Virtualization

- Added recursive folder-tree discovery (`discover_album_queue`) sorted with
  `natural_sort_key` and pruning hidden/system folders (`.git`, `_spectrograms`,
  `__pycache__`, `$RECYCLE.BIN`, `System Volume Information`, `@eaDir`,
  `#recycle`) so dropping an artist or boxset tree onto `gui.py` scans
  album-by-album sequentially while keeping `motor_flac.py`'s single-album Unix
  CLI contract intact (`Album X / Y` progress, relative folder context in table
  rows, tooltips, inspector header, and summary card, plus immediate full-queue
  termination on **Cancel**).
- Added a theme-aware live quick-filter bar above the results table (`All (N)`,
  `Flagged (N)`, `Suspicious (N)`, `Errors (N)`) that updates counts in real
  time as tracks arrive and switches row visibility immediately without
  re-running the engine.
- Eliminated multi-second UI freezes on large batches (2,000+ tracks) through
  `O(visible_rows)` canvas viewport virtualization, a pooled inspector issue row
  list (removing duplicate widget rebuilds on selection), and non-blocking
  priority async spectrogram decoding with pre-scaled preview thumbnails
  (`MAX_PIL_SPECTROGRAM_CACHE = 512`, `MAX_SPECTROGRAM_CACHE = 256`).

### I/O Resilience & Packaging

- Added bounded retry backoff (`retry_io`, `IO_RETRY_DELAYS = (0.25, 0.75)`, 3
  attempts) for transient NAS/SMB/NFS spin-down `OSError`, `MutagenError`
  (`__cause__` `OSError`), and `LibsndfileError(code=2)` failures when opening or
  streaming audio (`_motor_bits.py`, `motor_flac.py`, `_motor_cache.py`),
  reopening stale file handles at exact frame offsets to preserve bit-exact
  `STREAMINFO MD5` verification while failing fast on logical header/format
  errors.
- Added PEP 621 `pyproject.toml` (`flac-verifier` and `flac-motor` console
  scripts, `gui`/`pdf`/`all` extras mirroring `requirements.txt`, and `Logo` /
  `Logo.icons` package data) for `uv tool install`, `uvx`, and `pipx`, updating
  `main.VERSION` and `version_info.txt` to `2.10.0` and expanding the test
  suite from **359** to **383 tests**.

## [2.9.9] - 2026-11-16

### Forensic Calibration

- Raised `ENGINE_VERSION` to `"14.5"` (`motor_flac.py`) and expanded the
  automated test suite to **359 tests** (`tests/test_forense_riguroso.py`).
- Added sub-ceiling 24-bit converter roll-off detection (`native_24bit_hf_tail`
  in `_motor_espectral.py`) and exempted genuine high-headroom `24-bit / 48 kHz`
  studio masters from the Rule 5 container penalty (`"not backed by the content"`
  in `_motor_veredicto.py`) when smooth acoustic/low-brightness decay, active
  native 24-bit LSB entropy, zero lossy codec signatures, and a continuous
  post-CD (`22.2-23.8 kHz`) converter roll-off into the Nyquist stopband are
  simultaneously verified, while continuing to flag `16/44.1 -> 24/48` dithered
  upscales and lossy repackages. Thanks to `@cizzop` for reporting and providing
  the high-DR `24-bit / 48 kHz` Bandcamp studio master (*Pile - Green and Gray*)
  that exposed this interaction.

## [2.9.8] - 2026-11-15

### Verdict Clarity, UI & Documentation

- Raised `ENGINE_VERSION` to `"14.4"` (`motor_flac.py`): separated
  informational/positive `notes` from real defects (`problemas`) across
  `_motor_veredicto.py`, `_motor_bits.py`, and `motor_flac.py` while keeping
  the NDJSON protocol backward-compatible, so clean or album-coherent tracks
  display **Technical notes** instead of **Detected issues**; avoided labeling
  `20.00 kHz` shelves as `Opus (libopus)` when a non-Opus filterbank is
  identified; consolidated 16-in-24 boundary micro-dither reporting (`~16`
  effective bits); and closed parallel worker pools deterministically.
- Fixed a GUI queue-draining TOCTOU race (`gui.py`) that could strand the final
  `__fin__` event at `N / N` with an unresponsive `Cancel` button, and ensured
  the GUI always generates and displays PNG spectrograms (`--png`) even when
  PDF report generation is unchecked.
- Rewrote forensic findings and bit-depth conclusions in plain-English-first
  language followed by exact physical metrics, removing internal development
  prefixes (`Vector 4:` / `Vector 5:`) and grammar slips.
- Polished `informe_pdf.py` and `verificar_flac.py` so `PROBABLY LOSSLESS` uses
  an approving soft tone distinct from `SUSPICIOUS` warning amber, and per-track
  PDF cards avoid repeating forensic evidence already covered in issues/notes.
- Standardized the interactive GUI, CLI, and PDF cover on full-track analysis
  mode (`mode="full"` default; removed spectral mode and seconds pickers from
  the UI while silently retaining `--mode` and `--seconds` for scripts and
  benchmarks).
- Moved `DESIGN.md`, `COMPARISON.md`, and `VALIDATION.md` under `docs/` and
  added automated screenshots of the batch inspector
  (`docs/screenshots/batch_inspector.png`) and PDF report
  (`docs/screenshots/pdf_report.png`).

### Forensic Calibration

- Raised `ENGINE_VERSION` to `"14.1"` and expanded the automated test suite to
  **358 tests** (`tests/test_forense_riguroso.py`).
- Added hot `0 dBFS` clipped `44.1 -> 96 kHz` polyphase skirt upscale detection
  (`clipped_skirt_44k` inside `_diagnose_hires_authenticity`) while widening the
  genuine 3-pole analogue 24/96 roll-off ceiling guard (`jump_db < 23.2`).
- Extended `CELT-960` (Opus) lapped-transform detection to `44.1 kHz` streams
  above `14.5 kHz`, added sub-threshold (`mdct_lattice_snr >= 3.8`) corroboration
  for `20.00 kHz` Opus/WMA brickwall shelves (`sospecha_corte_opus_20k`), and
  caught `20.00 kHz` wide-modulation outliers (`brecha_modulacion_20k_db >= 25.0 dB`)
  inside confirmed lossy-codec batches.
- Refined static LTI / gentle TPDF dither floor clamping for
  `modulacion_psicoacustica_20k`, narrow-midrange genuine stereo M/S guards,
  post-ceiling smooth acoustic decay exemptions, `24/44.1` active-LSB ADC/acoustic
  exemptions (including `--no-md5` album coherence), and mixed VHS/archival album
  coherence (`40-74%` clean support with zero codec flags).
- Raised `ENGINE_VERSION` to `"14.0"` and expanded the automated test suite to
  **357 tests** (`tests/test_forense_riguroso.py`).
- Added `continuous_steep_rolloff` to `_diagnose_hires_authenticity` in
  `_motor_espectral.py` (`worse_slope > -15.0`, transition skirts `> -18.0`,
  `jump_db < 40.0`, ultrasonic floor `> -105 dBFS`, and `24.5-28 kHz` to
  `34-42 kHz` decay `>= 7.5 dB`) so steep continuous 24/96 synth/console
  masters pass while 44.1/48 kHz bounces over flat tape hiss remain flagged.
- Guarded `_ms_dynamic_collapse` and low-ceiling `iqr_corte_hz` in
  `_SpectralAccumulator.result()` when a genuine Hi-Res master either rolls off
  cleanly below `13.5 kHz` (`hires_clean_rolloff`) or carries continuous stereo
  ultrasonic Side energy in `24-36 kHz` (`hires_ultrasonic_stereo`).
- Extended `apply_album_coherence` (`_motor_veredicto.py`) and
  `classify_batch_disposition` (`motor_flac.py`) with a complementary `>= 75%`
  lossy-codec batch quorum (`mdct_lattice_detected` or sharp 48 kHz `78-87%`
  Nyquist `~20 kHz` Opus/codec brickwall) to catch dark/low-ceiling intros
  (`techo_rel_nyquist < 0.72`, `mdct_lattice_snr >= 3.5`) inside transcoded
  albums without affecting standalone or genuine batches.

### Performance, Packaging & GUI

- Raised `ENGINE_VERSION` to `"13.9"` (`tests/test_rendimiento.py` and
  `tests/test_gui.py`).
- Added native `<i2` / `<i4` (`PCM_16` / `PCM_24`) single-pass streaming decode
  with preallocated block buffers, reusable `_Int24Packer` `<u4` scratch buffers
  (`2.5x` faster 24-bit MD5 packing), shared `abs_q` lattice/clipping passes,
  O(1)-RAM `_StreamingBitDepthAccumulator`, and an L1 compact upper-16-bit
  bitmap in `ForensicBitsAccumulator`.
- Replaced `scipy.signal.resample_poly` with a pure-NumPy `(160, 21)` Kaiser
  (`beta=8.6`) polyphase resampler (`_resample_celt_44k_to_48k_slice`), loaded
  `pypocketfft` directly via `spec_from_file_location` in frozen mode without
  importing `scipy`, added cached `(36, 18)` matrix multiplication for `PQMF-576`
  (`_get_mdct36_basis`), precomputed `(bins, 10)` subband weights in
  `PsychoacousticSTFTAccumulator`, replaced full-block complex STFT allocations
  with 64-frame L2-tiled zero-allocation STFT + Parseval Mid/Side power identity
  (`3.7x` faster STFT+power, zero forensic threshold changes), and switched
  spectrogram resizing to `mode="L"` pre-LUT.
- Pruned `scipy` Python/compiled modules, duplicate `scipy.libs` OpenBLAS,
  optional codecs (`PIL._avif`, `PIL._webp`), unused stdlib binaries (`ssl`,
  `sqlite3`), and Tcl timezone/locale catalogs (`tzdata`, `msgs`) in
  `flac_verifier.spec`, shrinking `dist/FLAC_Verifier` from `164.46 MB` (`1,304`
  files) to `66.14 MB` (`463` files, `-59.8%` size and `-64.5%` file count).
- Overhauled GUI batch responsiveness and theme switching in `gui.py`: replaced
  per-row `CTkFrame`/`CTkLabel`/3-widget chips with zero-canvas `_FlatRowFrame`,
  `_FlatRowLabel`, DPI-cached `_tk_icon`, and 3x-supersampled `_VerdictChip`
  pills (`300-row _retheme` reduced from `5,968 ms` to `~540 ms`, `11.1x`
  faster; `300-row _add_row` `4.9x` faster), switched row selection to O(1),
  coalesced batch log/hero updates per queue tick, debounced table resize to
  `16 ms`, and added background daemon PIL spectrogram pre-warming.
- Eliminated redundant child-interpreter process probing (`_probe_processes`),
  forwarded pre-validated metadata across batch workers, and cached footer
  colours/version in `informe_pdf.py`.

## [2.9.7] - 2026-11-14

### Changed & Fixed

- Raised `ENGINE_VERSION` to `"13.7"` and expanded the automated test suite to
  **352 tests** (`tests/test_forense_riguroso.py` Case `test_42`).
- Refined `_diagnose_hires_authenticity()` in `_motor_espectral.py` to separate
  quiet 24/96 studio masters using ~29.5 kHz ultrasonic mastering LPFs into 24-bit
  TPDF dither from genuine 44.1/48 -> 96+ kHz upscales:
  - Constrained the `(jump_db > 21.0 and level_after_db < -125.0)` brickwall
    branch so it only fires when the 23.8-25.8 kHz Nyquist midpoint is already at
    digital silence (`level_mid_44k_db < -120.0`) or exhibits a true transition
    cliff (`drop_mid_44k_db > 21.0 and min(worse_slope, slope_skirt_44k) < -18.5`),
    leaving `muro_24k`, `skirt_44k_brickwall`, and `skirt_48k_brickwall` strict
    for true 44.1/48 kHz upscales and 48 kHz stems.
  - Added `ultrasonic_studio_rolloff` backed by passband ultrasonic SNR
    (`snr_ultra_pass_db >= 20.0` in `25.5-27.5 kHz` above the `31-42 kHz`
    stopband) so quiet genuine 24/96 tracks are recognized as authentic even when
    sub-bass/midrange level pushes the relative `-60 dB` ceiling below 22.05 kHz.
- Added a centered upper-mid vocal guard (`_has_centered_upper_mid_vocal()` in
  `_motor_espectral.py`) across both static and dynamic M/S asymmetry paths:
  when `9-13 kHz` already shows a `>= 22.0 dB` Mid-over-Side lead with `< 4.0 dB`
  additional collapse into `15.5-19.8 kHz`, dry wide-panned acoustic arrangements
  with a centered mono vocal no longer trigger false `sospecha_joint_stereo`.
- Checked `ceiling >= LIMIT_CD_HZ` before adding the analogue/DSD morphology
  note in `_motor_veredicto.py` so that explanatory note is attached only when a
  genuine Hi-Res track's relative ceiling dips below 22.05 kHz.

## [2.9.6] - 2026-11-13

### Changed & Fixed

- Raised `ENGINE_VERSION` to `"13.6"` and expanded the automated test suite to
  **351 tests** (`tests/test_forense_riguroso.py` Case `test_41`,
  `tests/test_cache_y_paralelo.py` `TestStateMachines`, and `tests/test_gui.py`
  `TestExplicitStateMachines`).
- Added midpoint-anchored polyphase transition-skirt brickwall detection
  (`skirt_44k_brickwall` across `19.8-26.2 kHz` anchored on the `23.8-25.8 kHz`
  midpoint drop, and `skirt_48k_brickwall` across `22.5-26.8 kHz` anchored on
  the `26.2-28.2 kHz` midpoint drop against the `28.5-38.5 kHz` ultrasonic
  stopband) in `_diagnose_hires_authenticity` (`_motor_espectral.py`) so hot
  `0 dBFS` short-kernel resampler upscales (`44.1/48 kHz -> 88.2/96+ kHz`) are
  caught without false-positiving on genuine 24/96 studio masters with ~30 kHz
  mastering filters, analogue roll-off, or DSD tracks.
- Formalized internal lifecycle state machines using explicit `str, Enum` types:
  - `CliTarget` (`main.py`), `AccumulatorState` across `ForensicBitsAccumulator`,
    `_SpectralAccumulator`, and `_BlockAnalysis` with post-completion `.add()`
    guards and idempotent `.result()` caching, `CacheLookupStatus` in
    `_motor_cache.py`, and `StreamEvent`, `BatchDisposition`,
    `plan_batch_cache()`, and `classify_batch_disposition()` in `motor_flac.py`
    (wiring fast `METRICS_HIT_NEEDS_PNG` hydration into batch execution).
  - `RunState`, `SurfaceMode`, `HeroMode`, `SpectrogramState`, `LOG_LEVEL_TAGS`,
    monotonic `run_id` cancellation fencing in `output_reader`,
    `ProcessManager`, `_process`, and `_finish`, plus `ui_snapshot()` and
    strict `SpectrogramState.READY` gating on `btn_open_spectrogram` in `gui.py`.
- Added repository security & automation infrastructure: `SECURITY.md`,
  `.github/dependabot.yml` (`pip` and `github-actions`),
  `.github/workflows/codeql.yml` (Python + GitHub Actions static analysis), and
  explicit `permissions: contents: read` in `.github/workflows/ci.yml`.

## [2.9.5] - 2026-11-12

### Changed & Fixed

- Raised `ENGINE_VERSION` to `"13.5"` and expanded the automated test suite to
  **347 tests**
  (`test_40_hires_70s_analogue_rolloff_coherence_and_48k_mp3_v0_pqmf_jitter` in
  `tests/test_forense_riguroso.py`):
  - **1970s Hi-Res analogue roll-off calibration (`_motor_espectral.py`)**:
    In `_diagnose_hires_authenticity`, added a strictly guarded multi-pole
    analogue decay path for `14.5 <= jump_db < 22.5` requiring gentle local
    slope (`worse_slope > -12.0`), continuous ultrasonic floor
    (`level_after_db > -122.0`), progressive 14–20.8 kHz roll-off
    (`level_14_17k - level_before_db >= 1.5` and `fall_14_17k_db > 10.0`), and
    zero brickwall/aliasing/DSD/prior-cutoff flags.
  - **48 kHz `PQMF-576` subband alignment & active stopband slicing
    (`_motor_espectral.py`)**: Appended an 8-subband frequency-aligned
    `PQMF-576` passband (`14.25–20.25 kHz` at 48 kHz, skipping redundant
    Musepack re-checks in fullband mode), added active-subband filtering when
    4–7 subbands exceed `0.05 * max_sub_rms`, and lowered `_SpectralAccumulator`
    opposite-channel / Mid lattice fallback triggers from `4.5`/`5.0` to `3.2`.
  - **Extreme cut-off jitter soft-blocking tier (`_motor_veredicto.py`)**:
    Split `iqr_corte_hz` penalties in `calculate_score` so extreme
    uncorroborated cut-off jitter (`iqr > 1800 Hz`, guarded against
    `es_estacionario`, `rolloff_analogico_genuino`, and `es_transferencia_dsd`)
    penalizes `0.30` with `blocks_max_verdict=True` (capped at `"SUSPICIOUS"`),
    while moderate `550–1800 Hz` jitter stays an advisory `0.20` note.
  - **Complementary 75% Hi-Res album coherence (`_motor_veredicto.py`)**:
    Lowered the `apply_album_coherence` quorum ratio from `0.80` to `0.75`
    with matching `N // 4` candidate limit, enforced fail-closed
    `lsbs == "active"` verification for 24-bit `>= 88.2 kHz` tracks, and
    allowed Hi-Res Rule 1/2 strings (`"below the cd band"`,
    `"not backed by content"`) at `>= 88.2 kHz` while keeping Rule 5
    (`"not backed by the content"`) rejected at `<= 48 kHz`.

## [2.9.4] - 2026-11-12

### Changed & Fixed

- Raised `ENGINE_VERSION` to `"13.4"` and expanded the automated test suite to
  **346 tests** (`test_39_opus_hf_subwindow_dynamic_ms_spared_and_near_nyquist_coherence`
  in `tests/test_forense_riguroso.py`):
  - **HF multi-subwindow selection for `CELT-960 (Opus)` & borderline channel
    fallback (`_motor_espectral.py`, `motor_flac.py`)**: Added
    `_select_hf_subwindow_candidates(mono, needed, max_windows=3)` ranking up to
    3 non-overlapping windows by 75th-percentile second-order difference energy
    so sparse-cymbal 44.1 kHz Opus transcodes are caught even between cymbal
    hits, and enabled opposite-channel fallback in `_SpectralAccumulator.result()`
    whenever the primary lattice SNR reaches `4.5`.
  - **Dynamic Mid/Side stereo collapse calibration (`_motor_espectral.py`)**:
    In `_SpectralAccumulator.result()`, fused `_ms_dynamic_collapse` only when
    `delta_corte_ms_hz >= 800.0` or (`caida_side_agudos_db >= 6.0` and
    `_ms_p95_db >= 25.0`), eliminating false Joint-Stereo flags on wide-synth /
    centered-drum studio mixes without losing real codec detections.
  - **Album coherence quorum & `near_nyquist_cutoff` eligibility
    (`_motor_veredicto.py`)**: Lowered the full-band clean quorum floor in
    `_is_clean_quorum_track` from `0.70` to `0.60`, allowed
    `"anti-alias filter of a legitimate master"` notes with
    `near_nyquist_cutoff` (`not corte_artificial` and `iqr_corte_hz <= 550.0`)
    into `_deserves_album_coherence`, and continued rejecting `far_cutoff` /
    `corte_artificial` steps.

## [2.9.3] - 2026-11-12

### Fixed

- **The packaged `.exe` of 2.9.2 had the codec-lattice detector switched off.**
  `_detect_lapped_codec_grid` imports `scipy.signal` for the 44.1 kHz Opus
  resampler. Inside the frozen engine that import failed with
  `ModuleNotFoundError: No module named 'importlib.resources'` (it is required by
  the compiled `scipy.stats._sobol`, which `scipy.signal` drags in and which
  PyInstaller cannot see). The detector's `except Exception` swallowed the error
  and returned "nothing found", so MDCT/PQMF/CELT transcodes were reported as
  clean by the executable while the source code flagged them. Measured on a real
  `libopus` 96k transcode: source `PROBABLE UPSCALE` (`CELT-960`, Z = 9.67),
  2.9.2 executable `PROBABLY LOSSLESS` (Z = 0.0). `flac_verifier.spec` now
  declares `importlib.resources`; no calculation changed.
- Raised `ENGINE_VERSION` to `"13.3"` only to invalidate the results that the
  2.9.2 executable had cached under `"13.2"` with the detector dead.

### Added

- `comprobar_ejecutable.py` step 8: a real Opus transcode must be flagged by the
  frozen engine exactly as by the source (skipped, with the reason printed, when
  `ffmpeg` is missing). Steps 1-7 could not see this failure because their short
  fixtures give a lattice Z of 0.0 in both modes.
- `tests/test_empaquetado.py` now requires `importlib.resources` in the `.spec`.

## [2.9.2] - 2026-11-11

### Added

- Raised `ENGINE_VERSION` to `"13.2"` and expanded the automated test suite to
  **345 tests** across `_motor_bits.py`, `_motor_espectral.py`,
  `_motor_veredicto.py`, `_motor_cache.py`, `motor_flac.py`, `verificar_flac.py`,
  `main.py`, `gui.py` and `tests/`:
  - **Filterbank & subband lattice calibration (`_motor_espectral.py`)**:
    - Added the ISO/IEC 14496-3 AAC / WMA 2048-sample Sine analysis window
      (`_get_sine_2048`) alongside Vorbis and AAC `KBD` ($\alpha=4$) in
      `MDCT-1024`, eliminated the left-channel selection bias (`el >= er`),
      evaluated the opposite channel on asymmetric stereo blocks, and replaced
      center-slicing with energy-guided continuous subwindow selection
      (`_select_continuous_subwindow`).
    - Centered the 512-tap Kaiser PQMF prototype at tap `256.0` in
      `_get_pqmf_fast` and disambiguated 18-sample single-granule `PQMF-576 (MP3)`
      periodicity (`dft_m[2]`) from 12-sample subblock `PQMF-32 (Musepack)`
      periodicity (`dft_m[3]`), while enabling `PQMF-32` on 8-subband sets with
      `ceiling_hz >= 13.5 kHz`.
    - Replaced whole-buffer rectangular FFT resampling at 44.1 kHz in `CELT-960`
      with a Kaiser-windowed polyphase resampler (`scipy.signal.resample_poly(160, 147)`).
    - Restricted `_detect_sbr_qmf_replication` to single continuous blocks
      (never concatenating non-adjacent blocks), subtracted the per-frame
      instantaneous common mode before column normalization to immunize against
      sidechain/trance-gated harmonic synth chords, and vectorized the `dk`
      shift sweep.
    - Introduced `_robust_z_peak(values, min_scale)` combining `1.4826 * MAD`,
      `0.5 * IQR / 1.349` and a family-specific scale floor (`1e-3`, `0.25`,
      `1e-2`) so `MAD == 0` never inflates Z-scores.
  - **Soft heuristic calibration, typed score ledger & album coherence
    (`_motor_veredicto.py`, `_motor_espectral.py`, `_motor_bits.py`)**:
    - Replaced `nonlocal` score mutation in `calculate_score` with typed
      `EvidenceTier`, `EvidenceFamily`, `VerdictCap` and `_ScoreLedger` state
      transitions. An isolated soft-blocking heuristic (`corroborated == False`)
      caps the verdict at `"SUSPICIOUS"` (`score >= 0.50`), while condemning a
      track as `"PROBABLE UPSCALE"` requires multi-family corroboration or a
      hard structural proof.
    - Moved `sospecha_excitador_armonico` to `EvidenceFamily.SPECTRAL_ENVELOPE`,
      required lateral HF cut-off evidence (`delta_cutoff >= 900 Hz` or
      `side_ceiling_hz < 17.5 kHz`) in the static `collapse > 16.5 dB`
      Joint-Stereo branch, and required `max(drp_med, mean(drp)) >= 24.0 dB` on
      the `30 dB` spread branch of `modulacion_psicoacustica_20k`.
    - Lowered the global 16-bit boundary micro-dither bin count gate from `3`
      to `2` occupied modulo-256 LSB8 bins (`r_glob["cajones"] >= 2`) so 4–6 s
      `PCM_32` 16-in-32 dithered fakes trigger `es_16bit_dither_en_24`, and
      surfaced DoP 1.0 markers (`0x05`/`0xFA`) in `forensic_evidence` as an
      informational note.
    - Expanded `apply_album_coherence` to allow benign mastering notes
      (`mastering brickwall limiter`, `studio anti-aliasing`,
      `analogue/dsd master`, `dsd/sacd noise-shaping`), build the 80 % album
      quorum from `"GENUINE LOSSLESS"` plus clean `"PROBABLY LOSSLESS"` tracks
      (`score >= 0.70` with at least one `"GENUINE LOSSLESS"` or `score >= 0.75`
      anchor), and scale the rescuable candidate limit to `max(2, N // 6)`.
  - **Partial PNG cache hydration, LPT pool scheduling & CLI/GUI state guards**:
    - Added `CacheLookupStatus.METRICS_HIT_NEEDS_PNG` (`_motor_cache.py`,
      `motor_flac.py`) so requesting `--png`/`--pdf` on a track with cached
      metrics renders only the missing spectrogram without recomputing MD5,
      bit lattices or lapped filterbanks.
    - Enforced `_BlockAnalysis.result()` idempotency on EOF clipping runs,
      32-bit unsigned two's-complement De Bruijn bit-depth algebra without
      NumPy 2.x overflow warnings, single DCT-IV evaluation per `MDCT-1024`
      window, native `complex64` `scipy.fft.rfft` STFTs, LPT (`os.path.getsize`)
      process pool scheduling, PID-isolated `.tmp` cache writes, asynchronous
      `ffmpeg` `stderr` draining, direct `--path` CLI dispatch in `main.py`, and
      explicit `RUN_STATE_TRANSITIONS` / logical inspector selection in `gui.py`.

## [2.9.1] - 2026-11-11

### Fixed

- Raised `ENGINE_VERSION` to `"13.1"` across `_motor_bits.py`,
  `_motor_espectral.py`, `_motor_veredicto.py` and `motor_flac.py`:
  - **24-bit audio inside 32-bit FLAC container (`ForensicBitsAccumulator`)**:
    computes `min_zeros_16 = max(8, self.bits - 16)` (`16` trailing zeros for
    32-bit containers, `8` for 24-bit containers) and scales `effective` bit
    resolution from `self.bits` so genuine 24-bit recordings stored in 32-bit
    FLAC containers (`8` trailing zero bits) are recognized as 24-bit active
    lossless instead of being misflagged as 16-bit zero-padded containers.
  - **Soft heuristic calibration (`modulacion_psicoacustica_20k`,
    `_ms_dynamic_collapse`, `es_estacionario`) & uncorroborated soft blocking**:
    tightens upper-band 20 kHz modulation (`drp_iqr >= 13.5 dB`,
    `top_iqr >= 6.5 dB`, `drp_med >= 36.0 dB` with `grad >= 20 dB/kHz` or
    `drp_med >= 42 dB`), requires static HF Side collapse alongside dynamic M/S
    swings before triggering `sospecha_joint_stereo`, widens `es_estacionario`
    to cover rhythmic electronic tracks with sustained harmonic synth pads, and
    only lets soft heuristics (`temporal_modulation`, `stereo_collapse`) cap the
    verdict at `SUSPICIOUS` when corroborated by another independent family or
    when `score < 0.70`.
  - **Full-track `--mode full` active STFT budget (`_needed_active_blocks`)**:
    caps `--mode full` at `SPECTRO_SECONDS + 15` (`60 s` of the highest-energy
    active blocks selected across 100 % of the track timeline while MD5,
    24/32-bit lattice, clipping and DR audit 100 % of all samples), avoiding
    unnecessary STFT CPU overhead on long tracks.

## [2.9.0] - 2026-11-11

### Added

- Raised `ENGINE_VERSION` to `"13.0"` with **Phase 13 Forensic Precision &
  Architecture Hardening** across `_motor_bits.py`, `_motor_espectral.py`,
  `_motor_veredicto.py`, `motor_flac.py` and `tests/benchmark_validacion.py`:
  - **Multi-family corroboration gate (`familias_evidencia_lossy` &
    `corroboracion_multifamilia`)**: prevents false-positive condemnation from
    any single isolated soft spectral heuristic (`islas_mdct_sfb21`,
    `modulacion_psicoacustica_20k`, `sospecha_joint_stereo`, `iqr_corte_hz`,
    `ratio_huecos_mdct`). Condemning a file as `"PROBABLE UPSCALE"` now requires
    either `>= 2` independent evidence families or a deterministic structural
    proof (`filterbank_lattice`, `spectral_cutoff` or `bit_depth_container`);
    a single uncorroborated soft heuristic is capped at `"SUSPICIOUS"`.
  - **Spectral stationarity guard (`es_estacionario`)**: detects sustained
    electronic synthesizer drones and harmonic pads (`std(env_4_11) < 1.8 dB`
    coupled with a high-frequency tonal crest `P95 - P50 >= 12.0 dB` in
    `13.5–19.5 kHz`) and suppresses false subband-hole, island, modulation and
    inter-harmonic valley cut-off triggers between discrete overtones.
  - **MPEG-4 AAC Kaiser-Bessel Derived (`KBD`, $\alpha = 4$) window
    (`_get_kbd_2048`) + multi-channel (`L`/`R`/`Mid`) & 2nd-block lapped
    transform selection**: evaluates `MDCT-1024` with both the Vorbis/Sine
    window and the ISO/IEC 14496-3 AAC `KBD` ($\alpha = 4$) window, and selects
    the higher-transient stereo channel (`L` vs `R`), `Mid`, and the second most
    active block so asymmetric stereo AAC transcodes cannot evade lattice
    inversion.
  - **Active `--mode` (`center` | `full` | `seconds`) and `--seconds N`
    spectral windowing + native 32-bit integer FLAC (`PCM_32`) streaming
    audit**: wires `mode` and `seconds` into `_needed_active_blocks`,
    `_SpectralAccumulator` and `_BlockAnalysis`, and extends `ForensicBitsAccumulator`,
    `analyze_bit_depth` and `motor_flac._iter_blocks_s32_flac` to stream and
    audit 32-bit integer FLAC (`PCM_32`) containers in bounded memory.
  - **260-track validation benchmark (`tests/benchmark_validacion.py`,
    `VALIDATION.md`)**: expands the benchmark to `n = 260` (`110` authentic
    across 11 families + `150` fakes across 21 families) and adds 3 Phase 13
    unit tests (`test_32` to `test_34`) in `tests/test_forense_riguroso.py`
    (suite is now 338 tests).

## [2.8.0] - 2026-11-11

### Added

- Raised `ENGINE_VERSION` to `"12.0"` with **Phase 12 Forensic Closure &
  240-Track Real-Encoder Benchmark** across `_motor_espectral.py`,
  `_motor_veredicto.py` and `tests/benchmark_validacion.py`:
  - **Seamless HE-AAC v1/v2 QMF SBR detector (`_detect_sbr_qmf_replication`,
    `sbr_qmf_detectado`, `sbr_qmf_correlacion`, `sbr_qmf_z`)**: subtracts the
    local ~1.1 kHz spectral envelope per STFT frame to factor out broadband
    percussive transients and SBR coarse envelope adjusters, then sweeps
    additive QMF subband translation shifts (`3.5–9.5 kHz`) across `11.5–18.5
    kHz`. Catches boundary-matched SBR transcodes (`0 dB` notch) at both CD
    (`44.1/48 kHz`) and upsampled Hi-Res (`88.2/96/192 kHz`) rates while
    sparing dense polyphonic harmonic overtones ($f \mapsto k f_0$).
  - **Musepack SV7/SV8 `PQMF-32` pure subband frame lattice**: extends
    `_detect_lapped_codec_grid` to evaluate spectral-tilt-invariant temporal
    hole periodicity across all 32 polyphase offsets and 36 subband-frame
    phases (covering both 12-subband-sample SV8 sub-blocks and 36-sample SV7
    frames) with zero extra rFFT passes.
  - **Genuine band-limited / vintage / analogue roll-off protection
    (`rolloff_banda_limitada_genuina`) + adaptive passband lattice inversion**:
    spares genuine 1950s–1970s archival tape, vinyl and cassette transfers
    whose musical band ends smoothly below 70 % of Nyquist (`10.0–15.4 kHz`)
    with no codec signature (`PROBABLY LOSSLESS`), while adapting `MDCT-1024`
    and `PQMF-576` to the passband and ATH roll-off tail (`9.5–17.5 kHz`
    ceilings) so those same vintage masters transcoded through MP3, AAC or
    Vorbis are still caught (`PROBABLE UPSCALE`).
  - **240-track reproducible validation benchmark (`tests/benchmark_validacion.py`,
    `VALIDATION.md`)**: expands validation from `n = 40` synthetic tracks to
    `n = 240` (`100` authentic across 10 mastering/archival/vinyl/DSD/Hi-Res
    families + `140` fakes across 20 real `ffmpeg` codec, seamless SBR,
    Musepack `PQMF-32`, vintage-transcode, upscale and 24-bit micro-dither
    families) with per-family breakdown and SHA-256 corpus manifest digest.
  - Added 3 deterministic Phase 12 unit tests (`test_29` to `test_31`) in
    `tests/test_forense_riguroso.py` (suite is now 335 tests).

## [2.7.0] - 2026-11-11

### Added

- Raised `ENGINE_VERSION` to `"11.0"` with **Phase 11 Orthogonal Lapped
  Transform Inversion** (`_detect_lapped_codec_grid` in `_motor_espectral.py`
  and scoring in `_motor_veredicto.py`) to detect full-bandwidth high-bitrate
  lossy transcodes (`Vorbis -q8/-q10` up to 500 kbps, `AAC 320` with
  `--cutoff 22000`, `LAME CBR 320` with `--lowpass -1`, `LAME V0`, and `Opus
  160/256` at 44.1 and 48 kHz) whose power spectra extend to 22.05 kHz without
  a spectral cliff:
  - **`MDCT-1024 (Vorbis/AAC)`**: projects the decoded waveform onto the
    2,048-sample Vorbis-windowed Type-IV DCT across all 128 sample-level phase
    offsets and the 8 block-switching subgrids of 128 samples, measuring the
    robust Z-score ($\sigma$) of upper-band (`12.0–20.5 kHz`) near-zero
    coefficient sparsity where Princen-Bradley TDAC aliasing cancels at the
    true encoder frame phase $\phi_0$.
  - **`PQMF-576 (MP3)`**: applies a single-rFFT batched 32-band ISO/IEC 11172-3
    polyphase quadrature mirror filterbank (subbands `22..29`, `15.1–20.7 kHz`,
    512-tap Kaiser prototype decimated by 32 with odd-subband frequency
    inversion) followed by a vectorised 36-tap 18-point sine MDCT across all
    `576 = 32 x 18` granule phases.
  - **`CELT-960 (Opus)`**: applies inverse CELT post-emphasis filtering
    $y[n] = x[n] - 0.85\,x[n - 1]$ at 48 kHz (resampling a 0.33 s active window
    by `160/147` when `sr == 44100`) and evaluates the 960-sample low-overlap
    IETF RFC 6716 CELT MDCT across all 120 short-block phases, distinguishing
    Opus 20.00 kHz TDAC stopband boundary cancellation (`17.6–19.9 kHz` vs
    `20.05–21.75 kHz`) from static LTI mastering brickwall filters.
  - Added `mdct_lattice_detected`, `mdct_lattice_snr` and `mdct_lattice_family`
    to `esp`, scored confirmed phase-locked lattices (`-0.55`, blocking) in
    `_motor_veredicto.py`, and added 3 deterministic Phase 11 unit tests
    (`test_26` to `test_28`) in `tests/test_forense_riguroso.py` (suite is now
    332 tests).

## [2.6.0] - 2026-11-10

### Added

- Raised `ENGINE_VERSION` to `"10.0"` with the Phase 9/10 forensic detection
  suite across `_motor_bits.py`, `_motor_espectral.py` and `_motor_veredicto.py`:
  - **24-bit LSB8 interior occupancy audit (`lsb8_ocupacion_interior`,
    `es_16bit_dither_en_24`)**: detects 16-bit sources packaged inside 24-bit
    containers with $\pm 1\dots 3\text{ LSB}_{24}$ boundary micro-dither where
    interior modulo-256 bins (`[16..239]`) have $< 5\%$ occupancy.
  - **24.0 kHz DAT/broadcast Nyquist brickwall detector**: extends
    `muro_brickwall_nyquist` in `_diagnose_hires_authenticity` to catch
    `48 kHz -> 96/192 kHz` upscales whose passband exceeds the 22.05 kHz CD
    limit and drops at 24.0 kHz.
  - **Upper-band psychoacoustic modulation detector (`caida_modulacion_20k_db`,
    `brecha_modulacion_20k_db`, `modulacion_psicoacustica_20k`)**: measures
    frame-by-frame log-spectral drop between `16.0–19.5 kHz` and
    `20.2–21.8 kHz`, catching high-bitrate lossy codecs (`LAME V0/320`,
    `AAC-LC 256/320`, `Vorbis Q6/Q9`, `Opus 128->44.1k`, `WMA 192`) while
    sparing static LTI mastering filters.
  - **Dynamic frame-by-frame Mid/Side stereo collapse**: tracks 95th-percentile
    Mid/Side high-frequency excess (`13.5–16.5 kHz` vs `2–8 kHz`) across active
    frames in `PsychoacousticSTFTAccumulator`.
  - **Multi-scale spectral step detector**: adds a medium-window (`n_pr // 14`)
    step pass in `_spectral_metrics` guarded by active passband energy
    (`bef_m > -52.0 dB`) and transition-band gradient (`> 38.0 dB/kHz`).
  - Added 4 deterministic forensic unit tests (`test_22` to `test_25`) in
    `tests/test_forense_riguroso.py` (suite is now 329 tests).
- **Natural numeric track ordering (`natural_sort_key`)**: folder discovery in
  `motor_flac.py` and `verificar_flac.py` sorts numbered filenames in natural
  numeric order (`1, 2, ..., 9, 10, ..., 100, ...`) rather than ASCII order,
  and both the CLI and the GUI `ACTIVITY` console reorder deferred
  album-coherence tracks into sequential album order on batch completion.

### Fixed

- Capped the upper bound of the instantaneous cut-off slice in
  `PsychoacousticSTFTAccumulator.add` at `min(22050.0, sr * 0.49)` so natural
  ultrasonic decay in genuine `24/96` and `24/192` masters does not trigger a
  false `iqr_corte_hz > 550 Hz` jitter penalty.
- Fixed a blank results table in `gui.py` after large batches caused by
  `CTkFrame`'s default 200 px height inflating `table_canvas` `scrollregion`
  before `grid` geometry propagation, and scrolled the table to the top when a
  batch finishes.

## [2.5.0] - 2026-11-09

### Changed

- Vectorised the hot paths in `_motor_bits.py`, `_motor_espectral.py` and
  `motor_flac.py` (31 % faster on 24-bit/96 kHz tracks and 34 % faster with PNG
  rendering, with 100 % identical numerical outputs and verdicts):
  - Shared `<i4` quantisation per 24-bit block between STREAMINFO MD5 and
    `ForensicBitsAccumulator`, and passed C-contiguous buffers directly to
    `md5.update()`.
  - Made `_bitmap_low`, `_bitmap_reb1` and `_bitmap_reb2` slice views into
    `_bitmap_global` for a single scatter write per block, and replaced two
    full-array `np.partition` passes in `_evaluate_bitmap` with a 1,025-bin
    `np.bincount` histogram.
  - Replaced `np.log2` + a $2^{21}$-bin `np.bincount` in `analyze_bit_depth`
    with a 32-bit De Bruijn shift and a 32-bin histogram.
  - Replaced boolean-mask 2D copies in `PsychoacousticSTFTAccumulator.add` with
    contiguous index slices, an IEEE-754 ULP-exact linear threshold on the
    high-frequency band, vectorized MDCT sub-band gap checks and L2-hot STFT
    buffer reuse.
  - Added TrueType font caching, bounded RGBA legend compositing in
    `_draw_legend`, and $O(\log N)$ binary-search text truncation in
    `gui.FlacVerifierWindow._fit`.

### Fixed

- Fixed a track-header mismatch in `verificar_flac.execute_analysis` when a
  track was held back in `retenidas` for album-coherence evaluation and yielded
  at the end of the batch; `generate_pdf_report` also restores original album
  order via `indice_original`.
- Inserted deferred album-coherence rows in `gui.FlacVerifierWindow._add_row`
  at their `indice_original` position instead of appending them at the bottom
  of the table.
- Added an explicit `run_state` lifecycle (`idle`, `running`, `finished`,
  `cancelled`, `error`) in `FlacVerifierWindow` so an `informe` event arriving
  while draining the queue after subprocess exit cannot unlock controls before
  `__fin__`.
- Cancelled pending Tcl `after` callbacks on window teardown in
  `FlacVerifierWindow.destroy`.

## [2.4.0] - 2026-10-31

### Added

- A results surface in the GUI: a verdict hero, a per-track table with the
  verdict, score, bit depth, sample rate, dynamic range and MD5, row selection
  and a track detail inspector.
- The detail inspector shows the spectrogram thumbnail, the full text of every
  detected issue, the evidence (cut-off, LSB usage, clipping and MD5) and the
  actions to open the report or reveal the file.
- Light and dark themes with a live in-place switch; the preference is stored
  in `%APPDATA%\FLAC Verifier\settings.json` and applied on the next start.
- A start-screen screenshot in `README.md`.

### Changed

- Renamed the Python identifiers (functions, classes, constants, variables,
  parameters and attributes) from Spanish to English across the production
  modules and the test methods. The JSON protocol keys (`tipo`, `veredicto`,
  `archivo`, `coherencia_album`, `esp`, `bdi`, ...), the reportlab style names,
  the argparse destinations and the module file names keep their names. No
  threshold, score, verdict, cache schema or behaviour changed.
- Renamed the public version constants to `ENGINE_VERSION` and
  `CACHE_SCHEMA_VERSION`. Their values (`"9.8"` and `"2.3.0"`) and the cache
  schema are unchanged, so existing caches remain valid; external code that
  imports the previous names must update.
- The GUI and the PDF report share the design tokens in `theme.py`; the report
  keeps the same data and page budget with a new visual layer.

### Fixed

- The small text of the PDF report (table labels, headers and footer) now meets
  the 4.5:1 contrast target.
- The PDF explains why a spectrogram is missing and no longer says "No issues
  detected" for a file that could not be analysed.
- The theme switch recolours the window in place, without rebuilding it, and
  preserves the album, selection, scroll, auto-scroll, focus and log.
- The batch start line pluralises files and processes correctly.

## [2.3.0] - 2026-10-24

### Added

- Phase 8 forensic detectors: algebraic 24-bit lattice and 24-bit master
  safeguard (`AcumuladorForenseBits` with unique-level bitmaps and the global
  lattice p10), universal DSD/Scarlet Book/DSD128 profiles, codec `sfb21`
  islands, harmonic-exciter detection, acoustic centroid and low-HF attenuation,
  plus album coherence for the 8D acoustic exemption.
- A fail-closed 24-bit acoustic exemption: only an **active** LSB lattice
  qualifies; `partial`, `indeterminate` and missing LSBs no longer receive it,
  so a 24-bit upscale cannot buy the exemption.
- A signed harmonic-exciter step (an ascending step cannot fire the notch
  detector) and the 0.25 lower bound for `sfb21` islands.

### Changed

- `VERSION_MOTOR` is now `"9.8"`, which invalidates every earlier cache; the
  cache schema is `"2.3.0"`.
- Rule 5 is restored for 24-bit low-ceiling tracks after the acoustic
  exemption, so the 8D exemption cannot bypass the 24-bit format check.
- `PROBABLY LOSSLESS` tracks that the 8D acoustic exemption has already
  justified can now receive the album-coherence note in a homogeneous album
  (the individual cache entry still does not carry it).
- The test suite grew to **266 tests**; the benchmark reports **20/20**
  (sensitivity and specificity 100 %, Wilson 95 % CI 83.9–100 %), and the
  packaged executable passes **11/11** checks in Gate 5.

## [2.2.0] - 2026-10-22

### Added

- `tests/test_forense_riguroso.py`: ten deterministic forensic regression
  cases (analogue Hi-Res, sinc/aliasing upscales, joint-stereo and Opus
  transcodes, 24-bit padding/comb, silence and a long quiet intro).
- `tests/benchmark_validacion.py` and `VALIDATION.md`: reproducible 40-track
  balanced benchmark with TP/TN/FP/FN, sensitivity, specificity and Wilson 95%
  confidence intervals (100% / 100% on the synthetic corpus).
- Vector 1: Mid/Side high-band asymmetry (`caida_side_agudos_db`,
  `delta_corte_ms_hz`, `sospecha_joint_stereo`, `es_dual_mono`), which catches
  joint-stereo lossy encoders that cut the Side channel before Mid.
- Vector 2: `AcumuladorPsicoacusticoSTFT` reports the temporal jitter of the
  per-frame cut-off (`iqr_corte_hz`) and the ratio of MDCT spectral holes
  (`ratio_huecos_mdct`); both add a score penalty when their signature appears.
- Vector 3: `_diagnosticar_autenticidad_hires` classifies Hi-Res morphology:
  CD/DAT brickwall (`muro_brickwall_nyquist`), spectral mirror
  (`espejo_aliasing_detectado`), DSD/SACD noise shaping
  (`es_transferencia_dsd`) and genuine analogue roll-off
  (`rolloff_analogico_genuino`), which rescues the Queen-type master from the
  old CD-limit penalty.
- Vector 4: `AcumuladorForenseBits` audits the native 24-bit samples over the
  whole file: zero padding (`es_padded_16_en_24`) and the quantisation comb of a
  16-bit source scaled into 24 bits (`es_24bit_escalado_en_peine`, Shannon
  entropy and occupied LSB bins).
- Vector 5: the psychoacoustic accumulator detects the libopus fullband cliff at
  20.00 kHz (`sospecha_corte_opus_20k`, `caida_opus_20k_db`); it is scored only
  with corroborating codec evidence because a mastering low-pass can look the
  same in isolation.
- Vector 6: `_clasificar_naturaleza_clipping` separates Gibbs overshoot
  (`clipping_reconstruccion_lossy`) from a mastering limiter
  (`clipping_mastering_limitador`), and `aplicar_coherencia_album` raises 1–2
  acoustic/low-HF tracks to PROBABLY LOSSLESS when at least 80% of the album is
  GENUINE LOSSLESS in the same format.

### Changed

- The spectrogram is rendered with a NumPy 256-level LUT and Pillow
  (`renderizar_espectrograma_rapido`) instead of matplotlib. Matplotlib is no
  longer imported by the engine and is excluded from the PyInstaller spec.
- The spectral analysis no longer measures a fixed window: every block of the
  whole file is scored by its transient/high-frequency energy (RMS above
  -65 dBFS) and the most active ones, about 45-60 s of audio, are transformed.
  A quiet intro no longer lowers the measured ceiling of a genuine track.
- The STFT runs in float32 with `sliding_window_view` and Mid/Side separation,
  without `np.sqrt`, and the spectrogram shows the selected blocks.

### Planned

- Rename the remaining Spanish internal identifiers in the JSON protocol and the
  cache entries (field names such as `tipo`, `veredicto` or `desde_cache`, and
  the module-level constants) once that does not break external consumers.
- A trained classifier for the 320 kbps MP3 stored at 16 bits, which is at
  present a documented physical limit of the spectral analysis.

## [2.1.0] - 2026-10-14

A performance release: the analysis, the report and the interface were optimised
without changing a single verdict (the full result digest is identical on real
albums).

### Changed

- **Engine (streaming path).** The spectral cut-off search is vectorised with
  `np.cumsum` (O(n) instead of the Python window loop), `_pcm_bytes` dumps
  contiguous PCM buffers (`<i1`/`<i2`/`<i4`), the LSB sample is no longer buffered
  for ≤16-bit tracks, `|Z|²` is squared in place and the dynamic range uses
  `np.partition`. On a real 21-track album: **35 % less time** and up to **164 MB
  less peak RAM** with the spectrograms on.
- **Report.** `informe_pdf.py` builds the PDF lazily (`_FlujoPerezoso`), repeats the
  summary header on every page and shapes each spectrogram once.
- **Interface.** The event loop drains the engine queue in bounded batches (no more
  micro-freezes), the `__fin__` race is fixed, blocking dialogs are reserved for
  fatal errors, and the event list, the log and the queue are bounded.
- **Packaging.** The bundle drops `PIL._avif`, `reportlab.graphics`, the non-Agg
  matplotlib backends and the non-Windows `tkinterdnd2` builds: the `_internal`
  folder goes from 168 MB to 154 MB.

### Fixed

- The process-manager cancellation test (`test_gui.py`) was flaky: it raced the
  reader thread and could reap the fake process before `cancel()` ran. It now
  holds the stream open, and a new test covers the reader-thread liveness
  (`hilo_activo`) the window uses so as not to lose the final event.

### Removed

- The stale Vite build shell `Logo/index.html`; and HTML is kept out of GitHub's
  language statistics (`.gitattributes`: `*.html linguist-detectable=false`).

## [2.0.0] - 2026-09-18

The first release with continuous integration, an English code base and a version
number that means the same thing everywhere. The analysis is unchanged from
1.0.0: this version is about the project around it.

### Added

- Continuous integration on GitHub Actions: the 230 tests run on Ubuntu and
  Windows, with Python 3.10 and 3.12. The window tests skip on the Linux runner,
  where there is no display, and a stale run is cancelled when a new commit
  arrives on the same branch.
- Issue templates for bug reports and feature requests, a contact list pointing at
  the verdict model, the known limits and the comparison page, and a pull-request
  template that asks about the four invariants of the project
  (`freeze_support()` first, `VERSION_MOTOR` bump, no Spanish in what is shipped,
  presentation layers stay thin).
- `COMPARISON.md`: how this project and FLAC Detective differ, both described on
  their own terms, with the commands that produce every number in the tables.
- `test_empaquetado.py` now checks that the Windows version resources announce the
  same number as `main.py`, and that the build banner reads it from there instead
  of keeping its own copy.

### Changed

- **The code is English now, not only the interface.** Every comment and every
  docstring in the repository was translated from Spanish, including the
  PyInstaller `.spec`, `version_info.txt`, `requirements.txt` and `.gitignore`, and
  the remaining Spanish string literals in the tests. `test_idioma.py` fails if
  Spanish prose appears in any Python file — not just in the text the user can see.
  Internal identifiers (variable and function names, JSON protocol keys such as
  `tipo` or `veredicto`) keep their names: renaming them would break every consumer
  of the protocol.
- The version is announced from a single place. `build.py` read it from a literal in
  its own banner, which is how the executable, the tag and the release ended up
  saying different numbers.

### Fixed

- The program, its Windows version resources, the release tag and the ZIP archive
  announced different versions (`1.0.0` inside, `2.0.0` outside). Everything says
  **2.0.0** now, and a test keeps it that way.
- A race in `test_gui.TestGestorProceso`: the fake process served a single line, so
  the reader thread could reach the end of the stream, call `wait()` and leave the
  manager reporting "not running" before the test asserted the opposite. It passed
  on three of the four CI jobs and failed on Ubuntu with Python 3.10, where the
  thread won the race. The fake can now hold its stream open until the test
  releases it (`ProcesoFalso(..., bloquear=True)`), which makes both that test and
  the "does not start twice" one deterministic instead of timing-dependent.
- Three user-visible strings that the interface translation had missed:
  `MD5 verified:` in the interactive CLI, `Not found:` in the file-not-found
  alert of the GUI, and the console labels of the executable checker
  (`interface`, `engine`, `FAILED`, `RESULT:`).
- The `--seg` flag that the GUI still sent to the engine after the command-line
  flags were renamed to English, and the protocol status codes
  (`match`/`mismatch`, `far_cutoff`/`near_nyquist_cutoff`, `empty`/`partial`/
  `active`) that the CLI still compared against their old Spanish values.

## [1.0.0] - 2026-09-16

First published version: a FLAC authenticity verifier that combines integrity
checks with spectral analysis and refuses to guess when the evidence is not
conclusive.

### Added

- **Real STREAMINFO MD5 verification.** The MD5 stored in the FLAC metadata is
  recomputed over the decoded audio and compared bit by bit. It is the only
  objective, total check of the format, and it works at 8, 16 and 24 bits. A
  mismatch is a hard integrity error: the file gets no verdict at all.
- **Spectrogram and per-album PDF report.** `flac_verifier_report.pdf` is written
  in the analysed folder with a cover and an executive summary by colour, one
  record per song (verdict with score, technical table, plain-language list of
  problems and the embedded spectrogram) and a final overall table. Each record
  is measured before it is written so that it always fits on its page, and no PDF
  failure can abort the batch.
- **Graphical interface** (`gui.py`, CustomTkinter): two-column window, folder
  drag-and-drop when `tkinterdnd2` is installed, per-file progress, colour-coded
  log, a batch summary card and a button that opens the generated PDF.
- **NDJSON protocol** for the engine, with one JSON line per event
  (`inicio`, `resultado`, `informe`, `aviso`, `fin`, `error`), strict JSON output
  with no `NaN` or `Infinity`, and `stderr` left free for diagnostics.
- **Per-file cache**, keyed by file identity (size, modification time and the
  STREAMINFO MD5), analysis parameters (`VERSION_MOTOR`, spectral mode, seconds)
  and the PNG render fingerprint.
- **Windows packaging:** PyInstaller `onedir` build with two executables
  (`FLAC_Verifier.exe` windowed and `flac_motor.exe` with a console), driven by
  `build.py` and checked by `comprobar_ejecutable.py`.

### Changed

- **Architecture split.** All the analysis logic lives in `motor_flac.py`;
  `verificar_flac.py`, `gui.py` and `informe_pdf.py` are presentation layers that
  must not reimplement it, and tests enforce that. `main.py` became the single
  entry point: a thin flag dispatcher towards the GUI, the CLI, the engine or the
  internal `--motor-cli` mode used by the windowed executable.
- **Coherent verdicts.** The verdict is now positive evidence minus confirmed
  defects, with a fixed threshold scale (`GENUINE LOSSLESS` ≥ 0.80,
  `PROBABLY LOSSLESS` ≥ 0.60, `SUSPICIOUS` ≥ 0.40, otherwise `PROBABLE UPSCALE`).
  Any blocking defect caps the verdict, so a file with a transcoding signature can
  never come out as genuine, and an inconclusive file is reported as
  `indeterminate` instead of being accused.
- **Honest bit-depth reporting.** The low-bit test reports the effective
  resolution actually in use (`empty`, `partial`, `active`, `indeterminate`),
  distinguishes a 16-bit payload inside a 24-bit container, and can only
  disprove — never confirm — provenance. The bit-depth penalty never upgrades a
  verdict on its own.
- **Nyquist-distance cut-off rule.** A spectral step only counts as an accusation
  when it sits below 88 % of Nyquist; a cut-off glued to Nyquist (the anti-alias
  filter of a legitimate CD master) is reported as inconclusive rather than
  penalised. `corte_artificial` now means "confirmed accusation".
- **Hi-res correction above 48 kHz.** The proportional-to-Nyquist rule is replaced
  by the CD limit (22.05 kHz) as the reference, because 70 % of 48 kHz is
  33.6 kHz, a frequency where real acoustic music has no energy. A 96/24 master
  that rolls off at 30 kHz is no longer flagged as a destroyed band, while a
  CD-to-96-kHz upscale is still detected.
- **Robustness and validation hardening.** No broken file can raise an exception
  or abort a batch: invalid signatures, corrupt or truncated STREAMINFO, failed
  decodes, digital silence and MD5 mismatches all produce their own rejected
  record with a reason and no invented verdict. Empty-band guards prevent the
  `NaN` that used to produce invalid JSON at 32 kHz, and redirections to a file
  (never a pipe) keep the child processes of the parallel path from hanging.
- **Performance.** A single streaming pass replaced the array-based path:
  measured on 10 minutes of audio the peak memory drops from 1818 MB to 151 MB at
  16/44.1 and from 6142 MB to 296 MB at 24/96, with the same verdicts, the same
  score and the same problems. The changes behind it are the clipped vectorised
  run detector (423 MB → 4 MB), the block-wise spectrum (45 s STFT pieces,
  ×7.9 less memory), the `imshow` spectrogram renderer instead of
  `pcolormesh(shading="gouraud")` (339.7 s → 75.1 s on a 17-track album), the
  process pool (75.1 s → 26.3 s) and the per-track cache (26.3 s → 2.7 s).
- **Documentation** (`README.md`) rewritten in English with the measured numbers,
  the JSON protocol contract, the verdict model, the known limits and the
  antivirus false-positive guidance.
- **Internationalisation.** The user interface, the command-line flags, the JSON
  protocol values, the PDF report and all the documentation are now in English,
  because the project is published for an international audiophile community.
  The CLI flags became `--path`, `--mode`, `--seconds`, `--png`, `--pdf`,
  `--workers` and `--no-cache`; the spectral modes became `center` (default),
  `full` and `seconds`; the verdict labels became `GENUINE LOSSLESS`,
  `PROBABLY LOSSLESS`, `SUSPICIOUS`, `PROBABLE UPSCALE` and `indeterminate`; the
  report is `flac_verifier_report.pdf` and the spectrogram folder is
  `_spectrograms`. `build.py` now takes `--no-clean`, and
  `comprobar_ejecutable.py` takes `--folder`, `--album` and `--quick`. Code
  comments and docstrings are still in Spanish: a known pending task.

### Fixed

- A NaN could reach the JSON protocol for sample rates where the high band does
  not exist (32 kHz, Nyquist 16 kHz); non-finite floats are now emitted as `null`.
- A spectral ceiling measured in proportion to Nyquist wrongly flagged legitimate
  hi-res masters; the hi-res rule now uses the CD limit as reference.
- The spectrogram title and image could be split across pages when a song had a
  long list of problems; they are now kept together and the image is fitted to the
  remaining space.
- The packaged windowed executable needed the `--motor-cli` flag to deliver the
  NDJSON protocol at all, because a `--noconsole` build leaves
  `sys.stdout = None`; the engine is now also shipped as `flac_motor.exe`, with a
  real console, and the GUI always passes the flag.
- `multiprocessing.freeze_support()` is pinned as the first statement of
  `main.py`; without it every parallel worker relaunched the whole application
  (eight windows in a loop in the windowed executable).

### Security

- The build disables UPX and adds version resources and an icon to both
  executables, to reduce antivirus false positives. No UPX compression, no
  signature: the README documents how to add an exclusion and warns that code
  signing is the real solution for serious distribution.
