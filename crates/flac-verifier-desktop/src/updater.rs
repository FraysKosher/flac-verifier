// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Secure one-click auto-updater against official GitHub Releases.
//!
//! Zero external HTTP/TLS crates: uses Windows native WinHTTP (Schannel /
//! CryptoAPI) with full OS certificate + hostname validation (zero ignore
//! flags), manual redirect validation against the strict GitHub Releases
//! allowlist, and streaming pure-Rust SHA-256 verification before accepting
//! any downloaded installer.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
#[cfg(windows)]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use flac_verifier_core::cache::Sha256Hasher;
use flac_verifier_core::flac_io::hex_lower;
use serde_json::{json, Value};

use crate::paths::is_portable_mode;

pub const APP_VERSION: &str = "4.2.3";

/// Inno Setup CLI flags passed during a silent 1-click auto-update.
/// `/AUTORELAUNCH` explicitly opts into relaunching `FLAC_Verifier.exe` after
/// `/VERYSILENT` installation so unattended package managers (such as WinGet)
/// do not spawn the foreground GUI unexpectedly.
pub const INNO_SILENT_UPDATE_ARGS: &[&str] = &[
    "/VERYSILENT",
    "/SUPPRESSMSGBOXES",
    "/NORESTART",
    "/CLOSEAPPLICATIONS",
    "/SP-",
    "/AUTORELAUNCH",
];

/// Windows `CreateProcessW` flags for spawning the hidden `powershell.exe`
/// updater wrapper (`CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW`).
///
/// `DETACHED_PROCESS` (`0x0000_0008`) must NEVER be combined here: it conflicts
/// with `CREATE_NO_WINDOW` and denies Windows PowerShell 5.1's `ConsoleHost` a
/// console, causing `powershell.exe` to exit silently with status `0` before
/// executing `-Command`.
#[cfg(windows)]
pub const POWERSHELL_LAUNCHER_CREATION_FLAGS: u32 = 0x0000_0200 | 0x0800_0000;
pub const REPO_PATH_PREFIX: &str = "/FraysKosher/flac-verifier/";
pub const RELEASES_BASE_URL: &str = "https://github.com/FraysKosher/flac-verifier/releases";
pub const LATEST_JSON_URL: &str =
    "https://github.com/FraysKosher/flac-verifier/releases/latest/download/latest.json";
pub const API_LATEST_RELEASE_PATH: &str = "/repos/FraysKosher/flac-verifier/releases/latest";
pub const GITHUB_API_LATEST_URL: &str =
    "https://api.github.com/repos/FraysKosher/flac-verifier/releases/latest";
pub const SHA256SUMS_FILENAME: &str = "SHA256SUMS.txt";

/// Canonical Windows per-user Inno Setup installer filename shared by
/// `installer/flac_verifier.iss`, `.github/workflows/release.yml`, and `latest.json`.
pub fn windows_installer_filename(version: &str) -> String {
    let clean = version.trim().strip_prefix('v').unwrap_or(version.trim());
    format!("FLAC_Verifier_Setup_{clean}-win64.exe")
}

/// Canonical Windows portable archive filename shared by
/// `.github/workflows/release.yml` and `latest.json`.
pub fn windows_portable_filename(version: &str) -> String {
    let clean = version.trim().strip_prefix('v').unwrap_or(version.trim());
    format!("FLAC_Verifier_{clean}-win64-portable.zip")
}

const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

#[cfg(windows)]
const DEFAULT_TIMEOUT_MS: i32 = 12_000;
const DOWNLOAD_TIMEOUT_MS: i32 = 60_000;
#[cfg(windows)]
const MAX_MANIFEST_BYTES: usize = 128 * 1024;
const MAX_INSTALLER_BYTES: usize = 350 * 1024 * 1024;
const DOWNLOAD_CHUNK_BYTES: usize = 65_536;

// ─── SemVer & strict URL/SHA-256 validation ──────────────────────────────────

/// Parses a strict SemVer string (`v?MAJOR.MINOR.PATCH[-prerelease][+build]`).
/// Final releases sort strictly higher than prereleases (`is_final = 1 > 0`);
/// `+build` metadata is ignored per SemVer 2.0.0.
pub fn parse_semver(version: &str) -> Result<(u64, u64, u64, u8, String), String> {
    let trimmed = version.trim();
    let stripped = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let no_build = stripped.split('+').next().unwrap_or(stripped);
    let (core, pre) = match no_build.split_once('-') {
        Some((c, p)) => (c, p.to_string()),
        None => (no_build, String::new()),
    };
    let mut parts = core.split('.');
    let major: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("Invalid semantic version: {version:?}"))?;
    let minor: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("Invalid semantic version: {version:?}"))?;
    let patch: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("Invalid semantic version: {version:?}"))?;
    if parts.next().is_some() {
        return Err(format!("Invalid semantic version: {version:?}"));
    }
    let is_final = if pre.is_empty() { 1 } else { 0 };
    Ok((major, minor, patch, is_final, pre))
}

/// True iff `candidate` is strictly newer than `current` under SemVer 2.0.0.
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    match (parse_semver(candidate), parse_semver(current)) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    }
}

#[derive(Debug, Clone)]
struct ParsedHttpsUrl {
    host: String,
    #[cfg(any(windows, test))]
    port: u16,
    #[cfg(windows)]
    path_and_query: String,
    path_only: String,
}

fn parse_https_url(url: &str) -> Result<ParsedHttpsUrl, String> {
    let clean = url.trim();
    if clean.is_empty()
        || clean.bytes().any(|b| b < 0x21 || b == 0x7F)
        || clean.contains('#')
        || clean.contains('\\')
    {
        return Err(format!("Malformed release URL: {clean:?}"));
    }
    // Compare as raw bytes before slicing `&str` at byte 8 so non-ASCII URLs
    // with multi-byte UTF-8 characters straddling byte 8 never panic.
    let rest = if clean
        .as_bytes()
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"https://"))
    {
        &clean[8..]
    } else {
        return Err(format!("Only HTTPS release URLs are permitted: {clean:?}"));
    };
    let (authority, path_q) = match rest.find('/') {
        Some(pos) => (&rest[..pos], &rest[pos..]),
        None => (rest, "/"),
    };
    // Reject embedded credentials (`user@host`) or empty authority.
    if authority.contains('@') || authority.is_empty() {
        return Err(format!("Invalid URL authority: {clean:?}"));
    }
    let (host_raw, port) = match authority.rsplit_once(':') {
        Some((h, p_str)) => {
            let p: u16 = p_str
                .parse()
                .map_err(|_| format!("Invalid URL port: {clean:?}"))?;
            (h, p)
        }
        None => (authority, 443),
    };
    if port != 443 {
        return Err(format!("Only standard HTTPS port 443 is permitted: {clean:?}"));
    }
    let path_only = path_q.split('?').next().unwrap_or(path_q).to_string();
    let lower_path = path_only.to_ascii_lowercase();
    if lower_path.contains("/../")
        || lower_path.ends_with("/..")
        || lower_path.contains("%2e")
        || lower_path.contains("%2f")
        || lower_path.contains("%5c")
    {
        return Err(format!("Path traversal sequence rejected in URL: {clean:?}"));
    }
    Ok(ParsedHttpsUrl {
        host: host_raw.to_ascii_lowercase(),
        #[cfg(any(windows, test))]
        port,
        #[cfg(windows)]
        path_and_query: path_q.to_string(),
        path_only,
    })
}

/// Validates that `url` uses strict HTTPS (port 443) on an allowed GitHub Releases host.
pub fn validate_release_url(url: &str) -> Result<String, String> {
    let clean = url.trim();
    let parsed = parse_https_url(clean)?;
    if parsed.host == "api.github.com" {
        if parsed.path_only != API_LATEST_RELEASE_PATH {
            return Err(format!(
                "Unauthorized GitHub API endpoint: {:?}",
                parsed.path_only
            ));
        }
        return Ok(clean.to_string());
    }
    if !ALLOWED_DOWNLOAD_HOSTS.contains(&parsed.host.as_str()) {
        return Err(format!(
            "Unauthorized release download host: {:?}",
            parsed.host
        ));
    }
    if parsed.host == "github.com" && !parsed.path_only.starts_with(REPO_PATH_PREFIX) {
        return Err(format!(
            "GitHub URL outside official repository: {:?}",
            parsed.path_only
        ));
    }
    Ok(clean.to_string())
}

/// Validates that `url` is strictly an official GitHub Releases page safe to open in a browser.
pub fn validate_release_page_url(url: &str) -> Result<String, String> {
    let clean = validate_release_url(url)?;
    let parsed = parse_https_url(&clean)?;
    if parsed.host != "github.com" || !parsed.path_only.starts_with("/FraysKosher/flac-verifier/releases") {
        return Err(format!("Release page URL must point to official GitHub Releases: {clean:?}"));
    }
    Ok(clean)
}

/// Validates and normalizes a 64-character lowercase SHA-256 hex digest.
pub fn validate_sha256_hex(digest: &str) -> Result<String, String> {
    let clean = digest.trim().to_ascii_lowercase();
    if clean.len() != 64 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid SHA-256 digest in release manifest".to_string());
    }
    Ok(clean)
}

fn constant_time_eq_hex(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.as_bytes().iter().zip(b.as_bytes().iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Streams a file in 64 KB blocks and returns its lowercase SHA-256 hex digest.
pub fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("Could not read installer file ({e})"))?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = [0u8; DOWNLOAD_CHUNK_BYTES];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Could not hash installer file ({e})"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

/// Resolves an HTTP `Location` header relative to `base_url` per RFC 3986.
#[cfg(any(windows, test))]
fn resolve_redirect_url(base_url: &str, location: &str) -> Result<String, String> {
    let loc = location.trim();
    if loc.starts_with("https://")
        || loc.starts_with("HTTPS://")
        || loc.starts_with("http://")
        || loc.starts_with("HTTP://")
    {
        return Ok(loc.to_string());
    }
    if loc.starts_with("//") {
        return Ok(format!("https:{loc}"));
    }
    let base = parse_https_url(base_url)?;
    let port_suffix = if base.port == 443 {
        String::new()
    } else {
        format!(":{}", base.port)
    };
    if loc.starts_with('/') {
        Ok(format!("https://{}{port_suffix}{loc}", base.host))
    } else {
        let base_dir = match base.path_only.rfind('/') {
            Some(pos) => &base.path_only[..=pos],
            None => "/",
        };
        Ok(format!("https://{}{port_suffix}{base_dir}{loc}", base.host))
    }
}

// ─── Native Windows WinHTTP strict HTTPS client (zero external crates) ───────

#[derive(Debug)]
enum HttpError {
    #[cfg(any(windows, test))]
    Status(u32),
    #[cfg(any(windows, test))]
    Timeout,
    #[cfg(windows)]
    Tls(String),
    Network(String),
    #[cfg(windows)]
    Validation(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(any(windows, test))]
            HttpError::Status(code) => write!(f, "HTTP status {code}"),
            #[cfg(any(windows, test))]
            HttpError::Timeout => write!(f, "connection timed out"),
            #[cfg(windows)]
            HttpError::Tls(msg) => write!(f, "TLS verification failed: {msg}"),
            HttpError::Network(msg) => write!(f, "network error: {msg}"),
            #[cfg(windows)]
            HttpError::Validation(msg) => write!(f, "{msg}"),
        }
    }
}

#[cfg(windows)]
fn winhttp_strict_get<F>(
    url: &str,
    timeout_ms: i32,
    user_agent: &str,
    max_bytes: usize,
    mut on_chunk: F,
) -> Result<u64, HttpError>
where
    F: FnMut(&[u8], u64) -> Result<(), String>,
{
    use std::ffi::c_void;

    type HInternet = *mut c_void;

    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
    const WINHTTP_OPTION_REDIRECT_POLICY_NEVER: u32 = 0;
    const WINHTTP_OPTION_ENABLE_FEATURE: u32 = 79;
    const WINHTTP_ENABLE_SSL_REVOCATION: u32 = 0x0000_0001;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
    const WINHTTP_QUERY_LOCATION: u32 = 33;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const MAX_LOCATION_BYTES: u32 = 16_384;

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(
            psz_agent_w: *const u16,
            dw_access_type: u32,
            psz_proxy_w: *const u16,
            psz_proxy_bypass_w: *const u16,
            dw_flags: u32,
        ) -> HInternet;
        fn WinHttpSetTimeouts(
            h_internet: HInternet,
            n_resolve_timeout: i32,
            n_connect_timeout: i32,
            n_send_timeout: i32,
            n_receive_timeout: i32,
        ) -> i32;
        fn WinHttpConnect(
            h_session: HInternet,
            pswz_server_name: *const u16,
            n_server_port: u16,
            dw_reserved: u32,
        ) -> HInternet;
        fn WinHttpOpenRequest(
            h_connect: HInternet,
            pwsz_verb: *const u16,
            pwsz_object_name: *const u16,
            pwsz_version: *const u16,
            pwsz_referrer: *const u16,
            ppwsz_accept_types: *const *const u16,
            dw_flags: u32,
        ) -> HInternet;
        fn WinHttpSetOption(
            h_internet: HInternet,
            dw_option: u32,
            lp_buffer: *const c_void,
            dw_buffer_length: u32,
        ) -> i32;
        fn WinHttpSendRequest(
            h_request: HInternet,
            lpsz_headers: *const u16,
            dw_headers_length: u32,
            lp_optional: *const c_void,
            dw_optional_length: u32,
            dw_total_length: u32,
            dw_context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(h_request: HInternet, lp_reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            h_request: HInternet,
            dw_info_level: u32,
            pwsz_name: *const u16,
            lp_buffer: *mut c_void,
            lpdw_buffer_length: *mut u32,
            lpdw_index: *mut u32,
        ) -> i32;
        fn WinHttpReadData(
            h_request: HInternet,
            lp_buffer: *mut c_void,
            dw_number_of_bytes_to_read: u32,
            lpdw_number_of_bytes_read: *mut u32,
        ) -> i32;
        fn WinHttpCloseHandle(h_internet: HInternet) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLastError() -> u32;
    }

    let to_wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let map_winerr = |ctx: &str| -> HttpError {
        let err = unsafe { GetLastError() };
        match err {
            12002 => HttpError::Timeout,
            12037 | 12038 | 12044 | 12045 | 12057 | 12175 => {
                HttpError::Tls(format!("{ctx} (WinHTTP TLS error {err})"))
            }
            _ => HttpError::Network(format!("{ctx} (WinHTTP error {err})")),
        }
    };

    struct HandleGuard(HInternet);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    let mut current_url = validate_release_url(url).map_err(HttpError::Validation)?;
    let w_agent = to_wide(user_agent);
    let h_session_raw = unsafe {
        let mut h = WinHttpOpen(
            w_agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        );
        if h.is_null() {
            h = WinHttpOpen(
                w_agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            );
        }
        h
    };
    if h_session_raw.is_null() {
        return Err(map_winerr("WinHttpOpen failed"));
    }
    let h_session = HandleGuard(h_session_raw);
    let t_ms = timeout_ms.max(1000);
    if unsafe { WinHttpSetTimeouts(h_session.0, t_ms, t_ms, t_ms, t_ms) } == 0 {
        return Err(map_winerr("WinHttpSetTimeouts failed"));
    }

    let w_verb = to_wide("GET");
    let headers_str = "Accept: application/json, application/octet-stream\r\n";
    let w_headers: Vec<u16> = headers_str.encode_utf16().collect();

    for _hop in 0..7 {
        let parsed = parse_https_url(&current_url).map_err(HttpError::Validation)?;
        let w_host = to_wide(&parsed.host);
        let w_path = to_wide(&parsed.path_and_query);

        let h_connect_raw = unsafe { WinHttpConnect(h_session.0, w_host.as_ptr(), parsed.port, 0) };
        if h_connect_raw.is_null() {
            return Err(map_winerr("WinHttpConnect failed"));
        }
        let h_connect = HandleGuard(h_connect_raw);

        let h_request_raw = unsafe {
            WinHttpOpenRequest(
                h_connect.0,
                w_verb.as_ptr(),
                w_path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        };
        if h_request_raw.is_null() {
            return Err(map_winerr("WinHttpOpenRequest failed"));
        }
        let h_request = HandleGuard(h_request_raw);

        // Disable automatic redirects (fail-closed!) so every hop is validated against our allowlist.
        let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        if unsafe {
            WinHttpSetOption(
                h_request.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&policy as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        } == 0
        {
            return Err(map_winerr("WinHttpSetOption(REDIRECT_POLICY_NEVER) failed"));
        }
        // Best-effort enable CRL/OCSP certificate revocation checking.
        let rev_flag: u32 = WINHTTP_ENABLE_SSL_REVOCATION;
        unsafe {
            let _ = WinHttpSetOption(
                h_request.0,
                WINHTTP_OPTION_ENABLE_FEATURE,
                (&rev_flag as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }

        let sent = unsafe {
            WinHttpSendRequest(
                h_request.0,
                w_headers.as_ptr(),
                w_headers.len() as u32,
                std::ptr::null(),
                0,
                0,
                0,
            )
        };
        if sent == 0 {
            return Err(map_winerr("WinHttpSendRequest failed"));
        }
        if unsafe { WinHttpReceiveResponse(h_request.0, std::ptr::null_mut()) } == 0 {
            return Err(map_winerr("WinHttpReceiveResponse failed"));
        }

        let mut status_code: u32 = 0;
        let mut status_size: u32 = std::mem::size_of::<u32>() as u32;
        if unsafe {
            WinHttpQueryHeaders(
                h_request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&mut status_code as *mut u32).cast(),
                &mut status_size,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(map_winerr("WinHttpQueryHeaders(status) failed"));
        }

        if matches!(status_code, 301 | 302 | 303 | 307 | 308) {
            let mut loc_bytes: u32 = 0;
            let q1 = unsafe {
                WinHttpQueryHeaders(
                    h_request.0,
                    WINHTTP_QUERY_LOCATION,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    &mut loc_bytes,
                    std::ptr::null_mut(),
                )
            };
            let q1_err = unsafe { GetLastError() };
            if q1 != 0 || q1_err != ERROR_INSUFFICIENT_BUFFER || loc_bytes == 0 || loc_bytes > MAX_LOCATION_BYTES {
                return Err(HttpError::Status(status_code));
            }
            let mut loc_buf = vec![0u16; (loc_bytes as usize / 2) + 2];
            let mut buf_bytes = (loc_buf.len() * 2) as u32;
            if unsafe {
                WinHttpQueryHeaders(
                    h_request.0,
                    WINHTTP_QUERY_LOCATION,
                    std::ptr::null(),
                    loc_buf.as_mut_ptr().cast(),
                    &mut buf_bytes,
                    std::ptr::null_mut(),
                )
            } == 0
            {
                return Err(map_winerr("WinHttpQueryHeaders(Location) failed"));
            }
            let written_units = ((buf_bytes as usize) / 2).min(loc_buf.len());
            let slice = &loc_buf[..written_units];
            let nul = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            let loc_str = String::from_utf16_lossy(&slice[..nul]);
            let next = resolve_redirect_url(&current_url, &loc_str).map_err(HttpError::Validation)?;
            current_url = validate_release_url(&next).map_err(HttpError::Validation)?;
            continue;
        }

        if status_code != 200 {
            return Err(HttpError::Status(status_code));
        }

        let mut cl_val: u32 = 0;
        let mut cl_size: u32 = std::mem::size_of::<u32>() as u32;
        let has_cl = unsafe {
            WinHttpQueryHeaders(
                h_request.0,
                WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&mut cl_val as *mut u32).cast(),
                &mut cl_size,
                std::ptr::null_mut(),
            )
        } != 0;
        let content_length = if has_cl { cl_val as u64 } else { 0 };

        let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
        let mut total_read = 0usize;
        loop {
            let mut n_read: u32 = 0;
            if unsafe {
                WinHttpReadData(
                    h_request.0,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &mut n_read,
                )
            } == 0
            {
                return Err(map_winerr("WinHttpReadData failed"));
            }
            if n_read == 0 {
                break;
            }
            total_read += n_read as usize;
            if total_read > max_bytes {
                return Err(HttpError::Validation(
                    "Response exceeded maximum allowed size".to_string(),
                ));
            }
            on_chunk(&buf[..n_read as usize], content_length).map_err(HttpError::Validation)?;
        }
        return Ok(total_read as u64);
    }

    Err(HttpError::Validation(
        "Too many HTTP redirects while contacting GitHub Releases".to_string(),
    ))
}

#[cfg(not(windows))]
fn winhttp_strict_get<F>(
    _url: &str,
    _timeout_ms: i32,
    _user_agent: &str,
    _max_bytes: usize,
    _on_chunk: F,
) -> Result<u64, HttpError>
where
    F: FnMut(&[u8], u64) -> Result<(), String>,
{
    Err(HttpError::Network(
        "Automatic Windows updater is only enabled on Windows".to_string(),
    ))
}

#[cfg(windows)]
fn fetch_json_bytes(url: &str, current_version: &str) -> Result<Vec<u8>, HttpError> {
    let mut out = Vec::with_capacity(4096);
    winhttp_strict_get(
        url,
        DEFAULT_TIMEOUT_MS,
        &format!("FLAC-Verifier/{current_version}"),
        MAX_MANIFEST_BYTES,
        |chunk, _total| {
            out.extend_from_slice(chunk);
            Ok(())
        },
    )?;
    Ok(out)
}

// ─── Manifest parsing & update checking ──────────────────────────────────────

/// Parses and validates a `latest.json` release manifest matching `updater.py`.
pub fn parse_manifest(raw_payload: &[u8]) -> Result<Value, String> {
    let text = std::str::from_utf8(raw_payload)
        .map_err(|_| "Release manifest is not valid UTF-8".to_string())?;
    let data: Value =
        serde_json::from_str(text).map_err(|e| format!("Invalid manifest JSON: {e}"))?;
    let obj = data
        .as_object()
        .ok_or_else(|| "Release manifest must be a JSON object".to_string())?;

    let raw_ver = obj
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let version = raw_ver.strip_prefix('v').unwrap_or(raw_ver).to_string();
    parse_semver(&version)?;

    let fallback_rel = format!("{RELEASES_BASE_URL}/tag/v{version}");
    let rel_raw = obj
        .get("release_url")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&fallback_rel);
    let release_url = validate_release_url(rel_raw)?;

    let parse_asset = |key: &str| -> Result<Value, String> {
        let Some(asset_obj) = obj.get(key).and_then(|v| v.as_object()) else {
            return Ok(Value::Null);
        };
        let a_url = validate_release_url(
            asset_obj.get("url").and_then(|v| v.as_str()).unwrap_or(""),
        )?;
        let a_sha = validate_sha256_hex(
            asset_obj
                .get("sha256")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        )?;
        let fname = asset_obj
            .get("filename")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                a_url
                    .rsplit('/')
                    .next()
                    .unwrap_or("FLAC_Verifier_Setup.exe")
                    .to_string()
            });
        let size = asset_obj.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        Ok(json!({
            "filename": fname,
            "url": a_url,
            "sha256": a_sha,
            "size": size,
        }))
    };

    let tag = obj
        .get("tag")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("v{version}"));
    let published_at = obj
        .get("published_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let notes = obj
        .get("notes")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    Ok(json!({
        "version": version,
        "tag": tag,
        "published_at": published_at,
        "release_url": release_url,
        "notes": notes,
        "installer": parse_asset("installer")?,
        "portable": parse_asset("portable")?,
    }))
}

#[cfg(windows)]
fn check_github_api_fallback(current_version: &str, portable: bool) -> Value {
    let raw = match fetch_json_bytes(GITHUB_API_LATEST_URL, current_version) {
        Ok(b) => b,
        Err(HttpError::Status(404)) => {
            return json!({
                "ok": true,
                "available": false,
                "current_version": current_version,
                "is_portable": portable,
                "source": "no_manifest_yet",
                "message": format!("You are up to date (v{current_version})."),
            });
        }
        Err(_) => {
            return json!({
                "ok": false,
                "available": false,
                "error": "No update manifest is published yet for this release. Check GitHub Releases later.",
                "current_version": current_version,
                "is_portable": portable,
            });
        }
    };

    let Ok(payload) = serde_json::from_slice::<Value>(&raw) else {
        return json!({
            "ok": false,
            "available": false,
            "error": "No update manifest is published yet for this release. Check GitHub Releases later.",
            "current_version": current_version,
            "is_portable": portable,
        });
    };
    let tag = payload
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let version = tag.strip_prefix('v').unwrap_or(&tag).to_string();
    if parse_semver(&version).is_err() {
        return json!({
            "ok": false,
            "available": false,
            "error": "No update manifest is published yet for this release. Check GitHub Releases later.",
            "current_version": current_version,
            "is_portable": portable,
        });
    }
    let fallback_rel = format!("{RELEASES_BASE_URL}/tag/{tag}");
    let rel_raw = payload
        .get("html_url")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&fallback_rel);
    let Ok(release_url) = validate_release_url(rel_raw) else {
        return json!({
            "ok": false,
            "available": false,
            "error": "Invalid release URL in GitHub Releases API response.",
            "current_version": current_version,
            "is_portable": portable,
        });
    };

    let available = is_newer_version(&version, current_version);
    if !available {
        return json!({
            "ok": true,
            "available": false,
            "version": version,
            "tag": if tag.is_empty() { format!("v{version}") } else { tag },
            "release_url": release_url,
            "current_version": current_version,
            "is_portable": portable,
            "source": "github_api_fallback",
            "message": format!("You are up to date (v{current_version})."),
        });
    }

    // Read-only fallback never auto-downloads without verified SHA-256 (`is_portable: true`).
    json!({
        "ok": true,
        "available": true,
        "version": version,
        "tag": if tag.is_empty() { format!("v{version}") } else { tag },
        "published_at": payload.get("published_at").and_then(|v| v.as_str()).unwrap_or(""),
        "release_url": release_url,
        "notes": payload.get("name").and_then(|v| v.as_str()).unwrap_or(""),
        "installer": Value::Null,
        "portable": Value::Null,
        "current_version": current_version,
        "is_portable": true,
        "source": "github_api_fallback",
    })
}

/// Checks official GitHub Releases `latest.json` (with read-only API fallback on 404).
///
/// Strictly honors `offline_mode = true` on all platforms before doing any work.
/// On macOS and Linux, automatic in-place updates are disabled and the response
/// directs the user to official GitHub Releases.
pub fn check_for_update(
    current_version: &str,
    offline_mode: bool,
    portable_override: Option<bool>,
) -> Value {
    let portable = portable_override.unwrap_or_else(|| is_portable_mode(None));
    if offline_mode {
        return json!({
            "ok": true,
            "available": false,
            "skipped": true,
            "reason": "offline_mode",
            "current_version": current_version,
            "is_portable": portable,
        });
    }

    #[cfg(not(windows))]
    {
        json!({
            "ok": true,
            "available": false,
            "skipped": "unsupported_platform",
            "release_url": RELEASES_BASE_URL,
            "message": format!(
                "Automatic updates are Windows-only. Download macOS and Linux releases from {RELEASES_BASE_URL}"
            ),
            "current_version": current_version,
            "is_portable": portable,
        })
    }

    #[cfg(windows)]
    {
        let raw = match fetch_json_bytes(LATEST_JSON_URL, current_version) {
            Ok(b) => b,
            Err(HttpError::Status(404)) => return check_github_api_fallback(current_version, portable),
            Err(HttpError::Status(code)) => {
                return json!({
                    "ok": false,
                    "available": false,
                    "error": format!("Could not check GitHub Releases (HTTP {code}). Try again later."),
                    "current_version": current_version,
                    "is_portable": portable,
                });
            }
            Err(HttpError::Timeout) => {
                return json!({
                    "ok": false,
                    "available": false,
                    "error": "Update check timed out while contacting GitHub Releases.",
                    "current_version": current_version,
                    "is_portable": portable,
                });
            }
            Err(HttpError::Tls(msg)) => {
                return json!({
                    "ok": false,
                    "available": false,
                    "error": format!("TLS/SSL check failed while contacting GitHub Releases ({msg})."),
                    "current_version": current_version,
                    "is_portable": portable,
                });
            }
            Err(HttpError::Network(msg)) => {
                return json!({
                    "ok": false,
                    "available": false,
                    "error": format!("Could not reach GitHub Releases ({msg}). Check your internet connection."),
                    "current_version": current_version,
                    "is_portable": portable,
                });
            }
            Err(HttpError::Validation(msg)) => {
                return json!({
                    "ok": false,
                    "available": false,
                    "error": format!("Update check failed ({msg})"),
                    "current_version": current_version,
                    "is_portable": portable,
                });
            }
        };

        let mut manifest = match parse_manifest(&raw) {
            Ok(m) => m,
            Err(msg) => {
                return json!({
                    "ok": false,
                    "available": false,
                    "error": format!("Update check failed ({msg})"),
                    "current_version": current_version,
                    "is_portable": portable,
                });
            }
        };

        let ver = manifest
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let available = is_newer_version(ver, current_version);
        if let Some(obj) = manifest.as_object_mut() {
            obj.insert("ok".into(), json!(true));
            obj.insert("available".into(), json!(available));
            obj.insert("current_version".into(), json!(current_version));
            obj.insert("is_portable".into(), json!(portable));
            if !available {
                obj.insert(
                    "message".into(),
                    json!(format!("You are up to date (v{current_version}).")),
                );
            }
        }
        manifest
    }
}

/// Streams the Windows installer into a temp directory and verifies SHA-256.
/// Immediately deletes the file on any error or checksum mismatch.
pub fn download_and_verify_installer<F>(update_info: &Value, mut on_progress: F) -> Value
where
    F: FnMut(u64, u64),
{
    let Some(asset) = update_info.get("installer").and_then(|v| v.as_object()) else {
        return json!({ "ok": false, "error": "No Windows installer entry found in release manifest" });
    };
    let url = match validate_release_url(asset.get("url").and_then(|v| v.as_str()).unwrap_or("")) {
        Ok(u) => u,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    let expected_sha =
        match validate_sha256_hex(asset.get("sha256").and_then(|v| v.as_str()).unwrap_or("")) {
            Ok(s) => s,
            Err(e) => return json!({ "ok": false, "error": e }),
        };

    let raw_name = asset
        .get("filename")
        .and_then(|v| v.as_str())
        .unwrap_or("FLAC_Verifier_Setup.exe");
    let base_name = Path::new(raw_name)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "FLAC_Verifier_Setup.exe".to_string());
    let safe_name: String = base_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !safe_name.to_ascii_lowercase().ends_with(".exe") {
        return json!({ "ok": false, "error": "Installer filename must end with .exe" });
    }

    static UPD_TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = UPD_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let base_dir = std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|l| std::path::PathBuf::from(l).join("FLAC Verifier").join("updates"))
        .unwrap_or_else(std::env::temp_dir);
    let tmp_dir = base_dir.join(format!("upd_{}_{seq}", std::process::id()));
    if let Err(e) = fs::create_dir_all(&tmp_dir) {
        return json!({ "ok": false, "error": format!("Could not create temp update folder: {e}") });
    }
    let target_path = tmp_dir.join(&safe_name);
    let expected_size = asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
    let cur_ver = update_info
        .get("current_version")
        .and_then(|v| v.as_str())
        .unwrap_or(APP_VERSION);

    let mut file = match OpenOptions::new().write(true).create_new(true).open(&target_path) {
        Ok(f) => f,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp_dir);
            return json!({ "ok": false, "error": format!("Could not create installer file: {e}") });
        }
    };
    let mut hasher = Sha256Hasher::new();
    let mut downloaded = 0u64;

    let dl_res = winhttp_strict_get(
        &url,
        DOWNLOAD_TIMEOUT_MS,
        &format!("FLAC-Verifier/{cur_ver}"),
        MAX_INSTALLER_BYTES,
        |chunk, total_len| {
            file.write_all(chunk)
                .map_err(|e| format!("Disk write error: {e}"))?;
            hasher.update(chunk);
            downloaded += chunk.len() as u64;
            on_progress(downloaded, if total_len > 0 { total_len } else { expected_size });
            Ok(())
        },
    );
    let flush_res = file.flush().and_then(|_| file.sync_all());
    drop(file);

    if let Err(err) = dl_res {
        let _ = fs::remove_file(&target_path);
        let _ = fs::remove_dir_all(&tmp_dir);
        return json!({ "ok": false, "error": format!("Download failed: {err}") });
    }
    if let Err(err) = flush_res {
        let _ = fs::remove_file(&target_path);
        let _ = fs::remove_dir_all(&tmp_dir);
        return json!({ "ok": false, "error": format!("Could not finalize installer file ({err})") });
    }

    let actual_sha = hex_lower(&hasher.finalize());
    if !constant_time_eq_hex(&actual_sha, &expected_sha) {
        let _ = fs::remove_file(&target_path);
        let _ = fs::remove_dir_all(&tmp_dir);
        return json!({
            "ok": false,
            "error": format!(
                "SHA-256 verification failed (expected {}..., got {}...); file deleted",
                &expected_sha[..12],
                &actual_sha[..12]
            ),
        });
    }

    json!({
        "ok": true,
        "installer_path": target_path.to_string_lossy(),
        "sha256": actual_sha,
        "bytes": downloaded,
    })
}

/// Builds the detached Windows PowerShell launcher script that waits for `pid`,
/// re-verifies SHA-256 via environment variables (zero path interpolation),
/// deletes the staged file on mismatch, and executes the verified installer.
pub fn build_powershell_launch_script(pid: u32) -> String {
    let ps_args = INNO_SILENT_UPDATE_ARGS
        .iter()
        .map(|arg| format!("'{arg}'"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "$ErrorActionPreference = 'Stop'; \
         Wait-Process -Id {pid} -Timeout 25 -ErrorAction SilentlyContinue; \
         Start-Sleep -Milliseconds 350; \
         $p = $env:FV_UPD_PATH; \
         $exp = $env:FV_UPD_SHA; \
         if ([string]::IsNullOrEmpty($p) -or [string]::IsNullOrEmpty($exp)) {{ exit 1 }}; \
         $fs = [System.IO.File]::OpenRead($p); \
         try {{ $sha = [System.Security.Cryptography.SHA256]::Create(); \
           try {{ $got = ([System.BitConverter]::ToString($sha.ComputeHash($fs))).Replace('-','').ToLowerInvariant() }} \
           finally {{ $sha.Dispose() }} }} \
         finally {{ $fs.Dispose() }}; \
         if ($got -ne $exp) {{ Remove-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue; exit 1 }}; \
         Start-Process -FilePath $p -ArgumentList @({ps_args})"
    )
}

/// Launches a verified Inno Setup installer detached, waiting for `wait_pid` to exit cleanly.
///
/// Requires a valid 64-hex `expected_sha256`, passes `installer_path` and
/// `expected_sha256` exclusively via environment variables (zero string
/// interpolation in `-Command`, immune to ASCII or Unicode quote injection),
/// and unconditionally re-verifies SHA-256 right before execution in both the
/// PowerShell launcher and direct fallback path.
pub fn launch_installer(
    installer_path: &str,
    expected_sha256: &str,
    wait_pid: Option<u32>,
) -> Value {
    let expected_sha = match validate_sha256_hex(expected_sha256) {
        Ok(s) => s,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    let inst_path = Path::new(installer_path);
    if installer_path.is_empty() || !inst_path.is_file() {
        return json!({ "ok": false, "error": "Verified installer executable not found" });
    }
    let inno_args = INNO_SILENT_UPDATE_ARGS;

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

        if let Some(pid) = wait_pid.filter(|&p| p > 0) {
            let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
            let ps_exe = format!(r"{sys_root}\System32\WindowsPowerShell\v1.0\powershell.exe");
            let script = build_powershell_launch_script(pid);
            let mut cmd = Command::new(&ps_exe);
            // Do NOT set `DETACHED_PROCESS` when launching `powershell.exe`:
            // `DETACHED_PROCESS` conflicts with `CREATE_NO_WINDOW` and causes
            // PowerShell 5.1 `ConsoleHost` to exit silently with code 0 without
            // running `-Command`. `CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW`
            // gives PowerShell a hidden console host and survives parent exit.
            // Clear inherited `PSModulePath` so Windows PowerShell 5.1 never
            // loads incompatible PowerShell 7 (.NET 8+) modules when the app
            // was launched from `pwsh.exe`.
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &script,
            ])
            .env_remove("PSModulePath")
            .env("FV_UPD_PATH", installer_path)
            .env("FV_UPD_SHA", &expected_sha)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(POWERSHELL_LAUNCHER_CREATION_FLAGS);
            if cmd.spawn().is_ok() {
                return json!({ "ok": true });
            }
        }

        // Direct fallback path (GUI Inno Setup executable): unconditionally
        // re-verify SHA-256 right before spawning.
        let actual_sha = match compute_file_sha256(inst_path) {
            Ok(s) => s,
            Err(e) => return json!({ "ok": false, "error": e }),
        };
        if !constant_time_eq_hex(&actual_sha, &expected_sha) {
            let _ = fs::remove_file(inst_path);
            return json!({
                "ok": false,
                "error": "Installer SHA-256 changed before launch; execution aborted and file deleted",
            });
        }

        match Command::new(installer_path)
            .args(inno_args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn()
        {
            Ok(_) => json!({ "ok": true }),
            Err(e) => json!({ "ok": false, "error": format!("Could not launch installer ({e})") }),
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (expected_sha, wait_pid, inno_args);
        json!({ "ok": false, "error": "Automatic Windows installer is only supported on Windows" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_and_build_metadata_match_spec() {
        assert!(is_newer_version("3.0.3", "3.0.2"));
        assert!(is_newer_version("v3.1.0", "3.0.2+rust"));
        assert!(!is_newer_version("3.0.2", "3.0.2+rust"));
        assert!(!is_newer_version("3.0.2-rc1", "3.0.2"));
        assert!(is_newer_version("3.0.2", "3.0.2-rc1"));
        assert!(!is_newer_version("4.0.0", "4.0.0"));
        assert!(is_newer_version("4.0.1", "4.0.0"));
    }

    #[test]
    fn relative_redirect_resolves_per_rfc3986_and_launch_requires_valid_sha() {
        let base = "https://github.com/FraysKosher/flac-verifier/releases/latest/download/latest.json";
        assert_eq!(
            resolve_redirect_url(base, "v4.0.0/latest.json").unwrap(),
            "https://github.com/FraysKosher/flac-verifier/releases/latest/download/v4.0.0/latest.json"
        );
        assert_eq!(
            resolve_redirect_url(base, "/FraysKosher/flac-verifier/releases/tag/v4.0.0").unwrap(),
            "https://github.com/FraysKosher/flac-verifier/releases/tag/v4.0.0"
        );
        let bad = launch_installer("nonexistent.exe", "", None);
        assert_eq!(bad["ok"], false);
        let bad2 = launch_installer("nonexistent.exe", "not-a-sha", None);
        assert_eq!(bad2["ok"], false);
    }

    #[test]
    fn strict_release_url_allowlist_blocks_untrusted_hosts_and_http() {
        assert!(validate_release_url(LATEST_JSON_URL).is_ok());
        assert!(validate_release_url(GITHUB_API_LATEST_URL).is_ok());
        assert!(validate_release_url("https://objects.githubusercontent.com/release/asset.exe").is_ok());
        assert!(validate_release_url("http://github.com/FraysKosher/flac-verifier/releases").is_err());
        assert!(validate_release_url("https://github.com/OtherUser/flac-verifier/releases").is_err());
        assert!(validate_release_url("https://evil.example.com/setup.exe").is_err());
        assert!(validate_release_url("https://api.github.com/repos/other/repo/releases/latest").is_err());
        assert!(validate_release_url("https://github.com:8443/FraysKosher/flac-verifier/releases").is_err());
        assert!(validate_release_url("https://github.com/FraysKosher/flac-verifier/../../evil/repo/releases").is_err());
        assert!(validate_release_url("https://github.com/FraysKosher/flac-verifier/%2e%2e/evil").is_err());
        assert!(validate_release_url("abcdef\u{2019}ghi").is_err());
        assert!(validate_release_url("http://\u{2019}evil.example/setup.exe").is_err());
        assert!(validate_release_page_url("https://github.com/FraysKosher/flac-verifier/releases/tag/v4.0.0").is_ok());
        assert!(validate_release_page_url("https://objects.githubusercontent.com/foo").is_err());
    }

    #[test]
    fn manifest_parser_validates_sha256_and_urls() {
        assert_eq!(APP_VERSION, env!("CARGO_PKG_VERSION"));
        assert_eq!(
            windows_installer_filename(APP_VERSION),
            "FLAC_Verifier_Setup_4.2.3-win64.exe"
        );
        assert_eq!(
            windows_portable_filename(APP_VERSION),
            "FLAC_Verifier_4.2.3-win64-portable.zip"
        );
        assert_eq!(SHA256SUMS_FILENAME, "SHA256SUMS.txt");

        let valid_sha = "a".repeat(64);
        let setup_name = windows_installer_filename("4.2.3");
        let port_name = windows_portable_filename("4.2.3");
        let raw = format!(
            r#"{{
                "version": "4.2.3",
                "release_url": "https://github.com/FraysKosher/flac-verifier/releases/tag/v4.2.3",
                "installer": {{
                    "filename": "{setup_name}",
                    "url": "https://github.com/FraysKosher/flac-verifier/releases/download/v4.2.3/{setup_name}",
                    "sha256": "{valid_sha}",
                    "size": 5608220
                }},
                "portable": {{
                    "filename": "{port_name}",
                    "url": "https://github.com/FraysKosher/flac-verifier/releases/download/v4.2.3/{port_name}",
                    "sha256": "{valid_sha}",
                    "size": 5375929
                }}
            }}"#
        );
        let parsed = parse_manifest(raw.as_bytes()).expect("valid manifest");
        assert_eq!(parsed["version"], "4.2.3");
        assert_eq!(parsed["installer"]["filename"], setup_name);
        assert_eq!(parsed["installer"]["sha256"], valid_sha);
        assert_eq!(parsed["portable"]["filename"], port_name);

        let bad_sha = raw.replace(&valid_sha, "not-a-sha");
        assert!(parse_manifest(bad_sha.as_bytes()).is_err());
    }

    #[test]
    fn mixed_case_https_http_error_display_and_ps_mismatch_cleanup() {
        // RFC 3986 mixed-case scheme is accepted on allowlisted hosts and still blocked on untrusted hosts.
        assert!(validate_release_url(
            "Https://github.com/FraysKosher/flac-verifier/releases/latest/download/latest.json"
        )
        .is_ok());
        assert!(validate_release_url("hTtPs://evil.example.com/setup.exe").is_err());

        // HttpError Display produces clean user-facing text without Rust Debug enum formatting.
        let status_msg = HttpError::Status(404).to_string();
        assert_eq!(status_msg, "HTTP status 404");
        assert!(!status_msg.contains("Status("));
        assert_eq!(HttpError::Timeout.to_string(), "connection timed out");

        // Detached PowerShell wrapper deletes the staged installer on SHA-256 mismatch before exiting.
        let script = build_powershell_launch_script(4242);
        assert!(script.contains("$env:FV_UPD_PATH"));
        assert!(script.contains("$env:FV_UPD_SHA"));
        assert!(
            script.contains("Remove-Item -LiteralPath $p -Force"),
            "PowerShell wrapper must remove tampered installer on SHA mismatch: {script}"
        );
    }

    #[test]
    fn silent_update_args_and_powershell_script_pass_autorelaunch() {
        assert_eq!(
            INNO_SILENT_UPDATE_ARGS,
            &[
                "/VERYSILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/CLOSEAPPLICATIONS",
                "/SP-",
                "/AUTORELAUNCH",
            ]
        );
        let script = build_powershell_launch_script(4242);
        assert!(
            script.contains(
                "Start-Process -FilePath $p -ArgumentList @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/CLOSEAPPLICATIONS','/SP-','/AUTORELAUNCH')"
            ),
            "PowerShell launcher must pass /AUTORELAUNCH: {script}"
        );
    }
}
