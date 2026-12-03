# Security Policy

## Supported Versions

Security fixes and forensic false-positive/false-negative patches are provided for the current release series only:

| Version | Supported | Notes |
| --- | --- | --- |
| `4.0.x` | Yes | Active pure-Rust / Tauri v2 / WASM SIMD128 release series (current: `4.0.2`) |
| `3.0.x` | Archived | Frozen Python codebase preserved on branch `v3-python-legacy`; upgrade to `4.0.x` |
| `< 3.0` | No | Unsupported; upgrade to the latest `4.0.x` release |

## Scope & Threat Model

FLAC VERIFIER runs 100% offline for all audio analysis and processes untrusted local audio files (`.flac` containers, Vorbis/PICTURE metadata blocks, embedded/sidecar cover art, and filenames) inside user-selected folders:

- **Parser & codec inputs (`flac-verifier-core`)**: Crafted `.flac` headers, malformed RFC 9639 8/16/24/32-bit frames (bounded by `MAX_FLAC_FRAME_BYTES = 16 MiB` against memory exhaustion), extreme sample rates or channel layouts, and embedded/sidecar cover artwork (`covers.rs` enforces dimension/pixel limits and safe RGB JPEG re-encoding). Zero external C/DSP decoding libraries or `ffmpeg` subprocesses are invoked.
- **Filesystem outputs (`flac-verifier-desktop`)**: SQLite WAL library index (`library.db`), cached `320x320` `.jpg` album covers (with backwards-compatible read support for v3 `.webp` covers), compressed spectrogram previews (`*.specz`), and `settings.json` inside `%APPDATA%\FLAC Verifier` on Windows (`~/Library/Application Support/FLAC Verifier` on macOS, `$XDG_DATA_HOME/flac-verifier` on Linux — or `./data/` when `portable.flag` is present), plus isolated per-track caches under `cache_rs` (`FLAC_VERIFIER_CACHE_DIR` override) and optional per-album pure-Rust PDF reports.
- **Desktop IPC & OS shell integration (`crates/flac-verifier-desktop`)**: Tauri v2 enforces a strict Content Security Policy (`default-src 'self'`, `object-src 'none'`, `base-uri 'none'`) and custom-protocol scoping (`fvcover://`). IPC commands that open or reveal files/URLs validate paths against registered library roots, generated report paths, and UNC allowlists; external browser links are restricted by `validate_release_page_url` (official GitHub Releases pages) and `validate_verdict_issue_url` (official GitHub verdict-report Issue Form under `https://github.com/FraysKosher/flac-verifier/issues/new`, short-circuited completely when `offline_mode = true`). Diagnostic JSON exports strip all drive letters, user home paths, parent folders, UNC shares, and audio bytes before leaving the app.
- **Optional Windows auto-updater (`updater.rs`)**: Background update checks are disabled completely when **Offline mode** (`offline_mode = true`) is enabled on all platforms, and automatic installation is Windows-only (macOS and Linux direct users to GitHub Releases without making network requests). On Windows, `updater.rs` uses native **WinHTTP** (Schannel/CryptoAPI) with full OS TLS/hostname validation, CRL/OCSP revocation checks, fail-closed `WINHTTP_OPTION_REDIRECT_POLICY_NEVER` with per-hop allowlist validation (`github.com/FraysKosher/flac-verifier`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`, `github-releases.githubusercontent.com`), constant-time streaming **SHA-256** verification against `latest.json`, and a detached PowerShell PID-wait launcher that passes paths/digests exclusively via environment variables (`FV_UPD_PATH`, `FV_UPD_SHA`) and deletes tampered files on mismatch.
- **Browser WebAssembly (`web/`)**: Runs 100% locally inside Web Workers using `flac_verifier_wasm.wasm` with zero uploads and zero third-party CDNs.

Out of scope: vulnerabilities requiring prior local code execution by the user, or third-party upstream media/PDF viewers used solely to open generated outputs.

## Reporting a Vulnerability or Private Issue

Do **not** open a public GitHub issue for security vulnerabilities.

1. Use **GitHub Private Vulnerability Reporting** under the **Security** tab (`Security -> Report a vulnerability`) in [`FraysKosher/flac-verifier`](https://github.com/FraysKosher/flac-verifier/security/advisories/new), or email **`flac-verifier@pm.me`** directly for private security or forensic verdict reports.
2. Include the affected version (`flac-verifier-rs --version` or Desktop Settings version), operating system, reproduction steps, and a sanitized Diagnostic JSON payload or minimal synthetic proof-of-concept file if applicable.

### Disclosure Timeline

- **Acknowledgment**: within **72 hours** of receiving a private report.
- **Triage & fix target**: within **14 days** for confirmed vulnerabilities, followed by a coordinated advisory and release with updated `SHA256SUMS.txt`.

## Verifying Release Binaries

Always verify downloaded release assets against the unified `SHA256SUMS.txt` file published on the corresponding GitHub Release before running an executable or installer:

```powershell
# Windows (PowerShell)
Get-FileHash .\FLAC_Verifier_Setup_4.0.2-win64.exe -Algorithm SHA256
Get-FileHash .\FLAC_Verifier_4.0.2-win64-portable.zip -Algorithm SHA256
```

```bash
# macOS / Linux
shasum -a 256 FLAC_Verifier_4.0.2-macos-universal.dmg
sha256sum FLAC_Verifier_4.0.2-x86_64-linux.AppImage FLAC_Verifier_4.0.2-x86_64-linux.deb
```
