# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright (C) 2026 FLAC VERIFIER Contributors
"""Headless unit tests for the v3 desktop shell & Python-JS API (`gui_v3.py`)."""
from __future__ import annotations

import base64
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest import mock

from PIL import Image
import soundfile as sf

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if ROOT not in sys.path:
    sys.path.insert(0, ROOT)
sys.path.insert(0, os.path.join(ROOT, "tests"))

import covers
import fixtures as fx
import gui_v3
import library_db as ldb
import motor_flac
import scan_manager as sm


def _wsgi_get(app, path: str) -> tuple[str, dict[str, str], bytes]:
    captured: list = []

    def start_response(status, headers, _exc=None):
        captured.append((status, {k.lower(): v for k, v in headers}))

    environ = {
        "REQUEST_METHOD": "GET",
        "PATH_INFO": path,
        "QUERY_STRING": "",
        "SERVER_NAME": "127.0.0.1",
        "SERVER_PORT": "80",
        "wsgi.version": (1, 0),
        "wsgi.url_scheme": "http",
        "wsgi.input": io.BytesIO(b""),
        "wsgi.errors": io.StringIO(),
        "wsgi.multithread": False,
        "wsgi.multiprocess": False,
        "wsgi.run_once": False,
    }
    result = app(environ, start_response)
    try:
        body = b"".join(result)
    finally:
        if hasattr(result, "close"):
            result.close()
    status, headers = captured[0]
    return status, headers, body


class TestGuiV3Headless(unittest.TestCase):

    def setUp(self) -> None:
        self.tmp = tempfile.mkdtemp(prefix="flac_v3_gui_")
        self.data_dir = os.path.join(self.tmp, "data")
        self.covers_dir = os.path.join(self.data_dir, "covers")
        self.specs_dir = os.path.join(self.data_dir, "specs")
        self.db = ldb.LibraryDB(os.path.join(self.data_dir, "library.db"))
        self.events: list[dict] = []
        self.scanner = sm.ScanManager(
            self.db,
            engine_version=motor_flac.ENGINE_VERSION,
            covers_dir=self.covers_dir,
        )
        self.api = gui_v3.FlacVerifierApi(
            self.db,
            self.scanner,
            data_dir=self.data_dir,
            covers_dir=self.covers_dir,
            specs_dir=self.specs_dir,
            event_sink=self.events.append,
        )

    def tearDown(self) -> None:
        self.scanner.shutdown()
        self.db.close()
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_degrades_gracefully_without_pywebview(self) -> None:
        code = (
            "import sys\n"
            "sys.modules['webview'] = None\n"
            "import gui_v3\n"
            "assert gui_v3.WEBVIEW_OK is False\n"
            "rc = gui_v3.main()\n"
            "assert rc == 1, rc\n"
            "print('DEGRADED_OK')\n"
        )
        proc = subprocess.run(
            [sys.executable, "-c", code],
            cwd=ROOT,
            capture_output=True,
            text=True,
            encoding="utf-8",
            timeout=60,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("pywebview", proc.stdout.lower())
        self.assertIn("DEGRADED_OK", proc.stdout)

    def test_no_engine_analysis_logic_redefined(self) -> None:
        forbidden = (
            "verify_signature", "verify_metadata", "verify_md5",
            "analyze_bit_depth", "analyze_spectrum", "detect_clipping",
            "calculate_dr", "calculate_score", "analyze_file_data",
        )
        for name in forbidden:
            self.assertNotIn(name, vars(gui_v3))

    def test_settings_persistence_and_theme_toggle(self) -> None:
        saved = gui_v3.save_v3_settings(
            {
                "theme": "light",
                "workers": 4,
                "pdf_dest_mode": "custom",
                "custom_pdf_dir": "D:\\Reports",
                "offline_mode": True,
            },
            self.data_dir,
        )
        self.assertEqual(saved["theme"], "light")
        self.assertEqual(saved["workers"], 4)
        self.assertEqual(saved["pdf_dest_mode"], "custom")
        self.assertTrue(saved["offline_mode"])

        reloaded = gui_v3.load_v3_settings(self.data_dir)
        self.assertEqual(reloaded, saved)

        with mock.patch.object(gui_v3, "apply_dwm_titlebar", return_value=True) as dwm:
            res = self.api.set_theme("dark")
        self.assertTrue(res["ok"])
        self.assertEqual(res["theme"], "dark")
        dwm.assert_called_once_with("dark")

    def test_api_bootstrap_queries_review_spectrogram_and_export(self) -> None:
        alb_dir = os.path.join(self.tmp, "Music", "TestAlbum")
        os.makedirs(alb_dir, exist_ok=True)
        flac1 = os.path.join(alb_dir, "01 - Clean.flac")
        flac2 = os.path.join(alb_dir, "02 - Upscaled.flac")
        sf.write(flac1, fx.full_band_noise(sr=44100, dur=1.2, seed=1), 44100, subtype="PCM_16")
        sf.write(
            flac2,
            fx.brickwall(fx.full_band_noise(sr=44100, dur=1.2, seed=2), 44100, 16000),
            44100,
            subtype="PCM_16",
        )

        root = self.db.add_root(os.path.join(self.tmp, "Music"), label="Music")
        alb = self.db.upsert_album_results(
            alb_dir,
            [
                {
                    "archivo": "01 - Clean.flac",
                    "ruta": flac1,
                    "meta": {"sample_rate": 44100, "bits_per_sample": 16, "canales": 2},
                    "md5": {"estado": "match"},
                    "dr": 12.0,
                    "bdi": {"aplica": False},
                    "esp": {"techo_hz": 21400.0, "nyquist": 22050},
                    "score": 0.98,
                    "veredicto": "GENUINE LOSSLESS",
                    "problemas": [],
                    "notes": ["Full Red Book bandwidth verified"],
                },
                {
                    "archivo": "02 - Upscaled.flac",
                    "ruta": flac2,
                    "meta": {"sample_rate": 44100, "bits_per_sample": 16, "canales": 2},
                    "md5": {"estado": "match"},
                    "dr": 8.0,
                    "bdi": {"aplica": False},
                    "esp": {
                        "techo_hz": 16000.0,
                        "nyquist": 22050,
                        "corte_artificial": True,
                        "frecuencia_corte": 16000.0,
                        "mdct_lattice_detected": True,
                        "mdct_lattice_family": "PQMF-576 (MP3)",
                        "mdct_lattice_snr": 22.1,
                    },
                    "score": 0.16,
                    "veredicto": "PROBABLE UPSCALE",
                    "problemas": ["PQMF-576 (MP3) quantization lattice detected"],
                    "notes": [],
                },
            ],
            "17.1",  # simulate older engine to test outdated banner payload
            root_id=root["id"],
            read_tags=False,
        )

        boot = self.api.bootstrap()
        self.assertTrue(boot["ok"])
        self.assertEqual(boot["counts"]["albums"], 1)
        self.assertEqual(boot["counts"]["needs_review"], 1)
        self.assertEqual(boot["outdated"]["total_outdated"], 1)

        albs = self.api.get_albums()
        self.assertEqual(len(albs["albums"]), 1)
        self.assertEqual(albs["pill_counts"]["bad"], 1)

        detail = self.api.get_album_detail(alb["id"])
        self.assertTrue(detail["ok"])
        self.assertEqual(len(detail["tracks"]), 2)
        flagged_id = detail["tracks"][1]["id"]

        # Real interactive Canvas spectrogram payload on demand (720x320)
        spec = self.api.get_spectrogram(flac2, track_id=flagged_id)
        self.assertTrue(spec["ok"])
        self.assertEqual(
            len(base64.b64decode(spec["grid_b64"])),
            gui_v3.sb.GRID_WIDTH * gui_v3.sb.GRID_HEIGHT,
        )
        self.assertTrue(any(m["kind"] == "lattice" for m in spec["markers"]))

        # Mark reviewed updates counts
        rev = self.api.set_track_reviewed(flagged_id, True, "Confirmed MP3 stem")
        self.assertTrue(rev["ok"])
        self.assertTrue(rev["track"]["reviewed"])
        self.assertEqual(rev["counts"]["needs_review"], 0)
        self.assertEqual(rev["counts"]["reviewed"], 1)

        # Export CSV
        csv_path = os.path.join(self.tmp, "out.csv")
        exp = self.api.export_tracks(fmt="csv", dest_path=csv_path)
        self.assertTrue(exp["ok"])
        self.assertEqual(exp["count"], 2)
        self.assertTrue(os.path.isfile(csv_path))

    def test_extract_dropped_paths_deduplicates_and_validates(self) -> None:
        existing = os.path.join(self.tmp, "dropped.flac")
        open(existing, "wb").close()
        event = {
            "dataTransfer": {
                "files": [
                    {"pywebviewFullPath": existing},
                    {"pywebviewFullPath": existing.lower() if os.name == "nt" else existing},
                    {"pywebviewFullPath": os.path.join(self.tmp, "missing.flac")},
                ]
            }
        }
        paths = gui_v3._extract_dropped_paths(event)
        self.assertEqual(paths, [ldb.normalize_path(existing)])

    @unittest.skipUnless(gui_v3.BOTTLE_OK, "bottle not installed")
    def test_local_wsgi_app_serves_ui_assets_and_webp_covers(self) -> None:
        buf = io.BytesIO()
        Image.new("RGB", (320, 320), (36, 118, 129)).save(buf, format="PNG")
        digest = covers.cache_cover_bytes(buf.getvalue(), cache_dir=self.covers_dir)
        self.assertIsNotNone(digest)

        app = gui_v3.create_ui_app(ui_dir=gui_v3.UI_DIR, covers_dir=self.covers_dir)

        for route in ("/", "/styles.css", "/app.js", "/covers.js", "/spectrogram.js"):
            status, _headers, body = _wsgi_get(app, route)
            self.assertTrue(status.startswith("200"), f"{route} -> {status}")
            self.assertGreater(len(body), 100)

        status, headers, body = _wsgi_get(app, f"/covers/{digest}.webp")
        self.assertTrue(status.startswith("200"), status)
        self.assertEqual(headers.get("content-type"), "image/webp")
        self.assertGreater(len(body), 50)

        # Unknown or traversal cover hash safely returns 404.
        status_404, _, _ = _wsgi_get(app, "/covers/deadbeef00000000.webp")
        self.assertTrue(status_404.startswith("404"))

    def test_add_library_folder_options_albums_view_and_spectrogram_request_id(self) -> None:
        root_dir = os.path.join(self.tmp, "ConfiguredRoot")
        alb_dir = os.path.join(root_dir, "AlbumOne")
        custom_pdf = os.path.join(self.tmp, "PdfOut")
        os.makedirs(alb_dir, exist_ok=True)
        flac = os.path.join(alb_dir, "01 - Track.flac")
        sf.write(flac, fx.full_band_noise(sr=44100, dur=1.0, seed=4), 44100, subtype="PCM_16")

        # Persisting albums_view ("list" / "grid") round-trips cleanly.
        pref = self.api.save_preferences({"albums_view": "list", "workers": 4})
        self.assertTrue(pref["ok"])
        self.assertEqual(pref["settings"]["albums_view"], "list")
        self.assertEqual(gui_v3.load_v3_settings(self.data_dir)["albums_view"], "list")

        # add_library_folder forwards modal options to scanner and persists them.
        with mock.patch.object(
            self.scanner,
            "enqueue_root_scan",
            return_value={"queued": 1, "skipped": 0, "discovered": 1},
        ) as enq:
            res = self.api.add_library_folder(
                root_dir,
                {
                    "workers": 2,
                    "pdf": True,
                    "pdf_dest_mode": "custom",
                    "custom_pdf_dir": custom_pdf,
                    "no_cache": True,
                },
            )
        self.assertTrue(res["ok"], res)
        enq.assert_called_once()
        _, kwargs = enq.call_args
        self.assertEqual(kwargs["workers"], 2)
        self.assertTrue(kwargs["pdf"])
        self.assertEqual(kwargs["pdf_dest_mode"], "custom")
        self.assertEqual(kwargs["custom_pdf_dir"], custom_pdf)
        self.assertTrue(kwargs["no_cache"])
        reloaded = gui_v3.load_v3_settings(self.data_dir)
        self.assertEqual(reloaded["workers"], 2)
        self.assertTrue(reloaded["library_pdf"])
        self.assertEqual(reloaded["pdf_dest_mode"], "custom")
        self.assertEqual(reloaded["custom_pdf_dir"], custom_pdf)

        # Spectrogram request returns matching request_id for stale-response discarding.
        spec = self.api.get_spectrogram(flac, request_id=42)
        self.assertTrue(spec["ok"])
        self.assertEqual(spec["request_id"], 42)

        # Albums sort preference round-trips and get_albums accepts sort_by/sort_desc.
        sp = self.api.save_preferences({"albums_sort": "format", "albums_sort_desc": True})
        self.assertTrue(sp["ok"])
        self.assertEqual(sp["settings"]["albums_sort"], "format")
        self.assertTrue(sp["settings"]["albums_sort_desc"])
        albs = self.api.get_albums(sort_by="format", sort_desc=True)
        self.assertTrue(albs["ok"])

        # Prefetch queues cleanly when idle.
        pf = self.api.prefetch_spectrogram(flac)
        self.assertTrue(pf["ok"])
        self.assertTrue(pf["queued"])

    def test_spectrogram_markers_hires_attribution_and_analog_suppression(self) -> None:
        """Engine 17.3: spectrogram markers label 48->96 kHz cut-offs as Source Nyquist
        (not Codec cut-off) and suppress CD-limit warnings on genuine analog Hi-Res."""
        import spectrogram_bridge as sb

        res_48_in_96 = {
            "meta": {"sample_rate": 96000, "bits_per_sample": 24},
            "veredicto": "PROBABLE UPSCALE",
            "esp": {
                "nyquist": 48000,
                "techo_hz": 23930,
                "corte_artificial": True,
                "frecuencia_corte": 23930,
                "muro_brickwall_nyquist": True,
                "finding_codes": ["nyquist_brickwall", "hires_upscale_cutoff"],
            },
        }
        markers_up = sb.extract_forensic_markers(res_48_in_96)
        cutoff_labels = [m["label"] for m in markers_up if m["kind"] == "cutoff"]
        self.assertEqual(cutoff_labels, ["Source Nyquist cut-off 23.93 kHz"])

        res_analog_96 = {
            "meta": {"sample_rate": 96000, "bits_per_sample": 24},
            "veredicto": "GENUINE LOSSLESS",
            "esp": {
                "nyquist": 48000,
                "techo_hz": 21600,
                "rolloff_analogico_genuino": True,
                "muro_brickwall_nyquist": False,
                "corte_artificial": False,
            },
        }
        markers_ok = sb.extract_forensic_markers(res_analog_96)
        self.assertFalse(any(m["kind"] == "hires_ceiling" for m in markers_ok), markers_ok)

    def test_startup_view_quick_drop_persistence_and_post_scan_pdf_event(self) -> None:
        # Default startup_view is "auto"; valid choices persist and invalid ones are ignored.
        self.assertEqual(gui_v3.load_v3_settings(self.data_dir)["startup_view"], "auto")
        self.api.save_preferences({"startup_view": "drop"})
        self.assertEqual(gui_v3.load_v3_settings(self.data_dir)["startup_view"], "drop")
        self.api.save_preferences({"startup_view": "invalid_mode"})
        self.assertEqual(gui_v3.load_v3_settings(self.data_dir)["startup_view"], "drop")
        self.api.save_preferences({"startup_view": "albums"})
        self.assertEqual(gui_v3.load_v3_settings(self.data_dir)["startup_view"], "albums")

        # start_quick_drop persists PDF destination, custom folder, workers, and toggle.
        alb_dir = os.path.join(self.tmp, "QdPersist")
        out_dir = os.path.join(self.tmp, "QdPdfOut")
        os.makedirs(alb_dir, exist_ok=True)
        flac = os.path.join(alb_dir, "01.flac")
        sf.write(flac, fx.full_band_noise(sr=44100, dur=1.0, seed=7), 44100, subtype="PCM_16")

        with mock.patch.object(
            self.scanner,
            "start_quick_drop",
            return_value={"target_path": alb_dir, "album_count": 1, "pdf": False, "pdf_dest_mode": "custom"},
        ):
            started = self.api.start_quick_drop(
                alb_dir,
                pdf=False,
                pdf_dest_mode="custom",
                custom_pdf_dir=out_dir,
                workers=4,
            )
        self.assertTrue(started["ok"])
        reloaded = gui_v3.load_v3_settings(self.data_dir)
        self.assertEqual(reloaded["workers"], 4)
        self.assertEqual(reloaded["pdf_dest_mode"], "custom")
        self.assertEqual(reloaded["custom_pdf_dir"], out_dir)
        self.assertFalse(reloaded["quick_drop_pdf"])

        # Post-scan generate_quick_drop_pdf pushes `quick_drop_pdf_done` event.
        import threading

        done_ev = threading.Event()
        captured: list[dict] = []

        def _sink(ev: dict) -> None:
            captured.append(ev)
            if ev.get("event") == "quick_drop_pdf_done":
                done_ev.set()

        self.api._event_sink = _sink
        fake_pdf = os.path.join(out_dir, "QdPersist_flac_verifier_report.pdf")
        with mock.patch.object(
            self.scanner,
            "generate_quick_drop_pdf",
            return_value={"ok": True, "pdf_path": fake_pdf, "pdf_paths": [fake_pdf], "warnings": []},
        ):
            res = self.api.generate_quick_drop_pdf("custom", out_dir)
            self.assertTrue(res["ok"])
            self.assertTrue(done_ev.wait(timeout=5.0))
        pdf_ev = next(e for e in captured if e.get("event") == "quick_drop_pdf_done")
        self.assertTrue(pdf_ev["ok"])
        self.assertEqual(pdf_ev["pdf_path"], fake_pdf)

    def test_offline_spectrogram_via_api_persists_and_reuses_db_spec_cache(self) -> None:
        alb_dir = os.path.join(self.tmp, "OfflineApiAlb")
        os.makedirs(alb_dir, exist_ok=True)
        flac = os.path.join(alb_dir, "01 - Offline.flac")
        sf.write(flac, fx.full_band_noise(sr=44100, dur=1.2, seed=13), 44100, subtype="PCM_16")

        alb = self.db.upsert_album_results(
            alb_dir,
            [{
                "archivo": "01 - Offline.flac",
                "ruta": flac,
                "meta": {"sample_rate": 44100, "bits_per_sample": 16, "canales": 2},
                "md5": {"estado": "match"},
                "dr": 11.0,
                "bdi": {"aplica": False},
                "esp": {"techo_hz": 21400.0, "nyquist": 22050},
                "score": 0.98,
                "veredicto": "GENUINE LOSSLESS",
                "problemas": [],
                "notes": [],
            }],
            motor_flac.ENGINE_VERSION,
            read_tags=False,
        )
        tid = self.db.query_tracks(album_id=alb["id"])[0]["id"]

        online = self.api.get_spectrogram(flac, track_id=tid)
        self.assertTrue(online["ok"], online)
        tr_after = self.db.get_track(tid, include_raw=False)
        self.assertTrue(tr_after["spec_cache_path"] and tr_after["spec_cache_path"].endswith(".specz"))

        # Remove source audio to simulate disconnected drive/SMB share.
        os.unlink(flac)
        offline = self.api.get_spectrogram(flac, track_id=tid)
        self.assertTrue(offline["ok"], offline)
        self.assertTrue(offline.get("offline_cache"))
        self.assertEqual(offline["grid_b64"], online["grid_b64"])

    def test_updater_disabled_on_darwin_and_check_updates_signature_preserved(self) -> None:
        import inspect

        sig = inspect.signature(gui_v3.FlacVerifierApi.check_updates)
        self.assertEqual(list(sig.parameters.keys()), ["self", "force"])
        self.assertIs(sig.parameters["force"].default, False)

        with mock.patch.object(gui_v3.sys, "platform", "darwin"), \
             mock.patch.object(gui_v3.updater_mod, "check_for_update") as mocked_check:
            info = self.api.check_updates(force=True)
            inst = self.api.install_update()
        mocked_check.assert_not_called()
        self.assertTrue(info["ok"])
        self.assertFalse(info["available"])
        self.assertEqual(info["skipped"], "unsupported_platform")
        self.assertFalse(inst["ok"])

    def test_remove_album_api_prunes_orphan_covers_and_preserves_disk_files(self) -> None:
        """FlacVerifierApi.remove_album removes Quick Drop and root albums from the
        index, prunes orphaned cached covers, and never deletes audio files on disk."""
        qd_dir = os.path.join(self.tmp, "QuickDropSingle")
        root_dir = os.path.join(self.tmp, "LibraryRoot")
        root_alb_dir = os.path.join(root_dir, "RootAlbum")
        os.makedirs(qd_dir, exist_ok=True)
        os.makedirs(root_alb_dir, exist_ok=True)
        os.makedirs(self.api.covers_dir, exist_ok=True)

        qd_flac = os.path.join(qd_dir, "01.flac")
        root_flac = os.path.join(root_alb_dir, "01.flac")
        with open(qd_flac, "wb") as fh:
            fh.write(b"fLaC" + b"\x00" * 32)
        with open(root_flac, "wb") as fh:
            fh.write(b"fLaC" + b"\x00" * 32)

        cover_qd_hash = "aa" * 12
        cover_root_hash = "bb" * 12
        cover_qd_path = os.path.join(self.api.covers_dir, f"{cover_qd_hash}.webp")
        cover_root_path = os.path.join(self.api.covers_dir, f"{cover_root_hash}.webp")
        with open(cover_qd_path, "wb") as fh:
            fh.write(b"RIFF\x00\x00\x00\x00WEBP")
        with open(cover_root_path, "wb") as fh:
            fh.write(b"RIFF\x00\x00\x00\x00WEBP")

        root = self.api.db.add_root(root_dir, label="Studio NAS")
        qd_res = {
            "archivo": qd_flac,
            "veredicto": "GENUINE LOSSLESS",
            "puntuacion": 0.94,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16, "duracion": 120.0},
            "esp": {"techo_hz": 22050},
            "bdi": {"aplica": False},
            "md5": {"estado": "match"},
        }
        root_res = {
            "archivo": root_flac,
            "veredicto": "TRANSCODE / FAKE",
            "puntuacion": 0.12,
            "meta": {"sample_rate": 44100, "bits_per_sample": 16, "duracion": 180.0},
            "esp": {"techo_hz": 16000, "corte_artificial": True},
            "bdi": {"aplica": False},
            "md5": {"estado": "match"},
        }
        qd_alb = self.api.db.upsert_album_results(
            qd_dir, [qd_res], "17.3", root_id=None, cover_hash=cover_qd_hash, read_tags=False
        )
        root_alb = self.api.db.upsert_album_results(
            root_alb_dir, [root_res], "17.3", root_id=int(root["id"]), cover_hash=cover_root_hash, read_tags=False
        )
        qd_id = int(qd_alb["id"])
        root_alb_id = int(root_alb["id"])

        # Remove Quick Drop album: prunes its orphan cover, preserves other cover & disk files
        out1 = self.api.remove_album(qd_id)
        self.assertTrue(out1["ok"])
        self.assertEqual(out1["counts"]["albums"], 1)
        self.assertEqual(out1["counts"]["tracks"], 1)
        self.assertFalse(os.path.exists(cover_qd_path))
        self.assertTrue(os.path.isfile(cover_root_path))
        self.assertTrue(os.path.isfile(qd_flac))

        # Remove root-linked album: prunes second cover, keeps root entry & disk files
        out2 = self.api.remove_album(root_alb_id)
        self.assertTrue(out2["ok"])
        self.assertEqual(out2["counts"]["albums"], 0)
        self.assertEqual(out2["counts"]["tracks"], 0)
        self.assertEqual(len(out2["roots"]), 1)
        self.assertEqual(int(out2["roots"][0]["album_count"]), 0)
        self.assertFalse(os.path.exists(cover_root_path))
        self.assertTrue(os.path.isfile(root_flac))

        # Non-existent album id returns ok=False
        out3 = self.api.remove_album(999999)
        self.assertFalse(out3["ok"])

    def test_pywebview_winforms_on_close_guard_prevents_master_keyerror(self) -> None:
        """Repeated FormClosed / WM_CLOSE callbacks never raise KeyError: 'master'."""
        calls: list[str] = []

        class _FakeBrowserView:
            instances: dict[str, object] = {}

            class BrowserForm:
                def __init__(self, uid: str) -> None:
                    self.uid = uid

                def on_close(self, sender, args) -> None:
                    calls.append(self.uid)
                    del _FakeBrowserView.instances[self.uid]

        class _FakeWinFormsModule:
            BrowserView = _FakeBrowserView

        self.assertTrue(gui_v3._patch_pywebview_winforms_close(_FakeWinFormsModule))
        # Patching twice stays idempotent.
        self.assertTrue(gui_v3._patch_pywebview_winforms_close(_FakeWinFormsModule))

        form = _FakeBrowserView.BrowserForm("master")
        _FakeBrowserView.instances["master"] = form

        # Simulate duplicate FormClosed delivery (e.g. Inno Setup WM_CLOSE + window.destroy).
        form.on_close(None, None)
        form.on_close(None, None)
        form.on_close(None, None)

        self.assertEqual(calls, ["master"])
        self.assertNotIn("master", _FakeBrowserView.instances)

    def test_install_update_closes_scanner_and_db_before_launching_installer(self) -> None:
        """install_update shuts down scanner and closes SQLite BEFORE launching
        the installer with wait_pid, then destroys the window cleanly."""
        order: list[str] = []
        captured_launch: list[dict] = []
        done_event = threading.Event()

        class _FakeWindow:
            def destroy(self) -> None:
                order.append("window.destroy")
                done_event.set()

        fake_installer = os.path.join(self.tmp, "FLAC_Verifier_Setup_3.0.2-win64.exe")
        with open(fake_installer, "wb") as fh:
            fh.write(b"MZ")

        self.api.attach_window(_FakeWindow())
        self.api._update_info = {
            "ok": True,
            "available": True,
            "version": "3.0.2",
            "is_portable": False,
            "installer": {"url": "https://github.com/FraysKosher/flac-verifier/releases/download/v3.0.2/FLAC_Verifier_Setup_3.0.2-win64.exe", "sha256": "a" * 64},
        }

        def _fake_dl(_info, on_progress=None):
            if on_progress:
                on_progress(100, 100)
            return {"ok": True, "installer_path": fake_installer, "sha256": "a" * 64}

        def _fake_launch(path, *, wait_pid=None, **_kw):
            order.append("launch_installer")
            captured_launch.append({"path": path, "wait_pid": wait_pid})
            return {"ok": True}

        with mock.patch.object(gui_v3.sys, "platform", "win32"), \
             mock.patch.object(gui_v3.ldb, "is_portable_mode", return_value=False), \
             mock.patch.object(gui_v3.updater_mod, "download_and_verify_installer", side_effect=_fake_dl), \
             mock.patch.object(gui_v3.updater_mod, "launch_installer", side_effect=_fake_launch), \
             mock.patch.object(gui_v3.time, "sleep", return_value=None), \
             mock.patch.object(self.api.scanner, "shutdown", side_effect=lambda **_kw: order.append("scanner.shutdown")), \
             mock.patch.object(self.api.db, "close", side_effect=lambda: order.append("db.close")):
            res = self.api.install_update()
            self.assertTrue(res["ok"], res)
            self.assertTrue(done_event.wait(timeout=5.0), "updater worker did not finish")

        self.assertEqual(
            order,
            ["scanner.shutdown", "db.close", "launch_installer", "window.destroy"],
        )
        self.assertEqual(len(captured_launch), 1)
        self.assertEqual(captured_launch[0]["path"], fake_installer)
        if os.name == "nt":
            self.assertEqual(captured_launch[0]["wait_pid"], os.getpid())


if __name__ == "__main__":
    unittest.main(verbosity=2)
