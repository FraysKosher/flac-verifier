# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright (C) 2026 FLAC VERIFIER Contributors
"""Secure one-click auto-updater against official GitHub Releases.

Security guarantees:
  - Strict HTTPS-only URL validation against an explicit GitHub Releases
    allowlist (`github.com/FraysKosher/flac-verifier/...` and official GitHub
    release asset CDN hosts), enforced on both the initial request and every
    HTTP redirect.
  - Mandatory cryptographic SHA-256 verification against `latest.json` before
    any downloaded installer is accepted; mismatched files are immediately
    unlinked.
  - Non-blocking short-timeout checks that can be disabled completely via the
    user's `offline_mode` preference.
  - Installed builds run the per-user Inno Setup installer silently while
    preserving `%APPDATA%\\FLAC Verifier\\library.db`; portable builds never
    self-overwrite and instead open the official GitHub Release page.
"""
from __future__ import annotations

import ctypes
from ctypes import wintypes
from datetime import datetime, timezone
import hashlib
import hmac
import json
import os
import re
import socket
import ssl
import subprocess
import tempfile
import urllib.error
from urllib.parse import urljoin, urlparse
import urllib.request
from typing import Any, Callable

import library_db as ldb

GITHUB_OWNER = "FraysKosher"
GITHUB_REPO = "flac-verifier"
REPO_PATH_PREFIX = f"/{GITHUB_OWNER}/{GITHUB_REPO}/"
RELEASES_BASE_URL = f"https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases"
LATEST_JSON_URL = f"{RELEASES_BASE_URL}/latest/download/latest.json"
API_LATEST_RELEASE_PATH = f"/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest"
GITHUB_API_LATEST_URL = f"https://api.github.com{API_LATEST_RELEASE_PATH}"

ALLOWED_DOWNLOAD_HOSTS = frozenset((
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
))

DEFAULT_TIMEOUT_SECONDS = 12.0
DOWNLOAD_TIMEOUT_SECONDS = 60.0
MAX_MANIFEST_BYTES = 128 * 1024
MAX_INSTALLER_BYTES = 350 * 1024 * 1024
DOWNLOAD_CHUNK_BYTES = 65536

_SEMVER_RE = re.compile(
    r"^\s*v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?\s*$"
)
_SHA256_RE = re.compile(r"^[0-9a-f]{64}$")

ProgressCallback = Callable[[int, int], None]


def parse_semver(version: str) -> tuple[int, int, int, int, str]:
    """Parses a strict SemVer string into a sortable tuple.

    Final releases (`3.0.0`) sort strictly higher than prereleases (`3.0.0-rc1`).
    """
    match = _SEMVER_RE.match(str(version or ""))
    if not match:
        raise ValueError(f"Invalid semantic version: {version!r}")
    major, minor, patch = int(match.group(1)), int(match.group(2)), int(match.group(3))
    prerelease = match.group(4) or ""
    is_final = 1 if not prerelease else 0
    return (major, minor, patch, is_final, prerelease)


def is_newer_version(candidate: str, current: str) -> bool:
    """True iff `candidate` is strictly newer than `current` under SemVer."""
    try:
        return parse_semver(candidate) > parse_semver(current)
    except ValueError:
        return False


def validate_release_url(url: str) -> str:
    """Validates that `url` uses strict HTTPS on an allowed GitHub Releases host."""
    clean = str(url or "").strip()
    parsed = urlparse(clean)
    if parsed.scheme.lower() != "https":
        raise ValueError(f"Only HTTPS release URLs are permitted: {clean!r}")
    host = (parsed.hostname or "").lower()
    if host == "api.github.com":
        if parsed.path != API_LATEST_RELEASE_PATH:
            raise ValueError(f"Unauthorized GitHub API endpoint: {parsed.path!r}")
        return clean
    if host not in ALLOWED_DOWNLOAD_HOSTS:
        raise ValueError(f"Unauthorized release download host: {host!r}")
    if host == "github.com":
        if not parsed.path.startswith(REPO_PATH_PREFIX):
            raise ValueError(f"GitHub URL outside official repository: {parsed.path!r}")
    return clean


def validate_sha256_hex(digest: str) -> str:
    """Validates and normalises a 64-character lowercase SHA-256 hex digest."""
    clean = str(digest or "").strip().lower()
    if not _SHA256_RE.match(clean):
        raise ValueError("Invalid SHA-256 digest in release manifest")
    return clean


def compute_file_sha256(path: str) -> str:
    """Streams a file in 64 KB blocks and returns its lowercase SHA-256 digest."""
    hasher = hashlib.sha256()
    with open(path, "rb") as fh:
        while True:
            chunk = fh.read(DOWNLOAD_CHUNK_BYTES)
            if not chunk:
                break
            hasher.update(chunk)
    return hasher.hexdigest().lower()


class _StrictGitHubRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Enforces HTTPS and official host allowlist on every HTTP redirect."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        validate_release_url(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def _build_ssl_context() -> ssl.SSLContext:
    """Builds a strict TLS context using system roots plus optional `certifi`."""
    ctx = ssl.create_default_context()
    try:
        import certifi  # type: ignore[import-not-found]
        ca_bundle = certifi.where()
        if ca_bundle and os.path.isfile(ca_bundle):
            ctx.load_verify_locations(cafile=ca_bundle)
    except Exception:
        pass
    return ctx


def _build_opener() -> urllib.request.OpenerDirector:
    ctx = _build_ssl_context()
    return urllib.request.build_opener(
        urllib.request.HTTPSHandler(context=ctx),
        _StrictGitHubRedirectHandler(),
    )


def _is_ssl_cert_verify_error(exc: BaseException) -> bool:
    """True when `exc` (or its `.reason`/cause chain) is an SSL cert verify error."""
    seen: set[int] = set()
    cur: BaseException | None = exc
    while cur is not None and id(cur) not in seen:
        seen.add(id(cur))
        if isinstance(cur, ssl.SSLCertVerificationError):
            return True
        if isinstance(cur, ssl.SSLError) and "CERTIFICATE_VERIFY_FAILED" in str(cur).upper():
            return True
        reason = getattr(cur, "reason", None)
        if isinstance(reason, BaseException):
            cur = reason
            continue
        cur = getattr(cur, "__cause__", None) or getattr(cur, "__context__", None)
    return False


class _WinHttpResponse:
    """Minimal file-like HTTP response backed by strict Windows WinHTTP (Schannel)."""

    def __init__(self, body: bytes, *, status: int, content_length: int | None = None):
        self._body = body
        self._pos = 0
        self.status = int(status)
        self.headers: dict[str, str] = {}
        if content_length is not None and content_length >= 0:
            self.headers["Content-Length"] = str(int(content_length))

    def read(self, size: int = -1) -> bytes:
        if size is None or size < 0:
            out = self._body[self._pos :]
            self._pos = len(self._body)
            return out
        end = min(len(self._body), self._pos + int(size))
        out = self._body[self._pos : end]
        self._pos = end
        return out

    def __enter__(self) -> "_WinHttpResponse":
        return self

    def __exit__(self, *_exc: Any) -> None:
        return None


def _winhttp_strict_fetch(
    url: str,
    *,
    timeout: float,
    user_agent: str,
    max_bytes: int,
    on_chunk: Callable[[bytes, int], None] | None = None,
) -> _WinHttpResponse:
    """Strict HTTPS GET via Windows WinHTTP (Schannel/CryptoAPI).

    Used ONLY as a Windows fallback when Python's OpenSSL `ssl.create_default_context`
    raises `CERTIFICATE_VERIFY_FAILED` (for instance on fresh Windows machines whose
    root CA store has not yet cached GitHub's root via Windows CTL auto-update).
    Enforces full Schannel certificate + hostname verification (zero ignore flags)
    and manually validates every HTTP redirect against `validate_release_url`.
    """
    if os.name != "nt":
        raise ssl.SSLCertVerificationError("WinHTTP fallback is only available on Windows")

    winhttp = ctypes.WinDLL("winhttp", use_last_error=True)

    # Constants from winhttp.h
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY = 4
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY = 0
    WINHTTP_FLAG_SECURE = 0x00800000
    WINHTTP_OPTION_REDIRECT_POLICY = 88
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER = 0
    WINHTTP_QUERY_STATUS_CODE = 19
    WINHTTP_QUERY_CONTENT_LENGTH = 5
    WINHTTP_QUERY_LOCATION = 33
    WINHTTP_QUERY_FLAG_NUMBER = 0x20000000
    WINHTTP_NO_REFERER = None
    WINHTTP_DEFAULT_ACCEPT_TYPES = None
    WINHTTP_NO_ADDITIONAL_HEADERS = None
    WINHTTP_NO_REQUEST_DATA = None

    HINTERNET = ctypes.c_void_p
    winhttp.WinHttpOpen.argtypes = [
        wintypes.LPCWSTR, wintypes.DWORD, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.DWORD,
    ]
    winhttp.WinHttpOpen.restype = HINTERNET
    winhttp.WinHttpSetTimeouts.argtypes = [
        HINTERNET, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
    ]
    winhttp.WinHttpSetTimeouts.restype = wintypes.BOOL
    winhttp.WinHttpConnect.argtypes = [
        HINTERNET, wintypes.LPCWSTR, wintypes.WORD, wintypes.DWORD,
    ]
    winhttp.WinHttpConnect.restype = HINTERNET
    winhttp.WinHttpOpenRequest.argtypes = [
        HINTERNET, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.LPCWSTR,
        wintypes.LPCWSTR, ctypes.c_void_p, wintypes.DWORD,
    ]
    winhttp.WinHttpOpenRequest.restype = HINTERNET
    winhttp.WinHttpSetOption.argtypes = [
        HINTERNET, wintypes.DWORD, ctypes.c_void_p, wintypes.DWORD,
    ]
    winhttp.WinHttpSetOption.restype = wintypes.BOOL
    winhttp.WinHttpSendRequest.argtypes = [
        HINTERNET, wintypes.LPCWSTR, wintypes.DWORD, ctypes.c_void_p,
        wintypes.DWORD, wintypes.DWORD, ctypes.c_size_t,
    ]
    winhttp.WinHttpSendRequest.restype = wintypes.BOOL
    winhttp.WinHttpReceiveResponse.argtypes = [HINTERNET, ctypes.c_void_p]
    winhttp.WinHttpReceiveResponse.restype = wintypes.BOOL
    winhttp.WinHttpQueryHeaders.argtypes = [
        HINTERNET, wintypes.DWORD, wintypes.LPCWSTR, ctypes.c_void_p,
        ctypes.POINTER(wintypes.DWORD), ctypes.POINTER(wintypes.DWORD),
    ]
    winhttp.WinHttpQueryHeaders.restype = wintypes.BOOL
    winhttp.WinHttpReadData.argtypes = [
        HINTERNET, ctypes.c_void_p, wintypes.DWORD, ctypes.POINTER(wintypes.DWORD),
    ]
    winhttp.WinHttpReadData.restype = wintypes.BOOL
    winhttp.WinHttpCloseHandle.argtypes = [HINTERNET]
    winhttp.WinHttpCloseHandle.restype = wintypes.BOOL

    def _raise_winerr(ctx_msg: str) -> None:
        err = ctypes.get_last_error()
        raise OSError(f"{ctx_msg} (WinHTTP error {err})")

    h_session = winhttp.WinHttpOpen(
        str(user_agent),
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        None,
        None,
        0,
    )
    if not h_session:
        h_session = winhttp.WinHttpOpen(
            str(user_agent),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            None,
            None,
            0,
        )
    if not h_session:
        _raise_winerr("WinHttpOpen failed")

    timeout_ms = max(1000, int(float(timeout) * 1000))
    winhttp.WinHttpSetTimeouts(h_session, timeout_ms, timeout_ms, timeout_ms, timeout_ms)

    current_url = validate_release_url(url)
    try:
        for _hop in range(7):
            parsed = urlparse(current_url)
            host = parsed.hostname or ""
            port = int(parsed.port or 443)
            path_q = parsed.path or "/"
            if parsed.query:
                path_q = f"{path_q}?{parsed.query}"

            h_connect = winhttp.WinHttpConnect(h_session, host, port, 0)
            if not h_connect:
                _raise_winerr("WinHttpConnect failed")
            h_request = None
            try:
                h_request = winhttp.WinHttpOpenRequest(
                    h_connect,
                    "GET",
                    path_q,
                    None,
                    WINHTTP_NO_REFERER,
                    WINHTTP_DEFAULT_ACCEPT_TYPES,
                    WINHTTP_FLAG_SECURE,
                )
                if not h_request:
                    _raise_winerr("WinHttpOpenRequest failed")

                # Disable automatic redirects so every Location hop is validated
                # against our strict GitHub Releases allowlist.
                policy = wintypes.DWORD(WINHTTP_OPTION_REDIRECT_POLICY_NEVER)
                winhttp.WinHttpSetOption(
                    h_request,
                    WINHTTP_OPTION_REDIRECT_POLICY,
                    ctypes.byref(policy),
                    ctypes.sizeof(policy),
                )

                extra_headers = "Accept: application/json, application/octet-stream\r\n"
                ok = winhttp.WinHttpSendRequest(
                    h_request,
                    extra_headers,
                    len(extra_headers),
                    WINHTTP_NO_REQUEST_DATA,
                    0,
                    0,
                    0,
                )
                if not ok:
                    _raise_winerr("WinHttpSendRequest failed")
                if not winhttp.WinHttpReceiveResponse(h_request, None):
                    _raise_winerr("WinHttpReceiveResponse failed")

                status_code = wintypes.DWORD(0)
                status_size = wintypes.DWORD(ctypes.sizeof(status_code))
                if not winhttp.WinHttpQueryHeaders(
                    h_request,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    None,
                    ctypes.byref(status_code),
                    ctypes.byref(status_size),
                    None,
                ):
                    _raise_winerr("WinHttpQueryHeaders(status) failed")
                code = int(status_code.value)

                if code in (301, 302, 303, 307, 308):
                    loc_size = wintypes.DWORD(0)
                    winhttp.WinHttpQueryHeaders(
                        h_request, WINHTTP_QUERY_LOCATION, None, None, ctypes.byref(loc_size), None
                    )
                    if loc_size.value <= 0:
                        raise urllib.error.HTTPError(current_url, code, "Redirect without Location", {}, None)
                    loc_buf = ctypes.create_unicode_buffer(loc_size.value // 2 + 2)
                    if not winhttp.WinHttpQueryHeaders(
                        h_request, WINHTTP_QUERY_LOCATION, None, loc_buf, ctypes.byref(loc_size), None
                    ):
                        _raise_winerr("WinHttpQueryHeaders(Location) failed")
                    next_url = urljoin(current_url, loc_buf.value.strip())
                    current_url = validate_release_url(next_url)
                    continue

                if code >= 400:
                    raise urllib.error.HTTPError(current_url, code, f"HTTP {code}", {}, None)

                cl_val = wintypes.DWORD(0)
                cl_size = wintypes.DWORD(ctypes.sizeof(cl_val))
                has_cl = bool(
                    winhttp.WinHttpQueryHeaders(
                        h_request,
                        WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
                        None,
                        ctypes.byref(cl_val),
                        ctypes.byref(cl_size),
                        None,
                    )
                )
                total_len = int(cl_val.value) if has_cl else 0

                buf = ctypes.create_string_buffer(DOWNLOAD_CHUNK_BYTES)
                read_out = wintypes.DWORD(0)
                chunks: list[bytes] = []
                total_read = 0
                while True:
                    read_out.value = 0
                    if not winhttp.WinHttpReadData(
                        h_request, buf, DOWNLOAD_CHUNK_BYTES, ctypes.byref(read_out)
                    ):
                        _raise_winerr("WinHttpReadData failed")
                    n_bytes = int(read_out.value)
                    if n_bytes <= 0:
                        break
                    total_read += n_bytes
                    if total_read > max_bytes:
                        raise ValueError("Response exceeded maximum allowed size")
                    chunk = buf.raw[:n_bytes]
                    if on_chunk is not None:
                        on_chunk(chunk, total_len)
                    else:
                        chunks.append(chunk)

                return _WinHttpResponse(
                    b"" if on_chunk is not None else b"".join(chunks),
                    status=code,
                    content_length=total_len if has_cl else None,
                )
            finally:
                if h_request:
                    winhttp.WinHttpCloseHandle(h_request)
                winhttp.WinHttpCloseHandle(h_connect)

        raise ValueError("Too many HTTP redirects while contacting GitHub Releases")
    finally:
        winhttp.WinHttpCloseHandle(h_session)


def _open_strict_https(
    url: str,
    *,
    timeout: float,
    user_agent: str,
    opener: Any = None,
    max_bytes: int = MAX_MANIFEST_BYTES + 1,
    allow_winhttp_fallback: bool = True,
):
    safe_url = validate_release_url(url)
    req = urllib.request.Request(
        safe_url,
        headers={
            "User-Agent": user_agent,
            "Accept": "application/json, application/octet-stream",
        },
    )
    active_opener = opener if opener is not None else _build_opener()
    try:
        return active_opener.open(req, timeout=float(timeout))
    except (urllib.error.URLError, ssl.SSLError) as exc:
        if (
            allow_winhttp_fallback
            and os.name == "nt"
            and opener is None
            and _is_ssl_cert_verify_error(exc)
        ):
            return _winhttp_strict_fetch(
                safe_url,
                timeout=timeout,
                user_agent=user_agent,
                max_bytes=max_bytes,
            )
        raise


def parse_manifest(raw_payload: bytes | str) -> dict[str, Any]:
    """Parses and validates a `latest.json` release manifest."""
    text = raw_payload.decode("utf-8") if isinstance(raw_payload, (bytes, bytearray)) else str(raw_payload)
    data = json.loads(text)
    if not isinstance(data, dict):
        raise ValueError("Release manifest must be a JSON object")

    version = str(data.get("version") or "").strip().lstrip("v")
    parse_semver(version)

    release_url = validate_release_url(
        str(data.get("release_url") or f"{RELEASES_BASE_URL}/tag/v{version}")
    )

    def _parse_asset(key: str) -> dict[str, Any] | None:
        raw_asset = data.get(key)
        if not isinstance(raw_asset, dict):
            return None
        asset_url = validate_release_url(str(raw_asset.get("url") or ""))
        asset_sha = validate_sha256_hex(str(raw_asset.get("sha256") or ""))
        filename = os.path.basename(str(raw_asset.get("filename") or urlparse(asset_url).path))
        size = int(raw_asset.get("size") or 0)
        return {
            "filename": filename,
            "url": asset_url,
            "sha256": asset_sha,
            "size": max(0, size),
        }

    return {
        "version": version,
        "tag": str(data.get("tag") or f"v{version}"),
        "published_at": str(data.get("published_at") or ""),
        "release_url": release_url,
        "notes": str(data.get("notes") or ""),
        "installer": _parse_asset("installer"),
        "portable": _parse_asset("portable"),
    }


def _check_github_api_fallback(
    current_version: str,
    *,
    api_url: str,
    timeout: float,
    is_portable: bool,
    opener: Any = None,
) -> dict[str, Any]:
    """Read-only fallback to GitHub Releases API when `latest.json` returns 404.

    Never downloads binaries without a verified SHA-256 manifest: if a newer tag
    exists without `latest.json`, it only offers opening the official GitHub
    Release page.
    """
    try:
        with _open_strict_https(
            api_url,
            timeout=timeout,
            user_agent=f"FLAC-Verifier/{current_version}",
            opener=opener,
        ) as resp:
            raw = resp.read(MAX_MANIFEST_BYTES + 1)
            if len(raw) > MAX_MANIFEST_BYTES:
                raise ValueError("Release API response exceeds size limit")
        payload = json.loads(raw.decode("utf-8"))
        if not isinstance(payload, dict):
            raise ValueError("Unexpected release API payload")
        tag = str(payload.get("tag_name") or "").strip()
        version = tag.lstrip("v")
        parse_semver(version)
        release_url = validate_release_url(
            str(payload.get("html_url") or f"{RELEASES_BASE_URL}/tag/{tag}")
        )
    except urllib.error.HTTPError as exc:
        if exc.code == 404:
            return {
                "ok": True,
                "available": False,
                "current_version": str(current_version),
                "is_portable": is_portable,
                "source": "no_manifest_yet",
                "message": f"You are up to date (v{current_version}).",
            }
        return {
            "ok": False,
            "available": False,
            "error": "No update manifest is published yet for this release. Check GitHub Releases later.",
            "current_version": str(current_version),
            "is_portable": is_portable,
        }
    except (urllib.error.URLError, TimeoutError, OSError, ValueError, json.JSONDecodeError):
        return {
            "ok": False,
            "available": False,
            "error": "No update manifest is published yet for this release. Check GitHub Releases later.",
            "current_version": str(current_version),
            "is_portable": is_portable,
        }

    available = is_newer_version(version, current_version)
    if not available:
        return {
            "ok": True,
            "available": False,
            "version": version,
            "tag": tag or f"v{version}",
            "release_url": release_url,
            "current_version": str(current_version),
            "is_portable": is_portable,
            "source": "github_api_fallback",
            "message": f"You are up to date (v{current_version}).",
        }
    return {
        "ok": True,
        "available": True,
        "version": version,
        "tag": tag or f"v{version}",
        "published_at": str(payload.get("published_at") or ""),
        "release_url": release_url,
        "notes": str(payload.get("name") or ""),
        "installer": None,
        "portable": None,
        "current_version": str(current_version),
        # Without `latest.json` SHA-256 digests, open the official Release page instead of auto-downloading.
        "is_portable": True,
        "source": "github_api_fallback",
    }


def _format_network_error(exc: BaseException) -> str:
    """Returns a concise, user-readable message for network/TLS/timeout errors."""
    reason: Any = getattr(exc, "reason", exc)
    if isinstance(exc, (TimeoutError, socket.timeout)) or isinstance(
        reason, (TimeoutError, socket.timeout)
    ):
        return "Update check timed out while contacting GitHub Releases."
    if isinstance(reason, str) and "timed out" in reason.lower():
        return "Update check timed out while contacting GitHub Releases."

    raw_text = ""
    if isinstance(reason, ssl.SSLError):
        raw_text = str(getattr(reason, "reason", "") or reason)
        short = " ".join(raw_text.split())[:90].strip()
        if short:
            return f"TLS/SSL check failed while contacting GitHub Releases ({short})."
        return "TLS/SSL check failed while contacting GitHub Releases."

    raw_text = str(reason or exc)
    short = " ".join(raw_text.split())
    # Strip verbose OS errno prefixes while preserving the human-readable cause.
    short = re.sub(r"^\[(?:Errno|WinError)\s+\d+\]\s*", "", short).strip()[:90]
    if short:
        return f"Could not reach GitHub Releases ({short}). Check your internet connection."
    return "Could not reach GitHub Releases. Check your internet connection."


def check_for_update(
    current_version: str,
    *,
    offline_mode: bool = False,
    manifest_url: str = LATEST_JSON_URL,
    api_fallback_url: str = GITHUB_API_LATEST_URL,
    timeout: float = DEFAULT_TIMEOUT_SECONDS,
    portable: bool | None = None,
    opener: Any = None,
) -> dict[str, Any]:
    """Checks GitHub Releases `latest.json` for a newer version.

    Falls back read-only to the official GitHub Releases API on HTTP 404 (for
    example before a release publishes `latest.json`), never raises on network
    errors or timeouts, and returns a structured dict.
    """
    is_portable = ldb.is_portable_mode() if portable is None else bool(portable)
    if offline_mode:
        return {
            "ok": True,
            "available": False,
            "skipped": True,
            "reason": "offline_mode",
            "current_version": str(current_version),
            "is_portable": is_portable,
        }

    try:
        with _open_strict_https(
            manifest_url,
            timeout=timeout,
            user_agent=f"FLAC-Verifier/{current_version}",
            opener=opener,
        ) as resp:
            raw = resp.read(MAX_MANIFEST_BYTES + 1)
            if len(raw) > MAX_MANIFEST_BYTES:
                raise ValueError("Release manifest exceeds size limit")
        manifest = parse_manifest(raw)
    except urllib.error.HTTPError as exc:
        if exc.code == 404:
            return _check_github_api_fallback(
                current_version,
                api_url=api_fallback_url,
                timeout=timeout,
                is_portable=is_portable,
                opener=opener,
            )
        return {
            "ok": False,
            "available": False,
            "error": f"Could not check GitHub Releases (HTTP {exc.code}). Try again later.",
            "current_version": str(current_version),
            "is_portable": is_portable,
        }
    except (TimeoutError, socket.timeout, urllib.error.URLError, OSError) as exc:
        return {
            "ok": False,
            "available": False,
            "error": _format_network_error(exc),
            "current_version": str(current_version),
            "is_portable": is_portable,
        }
    except (ValueError, json.JSONDecodeError) as exc:
        return {
            "ok": False,
            "available": False,
            "error": f"Update check failed ({type(exc).__name__}: {exc})",
            "current_version": str(current_version),
            "is_portable": is_portable,
        }

    available = is_newer_version(manifest["version"], current_version)
    return {
        **manifest,
        "ok": True,
        "available": available,
        "current_version": str(current_version),
        "is_portable": is_portable,
    }


def download_and_verify_installer(
    update_info: dict[str, Any],
    *,
    dest_dir: str | None = None,
    timeout: float = DOWNLOAD_TIMEOUT_SECONDS,
    on_progress: ProgressCallback | None = None,
    opener: Any = None,
) -> dict[str, Any]:
    """Downloads the Windows installer into a temp folder and verifies SHA-256.

    Deletes the file immediately and returns `ok=False` on any checksum mismatch
    or unauthorized redirect.
    """
    asset = update_info.get("installer") if isinstance(update_info, dict) else None
    if not isinstance(asset, dict):
        return {"ok": False, "error": "No Windows installer entry found in release manifest"}

    try:
        url = validate_release_url(str(asset.get("url") or ""))
        expected_sha = validate_sha256_hex(str(asset.get("sha256") or ""))
    except ValueError as exc:
        return {"ok": False, "error": str(exc)}

    raw_name = os.path.basename(str(asset.get("filename") or "FLAC_Verifier_Setup.exe"))
    safe_name = re.sub(r"[^A-Za-z0-9._-]", "_", raw_name) or "FLAC_Verifier_Setup.exe"
    if not safe_name.lower().endswith(".exe"):
        return {"ok": False, "error": "Installer filename must end with .exe"}

    target_dir = dest_dir or tempfile.mkdtemp(prefix="flac_verifier_update_")
    os.makedirs(target_dir, exist_ok=True)
    target_path = os.path.join(target_dir, safe_name)
    hasher = hashlib.sha256()
    downloaded = 0
    expected_size = int(asset.get("size") or 0)

    try:
        def _stream_into_file() -> None:
            nonlocal downloaded, hasher
            with open(target_path, "wb") as fh:
                try:
                    with _open_strict_https(
                        url,
                        timeout=timeout,
                        user_agent=f"FLAC-Verifier/{update_info.get('current_version', '3.0.0')}",
                        opener=opener,
                        max_bytes=MAX_INSTALLER_BYTES,
                        allow_winhttp_fallback=False,
                    ) as resp:
                        content_len = resp.headers.get("Content-Length") if hasattr(resp, "headers") else None
                        total = int(content_len) if (content_len and str(content_len).isdigit()) else expected_size
                        while True:
                            chunk = resp.read(DOWNLOAD_CHUNK_BYTES)
                            if not chunk:
                                break
                            downloaded += len(chunk)
                            if downloaded > MAX_INSTALLER_BYTES:
                                raise ValueError("Installer download exceeded maximum allowed size")
                            fh.write(chunk)
                            hasher.update(chunk)
                            if on_progress:
                                try:
                                    on_progress(downloaded, total)
                                except Exception:
                                    pass
                except (urllib.error.URLError, ssl.SSLError) as exc:
                    if not (os.name == "nt" and opener is None and _is_ssl_cert_verify_error(exc)):
                        raise
                    # Reset partial file/hasher and stream directly via strict Windows WinHTTP.
                    fh.seek(0)
                    fh.truncate(0)
                    downloaded = 0
                    hasher = hashlib.sha256()

                    def _on_winhttp_chunk(chunk: bytes, total_len: int) -> None:
                        nonlocal downloaded
                        downloaded += len(chunk)
                        if downloaded > MAX_INSTALLER_BYTES:
                            raise ValueError("Installer download exceeded maximum allowed size")
                        fh.write(chunk)
                        hasher.update(chunk)
                        if on_progress:
                            try:
                                on_progress(downloaded, total_len or expected_size)
                            except Exception:
                                pass

                    _winhttp_strict_fetch(
                        url,
                        timeout=timeout,
                        user_agent=f"FLAC-Verifier/{update_info.get('current_version', '3.0.0')}",
                        max_bytes=MAX_INSTALLER_BYTES,
                        on_chunk=_on_winhttp_chunk,
                    )
                fh.flush()
                os.fsync(fh.fileno())

        _stream_into_file()
    except Exception as exc:
        _safe_unlink(target_path)
        return {"ok": False, "error": f"Download failed ({type(exc).__name__}: {exc})"}

    actual_sha = hasher.hexdigest().lower()
    if not hmac.compare_digest(actual_sha, expected_sha):
        _safe_unlink(target_path)
        return {
            "ok": False,
            "error": (
                f"SHA-256 verification failed (expected {expected_sha[:12]}…, "
                f"got {actual_sha[:12]}…); file deleted"
            ),
        }

    return {
        "ok": True,
        "installer_path": target_path,
        "sha256": actual_sha,
        "bytes": downloaded,
    }


def _safe_unlink(path: str) -> None:
    try:
        if path and os.path.exists(path):
            os.unlink(path)
    except OSError:
        pass


def build_silent_installer_command(installer_path: str) -> list[str]:
    """Returns the standard silent per-user Inno Setup upgrade command."""
    return [
        installer_path,
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/CLOSEAPPLICATIONS",
        "/SP-",
    ]


def _build_windows_wait_and_launch_command(installer_path: str, wait_pid: int) -> list[str]:
    """Builds a hidden PowerShell wrapper that waits for `wait_pid` to exit before
    launching the silent Inno Setup installer, avoiding file-lock / WM_CLOSE races."""
    ps_path = str(installer_path).replace("'", "''")
    args = build_silent_installer_command(installer_path)[1:]
    ps_args = ",".join("'" + a.replace("'", "''") + "'" for a in args)
    script = (
        f"Wait-Process -Id {int(wait_pid)} -Timeout 25 -ErrorAction SilentlyContinue; "
        f"Start-Sleep -Milliseconds 350; "
        f"Start-Process -FilePath '{ps_path}' -ArgumentList @({ps_args})"
    )
    return [
        "powershell.exe",
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        script,
    ]


def launch_installer(
    installer_path: str,
    *,
    wait_pid: int | None = None,
    launcher: Callable[..., Any] = subprocess.Popen,
) -> dict[str, Any]:
    """Launches a verified Inno Setup installer detached from the current app.

    When `wait_pid` is given on Windows, waits cleanly for the running app PID
    to exit before launching the silent installer so Inno Setup never collides
    with `pywebview`'s WinForms shutdown (`WM_CLOSE` / file locks).
    """
    if not installer_path or not os.path.isfile(installer_path):
        return {"ok": False, "error": "Verified installer executable not found"}
    direct_cmd = build_silent_installer_command(installer_path)
    use_wait_helper = os.name == "nt" and isinstance(wait_pid, int) and wait_pid > 0
    cmd = (
        _build_windows_wait_and_launch_command(installer_path, wait_pid)
        if use_wait_helper
        else direct_cmd
    )
    kwargs: dict[str, Any] = {"close_fds": True}
    if os.name == "nt":
        detached = getattr(subprocess, "DETACHED_PROCESS", 0x00000008)
        new_group = getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0x00000200)
        no_window = getattr(subprocess, "CREATE_NO_WINDOW", 0x08000000)
        kwargs["creationflags"] = (
            (detached | new_group | no_window) if use_wait_helper else (detached | new_group)
        )
    try:
        launcher(cmd, **kwargs)
        return {"ok": True, "command": cmd, "installer_command": direct_cmd}
    except OSError:
        if use_wait_helper:
            try:
                fallback_kw = dict(kwargs)
                if os.name == "nt":
                    detached = getattr(subprocess, "DETACHED_PROCESS", 0x00000008)
                    new_group = getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0x00000200)
                    fallback_kw["creationflags"] = detached | new_group
                launcher(direct_cmd, **fallback_kw)
                return {"ok": True, "command": direct_cmd, "installer_command": direct_cmd}
            except Exception as exc:
                return {"ok": False, "error": f"Could not launch installer ({type(exc).__name__}: {exc})"}
        return {"ok": False, "error": "Could not launch installer"}
    except Exception as exc:
        return {"ok": False, "error": f"Could not launch installer ({type(exc).__name__}: {exc})"}


# ─── Release build helpers (`latest.json` + `SHA256SUMS`) ────────────────────

def generate_release_manifest(
    version: str,
    *,
    installer_path: str | None = None,
    portable_zip_path: str | None = None,
    notes: str = "",
) -> dict[str, Any]:
    """Builds a verified `latest.json` dictionary from local build artefacts."""
    clean_ver = str(version).strip().lstrip("v")
    parse_semver(clean_ver)
    tag = f"v{clean_ver}"
    dl_base = f"{RELEASES_BASE_URL}/download/{tag}"

    def _entry(path: str | None) -> dict[str, Any] | None:
        if not path or not os.path.isfile(path):
            return None
        fname = os.path.basename(path)
        return {
            "filename": fname,
            "url": f"{dl_base}/{fname}",
            "sha256": compute_file_sha256(path),
            "size": int(os.path.getsize(path)),
        }

    return {
        "version": clean_ver,
        "tag": tag,
        "published_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "release_url": f"{RELEASES_BASE_URL}/tag/{tag}",
        "notes": notes,
        "installer": _entry(installer_path),
        "portable": _entry(portable_zip_path),
    }


def write_release_metadata(
    out_dir: str,
    version: str,
    *,
    installer_path: str | None = None,
    portable_zip_path: str | None = None,
    notes: str = "",
) -> dict[str, str]:
    """Writes `latest.json` and `SHA256SUMS_<version>.txt` into `out_dir`."""
    os.makedirs(out_dir, exist_ok=True)
    manifest = generate_release_manifest(
        version,
        installer_path=installer_path,
        portable_zip_path=portable_zip_path,
        notes=notes,
    )
    latest_path = os.path.join(out_dir, "latest.json")
    with open(latest_path, "w", encoding="utf-8", newline="\n") as fh:
        json.dump(manifest, fh, indent=2)
        fh.write("\n")

    sums_lines: list[str] = []
    for key in ("installer", "portable"):
        entry = manifest.get(key)
        if isinstance(entry, dict):
            sums_lines.append(f"{entry['sha256']}  {entry['filename']}")
    sums_path = os.path.join(out_dir, f"SHA256SUMS_{manifest['version']}.txt")
    with open(sums_path, "w", encoding="utf-8", newline="\n") as fh:
        fh.write("\n".join(sums_lines) + ("\n" if sums_lines else ""))

    return {"latest_json": latest_path, "sha256sums": sums_path}
