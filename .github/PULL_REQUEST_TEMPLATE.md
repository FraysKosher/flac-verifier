<!--
Short and specific beats long. Say what changed, why, and how you checked it.
-->

## What this changes

<!-- One paragraph. Which problem does it solve, and for whom? -->

## Why

<!--
The reason matters more than the diff. If it fixes a wrong verdict, show the file
or the measurement that proves the old behaviour was wrong.
-->

## How it was checked

<!--
Say exactly what you ran. For anything touching the analysis, the useful evidence is
a comparison against the fixtures: verdict, score, issues and MD5, before and after.
-->

- [ ] `cargo test --workspace --release` passes (175 tests on Windows / 174 on Unix)
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` exits 0
- [ ] `RUSTFLAGS="-C target-feature=+simd128 -D warnings" cargo check -p flac-verifier-wasm --target wasm32-unknown-unknown --release` exits 0 (if `crates/` or WASM bindings changed)
- [ ] `npm --prefix web test` passes (43 tests + 1 skipped optional corpus parity) if `web/` or `flac-verifier-wasm` changed
- [ ] The change is covered by a test, or the reason it cannot be is written above
- [ ] Any measurement quoted above was produced on this branch, not recalled

## Checklist of the project's invariants

These four have caused real bugs. Please confirm each one that applies:

- [ ] **Bounded-memory single-pass streaming stays intact.** `crates/flac-verifier-core` decodes frames with `MAX_FLAC_FRAME_BYTES = 16 MiB` guarding frame memory and never materializes a whole PCM track in RAM.
- [ ] **If any forensic calculation, detector, or threshold changed, `ENGINE_VERSION` in `crates/flac-verifier-core/src/lib.rs` was bumped.** The `cache_rs` per-track cache and SQLite `library.db` prompt re-verification using that version; if your change only affects docs or presentation, no bump is needed.
- [ ] **English-only production sources and JSON protocol stability.** `crates/flac-verifier-core/tests/architecture_and_hygiene.rs` passes; public NDJSON keys (`tipo`, `veredicto`, `archivo`, `coherencia_album`, `esp`, `bdi`) are preserved unchanged, and zero U+2014 em dashes appear in new docs or UI copy.
- [ ] **Analysis logic lives strictly in `crates/flac-verifier-core`.** `crates/flac-verifier-desktop/ui_v3/`, `web/`, and the desktop/CLI shells format and display without duplicating scoring or thresholds.

## Packaging, only if deliverables are affected

- [ ] `cargo build --release -p flac-verifier-desktop` and `cargo build --release -p flac-verifier-cli` succeed and `flac-verifier-rs --version` prints the expected version
- [ ] `bash web/tools/assemble.sh` assembles `web/_site/` cleanly (including `web/_site/guides/`) when `web/` is modified

## Anything else

<!--
Trade-offs you accepted, an alternative you rejected, a limit the reviewer should
know about. If this makes a documented behaviour worse, say so here explicitly.
-->
