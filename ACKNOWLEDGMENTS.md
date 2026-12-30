# Community & Acknowledgments

<p align="center">
  <img src="docs/screenshots/community_banner.png" alt="FLAC Verifier Community and Acknowledgments - Magma Spectrogram Banner" width="900">
</p>

**FLAC VERIFIER** exists and keeps improving because of real collectors, audiophiles, packagers, and developers who take time out of their day to stress-test tricky files, report edge cases with real diagnostics, package the app for new platforms, and share thoughtful UX feedback.

Every single name below directly shaped a cleaner, more accurate, or more usable release. Thank you for helping build an honest, open-source tool for everyone.

---

## Contributors & Community Credits

| Contributor | Contribution | Impact |
|---|---|---|
| [`u/dtallee`](https://www.reddit.com/user/dtallee/) (Reddit) | Real-world forensic stress testing (hybrid WavPack, 24/96 Hi-Res releases) and UX feedback | Refined the 22.05 kHz Hi-Res boundary and upsample wording (`v3.0.0`), made Quick Drop the default startup view, and added post-scan PDF export (`v3.0.1`) |
| [`@melo-foundation`](https://github.com/melo-foundation) (GitHub) | 32-bit WebAssembly `reduceat` compatibility report ([#18](https://github.com/FraysKosher/flac-verifier/issues/18)) | Fixed 32-bit WASM index casting in `v3.0.2` |
| [`u/Thomas_the_chemist`](https://www.reddit.com/user/Thomas_the_chemist/) & [`u/cizzop`](https://www.reddit.com/user/cizzop/) (Reddit) | Exact panic stack traces on full-library scans | Uncovered and fixed the UTF-8 byte-boundary slicing panic on Unicode paths in `v4.0.2` |
| [`@Barough`](https://github.com/Barough) (GitHub) | Report privacy ([#24](https://github.com/FraysKosher/flac-verifier/issues/24)) and Quick Drop history management ([#28](https://github.com/FraysKosher/flac-verifier/issues/28)) requests | Added privacy-first Drive Path and Folder Name toggles (`v4.1.0`) and per-item remove + `Clear all` controls for Quick Drop's Recently Checked list (`v4.1.2`) |
| [`@svs0z`](https://github.com/svs0z) (GitHub) | Flat multi-album folder audit and 5 desktop UX/DB findings ([#25](https://github.com/FraysKosher/flac-verifier/issues/25)) | Added tag-aware `apply_album_coherence`, SQLite schema v2 flat-folder splitting, modal format aggregation, multi-disc sorting/headers, track artist display, full-library `Ctrl+K`, standalone `Rescan`, and AccurateRip wording in `v4.1.0` |
| [`@EndzE`](https://github.com/EndzE) (GitHub) | Real-world CD rip + Deezer FLAC edge-case report on *Daughter - The Wild Youth EP* ([#26](https://github.com/FraysKosher/flac-verifier/issues/26)) | Added multi-block persistence and sub-ceiling acoustic studio-effect guards for `spectral_folding_bwe` in Engine `17.4` (`v4.1.0`) |
| [`@weiss-d`](https://github.com/weiss-d) (GitHub) | Arch Linux AUR package [`flac-verifier-bin`](https://aur.archlinux.org/packages/flac-verifier-bin) ([#29](https://github.com/FraysKosher/flac-verifier/pull/29)), legacy ID3/corrupt-stream diagnostics ([#32](https://github.com/FraysKosher/flac-verifier/issues/32)), and bulk track review UX design ([#33](https://github.com/FraysKosher/flac-verifier/issues/33)) | Enabled 1-command Arch Linux installation (`yay -S flac-verifier-bin`, `v4.2.0`), drove legacy ID3v2/ID3v1 skipping + automatic RFC 9639 fallback + clear corruption/truncation diagnostics, and inspired multi-track bulk review selection, right-click actions, and scroll preservation (`v4.2.2`) |
| [`u/blinker57`](https://www.reddit.com/user/blinker57/) (Reddit) | Real-world library replacement workflow (`Rescan` stale album UX), `Prob. Lossless` verdict-clarity feedback, and 2,380-album / 27,477-track large-library triage feedback | Drove root-scoped missing-album reconciliation on `Rescan` (SQLite schema `v3`, offline SMB/NAS guard, `Missing` badges, 1-click `Prune missing albums`) and explicit **Pass** labeling for `PROBABLY LOSSLESS` (`v4.3.0`), plus Albums scroll preservation + last-opened highlight, high-contrast dark/light scrollbars, and per-album issue percentage display and sorting (`v4.3.1`) |
| [`u/Thomas_the_chemist`](https://www.reddit.com/user/Thomas_the_chemist/) (Reddit) | Real-world `truncated FLAC stream` diagnostic comparison against tolerant players and Spek (following earlier `v4.0.2` crash traces) | Added contextual `EN` / `ES` early-EOF guidance and `flac -t` / foobar2000 verification tips in Desktop and Web Track Inspectors (`v4.3.0`) |
| [`u/NicholasLabbri`](https://www.reddit.com/user/NicholasLabbri/) (Reddit) | Cross-tool comparison against cutoff-only web analyzers and multi-axis verdict clarity feedback | Added concise *Forensic Evidence* micro-help explaining multi-signal verification (MD5, bit-depth, spectral, and codec lattices) across Desktop and Web (`v4.3.0`) |
| [`u/PvXig`](https://www.reddit.com/user/PvXig/) (Reddit) | Debian 13 blank/black window report on Linux WebKitGTK 2.42+ and exact `WEBKIT_DISABLE_DMABUF_RENDERER=1` workaround | Drove defaulting `WEBKIT_DISABLE_DMABUF_RENDERER=1` at Linux desktop startup while preserving explicit user overrides (`v4.3.2`) |
| `@rccarguy` (Community forum) | Active library scan scroll-to-top jump report in Desktop Studio | Drove live-scan scroll preservation across Albums Grid/List, All Tracks, Needs Review, Album Detail, and Quick Drop during background indexing (`v4.4.0`) |
| `@simbun` (WiiM community forum) | Mid-stream bit-flip CRC corruption test, FLAC ID3 wrapper workflow feedback, and sanitized AccurateRip vintage/pre-emphasis diagnostics | Drove expanding `Corrupt MD5` to `Corrupt / Decode Errors`, adding the dedicated `ID3 Wrapper (FLAC)` container-hygiene view (`v4.4.1`), and building real-world regression fixtures for `Engine 18.1` calibration |
| `@dtc` (WiiM community forum) | Dynamic Range methodology feedback comparing EBU R128, TT-DR, and Crest Factor | Drove explicit `DR (peak/RMS)` windowed mono crest factor labeling and tooltips across Desktop Studio, Web App, and PDF reports (`v4.4.1`) |

---

## Want to Help?

You do not need to write Rust to leave a real mark on FLAC VERIFIER. Packaging for your OS, sharing sanitized verdict reports on tricky real-world masters, suggesting workflow improvements, or opening a pull request all count. See [`CONTRIBUTING.md`](CONTRIBUTING.md) and GitHub's [Contributors graph](https://github.com/FraysKosher/flac-verifier/graphs/contributors) to get involved.
