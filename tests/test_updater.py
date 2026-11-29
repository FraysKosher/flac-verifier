# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright (C) 2026 FLAC VERIFIER Contributors
"""Unit tests for the GitHub Releases auto-updater (`updater.py`, Phase 4)."""
from __future__ import annotations

import hashlib
import io
import json
import os
import shutil
import ssl
import sys
import tempfile
import unittest
from unittest import mock
import urllib.error

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if ROOT not in sys.path:
    sys.path.insert(0, ROOT)

import updater


class _FakeResponse:
    def __init__(self, payload: bytes, headers: dict[str, str] | None = None) -> None:
        self._buf = io.BytesIO(payload)
        self.headers = headers or {"Content-Length": str(len(payload))}

    def read(self, size: int = -1) -> bytes:
        return self._buf.read(size)

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self._buf.close()


class _FakeOpener:
    def __init__(self, responses: dict[str, bytes | Exception]) -> None:
        self._responses = responses

    def open(self, req, timeout: float = 6.0):
        url = req.full_url if hasattr(req, "full_url") else str(req)
        item = self._responses.get(url)
        if item is None:
            raise urllib.error.URLError(f"No fake response for {url}")
        if isinstance(item, Exception):
            raise item
        return _FakeResponse(item)


class TestUpdater(unittest.TestCase):

    def setUp(self) -> None:
        self.tmp = tempfile.mkdtemp(prefix="flac_v3_updater_")

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_semver_parsing_and_comparison(self) -> None:
        self.assertTrue(updater.is_newer_version("3.0.1", "3.0.0"))
        self.assertTrue(updater.is_newer_version("v3.1.0", "3.0.9"))
        self.assertTrue(updater.is_newer_version("3.0.0", "3.0.0-rc1"))
        self.assertFalse(updater.is_newer_version("3.0.0", "3.0.0"))
        self.assertFalse(updater.is_newer_version("2.13.2", "3.0.0"))
        self.assertFalse(updater.is_newer_version("not-a-version", "3.0.0"))

    def test_strict_https_and_host_allowlist(self) -> None:
        valid_urls = [
            "https://github.com/FraysKosher/flac-verifier/releases/latest/download/latest.json",
            "https://github.com/FraysKosher/flac-verifier/releases/download/v3.0.1/FLAC_Verifier_Setup_3.0.1-win64.exe",
            "https://objects.githubusercontent.com/github-production-release-asset/12345",
            "https://release-assets.githubusercontent.com/assets/installer.exe",
        ]
        for url in valid_urls:
            self.assertEqual(updater.validate_release_url(url), url)

        invalid_urls = [
            "http://github.com/FraysKosher/flac-verifier/releases/latest/download/latest.json",
            "https://github.com/other-user/flac-verifier/releases/latest/download/latest.json",
            "https://evil.example.com/FLAC_Verifier_Setup.exe",
            "file:///C:/Windows/System32/cmd.exe",
            "",
        ]
        for bad in invalid_urls:
            with self.subTest(url=bad):
                with self.assertRaises(ValueError):
                    updater.validate_release_url(bad)

    def test_offline_mode_and_timeout_handling(self) -> None:
        self.assertGreaterEqual(updater.DEFAULT_TIMEOUT_SECONDS, 12.0)

        offline = updater.check_for_update("3.0.0", offline_mode=True, portable=False)
        self.assertTrue(offline["ok"])
        self.assertFalse(offline["available"])
        self.assertTrue(offline["skipped"])

        opener = _FakeOpener({updater.LATEST_JSON_URL: TimeoutError("timed out")})
        timed_out = updater.check_for_update("3.0.0", opener=opener, portable=False)
        self.assertFalse(timed_out["ok"])
        self.assertFalse(timed_out["available"])
        self.assertIn("timed out", timed_out["error"].lower())

        # TimeoutError wrapped inside URLError.reason must also report a clean timeout.
        wrapped_to = _FakeOpener({
            updater.LATEST_JSON_URL: urllib.error.URLError(TimeoutError("The read operation timed out"))
        })
        res_wrapped_to = updater.check_for_update("3.0.0", opener=wrapped_to, portable=False)
        self.assertFalse(res_wrapped_to["ok"])
        self.assertIn("timed out", res_wrapped_to["error"].lower())

        # SSL and network errors include a concise readable reason without raw tracebacks.
        ssl_err = _FakeOpener({
            updater.LATEST_JSON_URL: urllib.error.URLError(
                ssl.SSLCertVerificationError(1, "certificate verify failed")
            )
        })
        res_ssl = updater.check_for_update("3.0.0", opener=ssl_err, portable=False)
        self.assertFalse(res_ssl["ok"])
        self.assertIn("TLS/SSL", res_ssl["error"])
        self.assertIn("certificate verify failed", res_ssl["error"])

        net_err = _FakeOpener({
            updater.LATEST_JSON_URL: urllib.error.URLError(OSError("[Errno 11001] getaddrinfo failed"))
        })
        res_net = updater.check_for_update("3.0.0", opener=net_err, portable=False)
        self.assertFalse(res_net["ok"])
        self.assertIn("getaddrinfo failed", res_net["error"])
        self.assertNotIn("Errno 11001", res_net["error"])

    def test_latest_json_404_falls_back_to_github_api_cleanly(self) -> None:
        http_404 = urllib.error.HTTPError(
            updater.LATEST_JSON_URL, 404, "Not Found", hdrs=None, fp=None
        )
        # 1) Older release tag on GitHub API -> friendly up-to-date response (no raw 404 error).
        api_older = json.dumps({
            "tag_name": "v2.13.2",
            "html_url": "https://github.com/FraysKosher/flac-verifier/releases/tag/v2.13.2",
        }).encode("utf-8")
        opener_same = _FakeOpener({
            updater.LATEST_JSON_URL: http_404,
            updater.GITHUB_API_LATEST_URL: api_older,
        })
        res_same = updater.check_for_update("3.0.0", opener=opener_same, portable=False)
        self.assertTrue(res_same["ok"], res_same)
        self.assertFalse(res_same["available"])
        self.assertIn("up to date", res_same.get("message", "").lower())
        self.assertNotIn("HTTPError", json.dumps(res_same))

        # 2) Newer release tag without latest.json -> marks available as manual/portable release link.
        api_newer = json.dumps({
            "tag_name": "v3.1.0",
            "name": "FLAC VERIFIER 3.1.0",
            "html_url": "https://github.com/FraysKosher/flac-verifier/releases/tag/v3.1.0",
        }).encode("utf-8")
        opener_newer = _FakeOpener({
            updater.LATEST_JSON_URL: http_404,
            updater.GITHUB_API_LATEST_URL: api_newer,
        })
        res_newer = updater.check_for_update("3.0.0", opener=opener_newer, portable=False)
        self.assertTrue(res_newer["ok"], res_newer)
        self.assertTrue(res_newer["available"])
        self.assertEqual(res_newer["version"], "3.1.0")
        self.assertTrue(res_newer["is_portable"])
        self.assertIsNone(res_newer["installer"])

        # 3) Both latest.json and API return 404 -> friendly up-to-date message.
        api_404 = urllib.error.HTTPError(
            updater.GITHUB_API_LATEST_URL, 404, "Not Found", hdrs=None, fp=None
        )
        opener_none = _FakeOpener({
            updater.LATEST_JSON_URL: http_404,
            updater.GITHUB_API_LATEST_URL: api_404,
        })
        res_none = updater.check_for_update("3.0.0", opener=opener_none, portable=False)
        self.assertTrue(res_none["ok"], res_none)
        self.assertFalse(res_none["available"])
        self.assertIn("up to date", res_none.get("message", "").lower())

    def test_check_download_and_sha256_verification_pass_and_fail(self) -> None:
        installer_bytes = b"MZ-fake-inno-setup-installer-payload" * 100
        good_sha = hashlib.sha256(installer_bytes).hexdigest()
        bad_sha = "0" * 64
        dl_url = "https://github.com/FraysKosher/flac-verifier/releases/download/v3.1.0/FLAC_Verifier_Setup_3.1.0-win64.exe"
        zip_url = "https://github.com/FraysKosher/flac-verifier/releases/download/v3.1.0/FLAC_Verifier_3.1.0-win64-portable.zip"

        manifest_ok = json.dumps({
            "version": "3.1.0",
            "tag": "v3.1.0",
            "notes": "Faster library scanning",
            "installer": {
                "filename": "FLAC_Verifier_Setup_3.1.0-win64.exe",
                "url": dl_url,
                "sha256": good_sha,
                "size": len(installer_bytes),
            },
            "portable": {
                "filename": "FLAC_Verifier_3.1.0-win64-portable.zip",
                "url": zip_url,
                "sha256": good_sha,
                "size": len(installer_bytes),
            },
        }).encode("utf-8")

        opener = _FakeOpener({
            updater.LATEST_JSON_URL: manifest_ok,
            dl_url: installer_bytes,
        })

        # Installed mode detects available update.
        info = updater.check_for_update("3.0.0", portable=False, opener=opener)
        self.assertTrue(info["ok"])
        self.assertTrue(info["available"])
        self.assertFalse(info["is_portable"])
        self.assertEqual(info["version"], "3.1.0")

        # Portable mode also detects available update and marks is_portable=True.
        info_port = updater.check_for_update("3.0.0", portable=True, opener=opener)
        self.assertTrue(info_port["available"])
        self.assertTrue(info_port["is_portable"])

        # Valid SHA-256 download succeeds and invokes progress callback.
        progress_ticks: list[tuple[int, int]] = []
        dl_ok = updater.download_and_verify_installer(
            info,
            dest_dir=self.tmp,
            on_progress=lambda done, total: progress_ticks.append((done, total)),
            opener=opener,
        )
        self.assertTrue(dl_ok["ok"], dl_ok)
        self.assertTrue(os.path.isfile(dl_ok["installer_path"]))
        self.assertEqual(dl_ok["sha256"], good_sha)
        self.assertTrue(progress_ticks)

        # Launching verified installer passes silent Inno Setup flags.
        launched: list[list[str]] = []
        launch_res = updater.launch_installer(
            dl_ok["installer_path"],
            launcher=lambda cmd, **_kw: launched.append(cmd),
        )
        self.assertTrue(launch_res["ok"])
        self.assertIn("/VERYSILENT", launched[0])
        self.assertIn("/NORESTART", launched[0])

        # Tampered SHA-256 MUST fail and delete the downloaded file immediately.
        tampered = dict(info)
        tampered["installer"] = dict(info["installer"], sha256=bad_sha)
        bad_dir = os.path.join(self.tmp, "bad_check")
        dl_bad = updater.download_and_verify_installer(
            tampered, dest_dir=bad_dir, opener=opener
        )
        self.assertFalse(dl_bad["ok"])
        self.assertIn("SHA-256", dl_bad["error"])
        self.assertEqual(os.listdir(bad_dir), [])

    def test_release_metadata_generation_and_iss_script_present(self) -> None:
        setup_path = os.path.join(self.tmp, "FLAC_Verifier_Setup_3.0.0-win64.exe")
        zip_path = os.path.join(self.tmp, "FLAC_Verifier_3.0.0-win64-portable.zip")
        with open(setup_path, "wb") as fh:
            fh.write(b"setup-binary-test")
        with open(zip_path, "wb") as fh:
            fh.write(b"portable-zip-test")

        out = updater.write_release_metadata(
            self.tmp,
            "3.0.0",
            installer_path=setup_path,
            portable_zip_path=zip_path,
            notes="FLAC VERIFIER 3.0.0",
        )
        self.assertTrue(os.path.isfile(out["latest_json"]))
        self.assertTrue(os.path.isfile(out["sha256sums"]))

        with open(out["latest_json"], encoding="utf-8") as fh:
            parsed = updater.parse_manifest(fh.read())
        self.assertEqual(parsed["version"], "3.0.0")
        self.assertEqual(parsed["installer"]["sha256"], updater.compute_file_sha256(setup_path))
        self.assertEqual(parsed["portable"]["sha256"], updater.compute_file_sha256(zip_path))

        # Verify Inno Setup script exists and enforces per-user lowest privileges.
        iss_path = os.path.join(ROOT, "installer", "flac_verifier.iss")
        self.assertTrue(os.path.isfile(iss_path))
        with open(iss_path, encoding="utf-8") as fh:
            iss = fh.read()
        self.assertIn("PrivilegesRequired=lowest", iss)
        self.assertIn("{localappdata}\\Programs\\", iss)
        self.assertIn("portable.flag", iss)

    def test_ssl_verify_failure_falls_back_to_strict_winhttp_for_check_and_download(self) -> None:
        """On Windows, CERTIFICATE_VERIFY_FAILED from OpenSSL triggers the strict
        WinHTTP/Schannel fallback for both manifest checks and installer streaming."""
        installer_bytes = b"MZ" + b"WINHTTP-UPDATE-PAYLOAD" * 4096
        good_sha = hashlib.sha256(installer_bytes).hexdigest()
        dl_url = "https://github.com/FraysKosher/flac-verifier/releases/download/v3.0.2/FLAC_Verifier_Setup_3.0.2-win64.exe"
        manifest_bytes = json.dumps({
            "version": "3.0.2",
            "tag": "v3.0.2",
            "release_url": "https://github.com/FraysKosher/flac-verifier/releases/tag/v3.0.2",
            "installer": {
                "filename": "FLAC_Verifier_Setup_3.0.2-win64.exe",
                "url": dl_url,
                "sha256": good_sha,
                "size": len(installer_bytes),
            },
        }).encode("utf-8")

        ssl_err = urllib.error.URLError(
            ssl.SSLCertVerificationError(1, "[SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed")
        )
        self.assertTrue(updater._is_ssl_cert_verify_error(ssl_err))

        class _FailingSslOpener:
            def open(self, req, timeout=10.0):
                raise ssl_err

        winhttp_calls: list[str] = []

        def _fake_winhttp(url, *, timeout, user_agent, max_bytes, on_chunk=None):
            # Must still enforce strict URL allowlist validation.
            updater.validate_release_url(url)
            winhttp_calls.append(url)
            if url == updater.LATEST_JSON_URL:
                return updater._WinHttpResponse(manifest_bytes, status=200, content_length=len(manifest_bytes))
            if url == dl_url:
                if on_chunk is not None:
                    on_chunk(installer_bytes[:1024], len(installer_bytes))
                    on_chunk(installer_bytes[1024:], len(installer_bytes))
                    return updater._WinHttpResponse(b"", status=200, content_length=len(installer_bytes))
                return updater._WinHttpResponse(installer_bytes, status=200, content_length=len(installer_bytes))
            raise AssertionError(f"Unexpected WinHTTP URL: {url}")

        with mock.patch.object(updater.os, "name", "nt"), \
             mock.patch.object(updater, "_build_opener", return_value=_FailingSslOpener()), \
             mock.patch.object(updater, "_winhttp_strict_fetch", side_effect=_fake_winhttp):
            info = updater.check_for_update("3.0.1", portable=False)
            self.assertTrue(info["ok"], info)
            self.assertTrue(info["available"])
            self.assertEqual(info["version"], "3.0.2")

            ticks: list[tuple[int, int]] = []
            dl = updater.download_and_verify_installer(
                info,
                dest_dir=self.tmp,
                on_progress=lambda done, total: ticks.append((done, total)),
            )
            self.assertTrue(dl["ok"], dl)
            self.assertEqual(dl["sha256"], good_sha)
            self.assertEqual(len(ticks), 2)
            self.assertEqual(ticks[-1], (len(installer_bytes), len(installer_bytes)))

        self.assertEqual(winhttp_calls, [updater.LATEST_JSON_URL, dl_url])

    def test_launch_installer_closeapplications_and_wait_pid_wrapper(self) -> None:
        """Silent installer command includes /CLOSEAPPLICATIONS and supports waiting
        for the current app PID to exit on Windows before launching setup."""
        quoted_dir = os.path.join(self.tmp, "O'Brien Updates")
        os.makedirs(quoted_dir, exist_ok=True)
        fake_setup = os.path.join(quoted_dir, "FLAC_Verifier_Setup_3.0.2-win64.exe")
        with open(fake_setup, "wb") as fh:
            fh.write(b"MZ")

        cmd = updater.build_silent_installer_command(fake_setup)
        self.assertIn("/VERYSILENT", cmd)
        self.assertIn("/SUPPRESSMSGBOXES", cmd)
        self.assertIn("/NORESTART", cmd)
        self.assertIn("/CLOSEAPPLICATIONS", cmd)
        self.assertIn("/SP-", cmd)

        launched: list[tuple[list[str], dict]] = []
        with mock.patch.object(updater.os, "name", "nt"):
            res = updater.launch_installer(
                fake_setup,
                wait_pid=4242,
                launcher=lambda argv, **kw: launched.append((argv, kw)),
            )
        self.assertTrue(res["ok"], res)
        self.assertEqual(len(launched), 1)
        argv, kw = launched[0]
        self.assertEqual(argv[0], "powershell.exe")
        self.assertIn("Wait-Process -Id 4242", argv[-1])
        self.assertIn("O''Brien Updates", argv[-1])
        self.assertIn("/CLOSEAPPLICATIONS", argv[-1])
        self.assertTrue(kw.get("creationflags", 0) & getattr(updater.subprocess, "CREATE_NO_WINDOW", 0x08000000))

        # If powershell.exe is missing (OSError), launch_installer falls back to direct setup.
        fallback_calls: list[list[str]] = []
        def _flaky_launcher(argv, **_kw):
            if argv[0] == "powershell.exe":
                raise FileNotFoundError("powershell.exe not found")
            fallback_calls.append(argv)

        with mock.patch.object(updater.os, "name", "nt"):
            res_fb = updater.launch_installer(fake_setup, wait_pid=4242, launcher=_flaky_launcher)
        self.assertTrue(res_fb["ok"], res_fb)
        self.assertEqual(fallback_calls, [cmd])


if __name__ == "__main__":
    unittest.main(verbosity=2)
