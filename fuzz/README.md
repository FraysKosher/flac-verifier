# FLAC VERIFIER Fuzzing Harness (`cargo-fuzz`)

Isolated `libFuzzer` harness for `flac-verifier-core`.

## Workspace Isolation

- Root `Cargo.toml` sets `exclude = ["fuzz"]` so normal workspace `cargo test`,
  `cargo clippy`, and `wasm32` builds never pull in `libfuzzer-sys`.
- `fuzz/Cargo.toml` defines its own standalone `[workspace]` and lockfile
  (`fuzz/Cargo.lock`).
- `.gitignore` excludes `/fuzz/target/` so fuzz artifacts stay out of git and
  separate from the root `target/` directory.

## Targets and Coverage Boundaries

- `fuzz_flac_io`:
  - Separates control bits from `fLaC` / `ID3` payloads (preserving valid FLAC
    and ID3v2 headers intact).
  - Enforces bounded input size (`MAX_FUZZ_FLAC_BYTES = 2 MiB`) and decoded
    sample work budget (`MAX_FUZZ_DECODED_SAMPLES = 524,288`) via `AtomicBool`
    cancellation inside `stream_flac_planar_cancellable`.
  - Separates header/signature robustness (`verify_signature_reader`,
    `parse_flac_header_reader`), bounded planar streaming, and full analysis
    (`analyze_flac_bytes` gated by header bounds and pre-flight bounded
    streaming to prevent constant-subframe decompression bombs).
- `fuzz_bits`:
  - Robustness coverage across arbitrary channel counts (`0..=16`), arbitrary
    bit depths, arbitrary sample rates, and `NaN`/`Inf` inputs in
    `classify_from_clip_stats`.
  - Differential oracle on valid aligned inputs (`channels >= 1`,
    `sample_rate >= 8000`, `bits` in `{8, 16, 20, 24, 32}`, `n_frames > 0`)
    using `FRAMES_BY_BLOCK`-aligned chunks between interleaved and planar
    accumulators (`DrAccumulator`, `ForensicBitsAccumulator`,
    `StreamingBitDepthAccumulator`, `ClippingAccumulator`, and
    `classify_from_clip_stats` with identical flags).
- `fuzz_hires`:
  - Robustness coverage on arbitrary/unsorted/mismatched/non-finite inputs for
    `assess_hires_authenticity` and `analyze_quiet_24bit_floor`.
  - Valid bounded finite contract checks asserting finiteness of
    `nyquist_gradient_db_khz`, `ultrasonic_jump_db`, and
    `mirror_correlation_22k`, `[-1, 1]` correlation bounds, `sr < 88200 =>
    HiresMorphology::NotApplicable`, and finite numeric fields in
    `analyze_quiet_24bit_floor`.
- `fuzz_fft`:
  - Robustness coverage over arbitrary `f32` and `Complex32` bit patterns
    (including `NaN`, `Inf`, and subnormals) for `RealFftPlan`, `Dct4Plan`,
    and `Dct4Plan::mdct_sliding_batch8`.
  - Valid bounded finite (`|x| <= 1e3`) numerical invariants: RFFT forward +
    inverse reconstruction, RFFT Parseval identity with `1/N` normalization,
    orthogonal DCT-IV involution and Parseval identity, and 8-lane MDCT
    `mdct_sliding_batch8` vs scalar TDAC + `Dct4Plan::process` parity.
- `fuzz_diagnostic_pdf`:
  - Pure in-memory helpers only (zero disk I/O): `diagnostic::*` sanitization
    and URL builders, `report_png::{build_magma_lut, render_spectrogram_rgb,
    encode_png_rgb}`, and `report_pdf::{format_export_path,
    format_pdf_target_labels, report_path}`.
  - Boundary note: full disk PDF 1.4 file serialization (`generate_pdf_report*`,
    `xref` offsets, `/FlateDecode` streams) is covered outside `cargo-fuzz` by
    `report_pdf.rs` unit tests and
    `crates/flac-verifier-core/tests/reports_png_pdf.rs`.

## Verification Tiers

1. **Source inspection**: verify workspace isolation, English-only prose, zero
   U+2014 (em dash), and absence of disk writes in `fuzz_diagnostic_pdf.rs`.
2. **Isolated build check** (standard toolchain):
   ```bash
   cargo check --manifest-path fuzz/Cargo.toml --all-targets
   ```
   Note: `libfuzzer-sys` compiles C++ `libFuzzer` sources via `cc`, which
   requires a supported host C++ / sanitizer toolchain (Linux, macOS, or WSL2
   with `clang`; on restricted Windows MSVC hosts without `clang` or debug
   record access, `cl.exe` may fail with `D8050`).
3. **Smoke execution and fuzzing campaigns** (`cargo-fuzz` + nightly Rust on
   Linux/macOS/WSL2):
   ```bash
   cargo install cargo-fuzz
   cargo +nightly fuzz run fuzz_flac_io -- -max_total_time=30
   ```
