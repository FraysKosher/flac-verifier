"""PDF report per album.

The tests are not satisfied with the file existing: they decompress the PDF
streams and check the TEXT it contains, the number of pages and that every song
appears. PyMuPDF is used only to verify; it is not a dependency of the project.
"""
import base64
import contextlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import unittest
from unittest import mock
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import fixtures as fx

import motor_flac as engine
import informe_pdf as pdf


def _unescape(stream):
    """Resolves the escapes of PDF strings: \\(  \\)  \\\\  and octal \\ddd."""
    def replacement(found):
        body = found.group(1)
        if body[:1] in b"01234567":          # only 0-7 are octal digits
            return bytes([int(body[:3], 8) & 0xFF])
        return body

    return re.sub(rb"\\([0-7]{1,3}|.)", replacement, stream)


def _a_ascii85(raw):
    """Decodes ASCII85 the way PDF's ASCII85Decode does (without delimiters)."""
    end = raw.find(b"~>")
    return base64.a85decode(raw[:end] if end >= 0 else raw, adobe=False,
                            ignorechars=b" \t\r\n\f\v")


def _decode_stream(raw, filters):
    """Applies the filters declared in the object (reportlab uses ASCII85+Flate)."""
    payload = raw
    if b"ASCII85Decode" in filters:
        payload = _a_ascii85(payload)
    if b"FlateDecode" in filters:
        payload = zlib.decompress(payload)
    elif not filters:
        for attempt in (lambda d: zlib.decompress(_a_ascii85(d)),
                        lambda d: zlib.decompress(d),
                        _a_ascii85):
            try:
                return attempt(payload)
            except Exception:
                continue
    return payload


def text_pdf(path):
    """Text contained in the PDF streams, honouring their filters."""
    with open(path, "rb") as f:
        payload = f.read()
    partes = []
    for found in re.finditer(rb"stream\r?\n", payload):
        start = found.end()
        end = payload.find(b"endstream", start)
        if end < 0:
            continue
        # the object dictionary is just before the word 'stream'
        header = payload[max(0, found.start() - 400) : found.start()]
        filters = b" ".join(re.findall(rb"/(ASCII85Decode|FlateDecode)", header))
        try:
            partes.append(_decode_stream(payload[start:end], filters))
        except Exception:
            continue                               # a stream that is not content
    return _unescape(b"".join(partes)).decode("latin-1", "replace")


def pages_pdf(path):
    """Number of pages, read from the PDF page tree."""
    with open(path, "rb") as f:
        payload = f.read()
    counts = re.findall(rb"/Count\s+(\d+)", payload)
    return max(int(c) for c in counts) if counts else 0


def _contrast(foreground, background):
    """WCAG contrast ratio between two #RRGGBB colours."""
    def luminance(colour):
        channels = [int(colour[index:index + 2], 16) / 255 for index in (1, 3, 5)]
        linear = [value / 12.92 if value <= 0.04045
                  else ((value + 0.055) / 1.055) ** 2.4 for value in channels]
        return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]

    first, second = luminance(foreground), luminance(background)
    high, low = max(first, second), min(first, second)
    return (high + 0.05) / (low + 0.05)


def _fitz_available():
    try:
        import fitz                                    # noqa: F401
        return True
    except ImportError:
        return False


def analyze_album(folder, save_png=True):
    return [engine.analyze_file_data(os.path.join(folder, name), "center", None,
                                         save_png)
            for name in sorted(os.listdir(folder))
            if name.lower().endswith(".flac")]


@unittest.skipUnless(pdf.available(), "reportlab not installed")
class test_report_pdf(unittest.TestCase):

    @classmethod
    def setUpClass(cls):
        cls.fx = fx.Fixtures()
        cls.album = cls.fx.subfolder(
            "album", ("ok16", "ok24", "master_cd_20k", "corte_16k", "basura_magic"))

    @classmethod
    def tearDownClass(cls):
        cls.fx.close()

    # ── generation and location ─────────────────────────────────────────────
    def test_generates_report_folder_album(self):
        report = pdf.generate(self.album, analyze_album(self.album))
        self.assertTrue(report["ok"], report.get("error"))
        self.assertEqual(os.path.dirname(report["ruta"]), os.path.abspath(self.album))
        self.assertEqual(os.path.basename(report["ruta"]), pdf.REPORT_NAME)
        with open(report["ruta"], "rb") as f:
            payload = f.read()
        self.assertTrue(payload.startswith(b"%PDF"))
        self.assertGreater(len(payload), 20 * 1024, "the PDF is suspiciously small")

    def test_only_file_saves_pdf_next_to(self):
        path = self.fx["ok16"]
        expected = os.path.join(os.path.dirname(os.path.abspath(path)), pdf.REPORT_NAME)
        self.assertEqual(pdf.report_path(path), expected)
        result = engine.analyze_file_data(path, "center", None, False)
        report = pdf.generate(path, [result])
        self.assertTrue(report["ok"], report.get("error"))
        self.assertEqual(report["ruta"], expected)
        self.assertTrue(os.path.exists(expected))
        os.remove(expected)

    # ── document structure ──────────────────────────────────────────────────
    def test_page_by_song_more_cover_summary(self):
        results = analyze_album(self.album)
        report = pdf.generate(self.album, results)
        self.assertTrue(report["ok"], report.get("error"))
        self.assertEqual(report["paginas"], len(results) + 2)
        self.assertEqual(pages_pdf(report["ruta"]), len(results) + 2)

    def test_text_contains_cover_songs_summary(self):
        results = analyze_album(self.album)
        report = pdf.generate(self.album, results)
        text = text_pdf(report["ruta"])
        self.assertIn("FLAC verification report", text)     # cover page, with an accent
        self.assertIn("Executive summary", text)
        self.assertIn("Overall summary", text)
        self.assertIn("Analysis date", text)
        for result in results:
            with self.subTest(file=result["archivo"]):
                self.assertIn(result["archivo"], text)
        verdicts = {r.get("veredicto") for r in results if r.get("veredicto")}
        self.assertTrue(verdicts)
        for verdict in verdicts:
            self.assertIn(pdf.STYLE_VERDICT[verdict][0], text)

    def test_songs_with_error_appear_marked(self):
        results = analyze_album(self.album)
        self.assertTrue([r for r in results if r.get("error")],
                        "the corrupt fixture should fail")
        report = pdf.generate(self.album, results)
        text = text_pdf(report["ruta"])
        self.assertIn(pdf.STYLE_ERROR[0], text)
        self.assertIn("Could not analyze", text)

    def test_tables_technical_include_data_key(self):
        report = pdf.generate(self.album, analyze_album(self.album))
        text = text_pdf(report["ruta"])
        for label in ("Format", "Duration", "Size", "MD5 integrity", "Clipping",
                         "Dynamic range", "LSB utilization", "Spectral ceiling",
                         "Spectral cut-off", "High/mid ratio", "Nyquist"):
            with self.subTest(label=label):
                self.assertIn(label, text)
        self.assertIn("verified (match)", text)            # MD5 state
        self.assertIn("Detected issues", text)

    # ── print palette ───────────────────────────────────────────────────────
    def test_palette_comes_from_the_design_tokens(self):
        """No hard-coded colours: the report reads the light tokens of theme.py."""
        import theme
        self.assertEqual(pdf.PAPER, theme.color("bg.surface", "light"))
        self.assertEqual(pdf.INK, theme.color("text.primary", "light"))
        self.assertEqual(pdf.RULE, theme.color("border.subtle", "light"))
        for label, text, background, border in (list(pdf.STYLE_VERDICT.values())
                                                + [pdf.STYLE_ERROR]):
            with self.subTest(verdict=label):
                self.assertNotEqual(text.upper(), "#000000",
                                    "pure black text is an anti-pattern")
                self.assertGreaterEqual(_contrast(text, background), 4.5,
                                        "the verdict text is not readable")
                self.assertNotEqual(border, background)

    def test_cover_shows_the_brand_and_the_footer_the_engine_version(self):
        results = analyze_album(self.album)
        report = pdf.generate(self.album, results)
        self.assertTrue(report["ok"], report.get("error"))
        text = text_pdf(report["ruta"])
        self.assertIn("FLAC VERIFIER", text)                       # wordmark
        self.assertIn("Authenticity and lossless verification", text)
        self.assertIn("engine 17.3", text)                         # footer
        self.assertNotEqual(
            pdf.STYLE_VERDICT["PROBABLY LOSSLESS"],
            pdf.STYLE_VERDICT["SUSPICIOUS"],
        )
        self.assertNotIn("Spectral analysis mode:", text)
        self.assertIsNotNone(pdf._logo_image(), "the logo is missing")

    def test_every_style_is_readable_on_paper(self):
        """Small labels need 4.5:1 on paper; large bold text needs 3:1 (DESIGN.md 9)."""
        for name, style in pdf._styles().items():
            colour = style.textColor
            if colour is None:
                continue
            rendered = "#%02X%02X%02X" % (round(colour.red * 255),
                                          round(colour.green * 255),
                                          round(colour.blue * 255))
            bold = "Bold" in (style.fontName or "")
            minimum = 3.0 if (style.fontSize >= 14 and bold) else 4.5
            with self.subTest(style=name, size=style.fontSize):
                self.assertGreaterEqual(
                    _contrast(rendered, pdf.PAPER), minimum,
                    f"{name} ({rendered}) is not readable on the paper")

    def test_missing_spectrogram_says_why(self):
        """Three different reasons must not share one vague message."""
        clean = {"archivo": "ok.flac", "ruta": self.fx["ok16"],
                 "veredicto": "GENUINE LOSSLESS", "score": 0.9, "problemas": [],
                 "evidencias_forenses": [], "meta": {}, "esp": {}, "bdi": {},
                 "md5": {}, "clip": {}}
        broken = {"archivo": "broken.flac", "error": "Not a valid FLAC signature"}
        destination = os.path.join(self.fx.dir, "sin_png.pdf")
        report = pdf.generate(self.album, [clean, broken], destination=destination)
        self.assertTrue(report["ok"], report.get("error"))
        text = text_pdf(destination)
        self.assertIn("not generated (run with the PDF report or --png)", text)
        self.assertIn("the file could not be analyzed", text)
        self.assertIn("No issues detected.", text)
        self.assertIn("Not analyzed: no issues were evaluated.", text)
        # A record that failed is never described as clean.
        self.assertEqual(text.count("No issues detected."), 1)

    def test_clean_track_with_notes_shows_technical_notes_not_detected_issues(self):
        clean_with_notes = {
            "archivo": "piano_interlude.flac",
            "ruta": self.fx["ok16"],
            "veredicto": "PROBABLY LOSSLESS",
            "score": 0.72,
            "problemas": [],
            "notes": ["Acoustic or low-brightness mix: spectral ceiling at 14.0 kHz"],
            "evidencias_forenses": ["Spectral ceiling 14.0 kHz (63% of Nyquist)"],
            "meta": {"sample_rate": 44100, "bits_per_sample": 16, "canales": 2, "duracion": 4.0},
            "esp": {"techo_hz": 14000, "techo_rel_nyquist": 0.635, "clase_corte": "no_cutoff"},
            "bdi": {"aplica": False},
            "md5": {"estado": "match", "calculado": "a" * 32, "almacenado": "a" * 32},
            "clip": {"hay_clipping": False, "runs_clip": 0},
        }
        destination = os.path.join(self.fx.dir, "notes_only.pdf")
        report = pdf.generate(self.album, [clean_with_notes], destination=destination)
        self.assertTrue(report["ok"], report.get("error"))
        text = text_pdf(destination)
        self.assertIn("Technical notes", text)
        self.assertIn("Acoustic or low-brightness mix", text)
        self.assertNotIn("Detected issues", text)
        self.assertNotIn("Forensic evidence", text)

    def test_probably_lossless_badge_differs_from_suspicious(self):
        self.assertNotEqual(
            pdf.STYLE_VERDICT["PROBABLY LOSSLESS"][1:],
            pdf.STYLE_VERDICT["SUSPICIOUS"][1:],
        )

    def test_styles_never_fall_back_to_black(self):
        for name, style in pdf._styles().items():
            colour = style.textColor
            if colour is None:
                continue
            rendered = "#%02X%02X%02X" % (round(colour.red * 255),
                                          round(colour.green * 255),
                                          round(colour.blue * 255))
            with self.subTest(style=name):
                self.assertNotEqual(rendered.upper(), "#000000")

    # ── spectrograms ────────────────────────────────────────────────────────
    def test_report_embeds_spectrograms(self):
        results = analyze_album(self.album, save_png=True)
        with_image = [r for r in results if (r.get("esp") or {}).get("espectrograma")]
        self.assertTrue(with_image)
        report = pdf.generate(self.album, results)
        self.assertTrue(report["ok"], report.get("error"))
        text = text_pdf(report["ruta"])
        self.assertIn("Spectrogram", text)
        # the "no image" notice can only appear in the records with no PNG
        without_png = sum(1 for r in results if not (r.get("esp") or {}).get("espectrograma"))
        self.assertEqual(text.count("no image"), without_png)

    def test_characters_special_xml_path_names_no_break_pdf(self):
        """Dynamic text is XML-escaped before ReportLab parses it."""
        album = "AC & DC - <Live> [Deluxe]"
        result = {
            "archivo": "01. Rock & Roll <Intro> & Outro.flac",
            "ruta": self.fx["ok16"],
            "veredicto": "SUSPICIOUS",
            "score": 0.5,
            "problemas": ["problem <tag> & more"],
            "evidencias_forenses": ["evidence <b> & value"],
            "meta": {"sample_rate": 44100, "bits_per_sample": 16,
                     "canales": 2, "duracion": 2.0},
            "esp": {}, "bdi": {}, "md5": {}, "clip": {},
        }
        destination = os.path.join(self.fx.dir, "special_chars.pdf")
        report = pdf.generate(album, [result], destination=destination)
        self.assertTrue(report["ok"], report.get("error"))
        self.assertTrue(os.path.exists(destination))
        self.assertGreater(os.path.getsize(destination), 4 * 1024)

    @unittest.skipUnless(_fitz_available(), "PyMuPDF not installed")
    def test_generate_direct_sorts_by_index_original(self):
        """The direct API restores track order before writing the pages."""
        import fitz

        base = {"ruta": self.fx["ok16"], "veredicto": "GENUINE LOSSLESS",
                "score": 1.0, "problemas": [], "evidencias_forenses": [],
                "meta": {"sample_rate": 44100, "bits_per_sample": 16,
                         "canales": 2, "duracion": 2.0},
                "esp": {}, "bdi": {}, "md5": {}, "clip": {}}
        desordenados = []
        for index in (2, 0, 1):
            card = dict(base)
            card["archivo"] = f"track_{index}.flac"
            card["indice_original"] = index
            desordenados.append(card)

        destination = os.path.join(self.fx.dir, "orden_directo.pdf")
        report = pdf.generate(self.album, desordenados, destination=destination)
        self.assertTrue(report["ok"], report.get("error"))
        document = fitz.open(destination)
        try:
            self.assertEqual(document.page_count, 5)   # cover + 3 + summary
            for position, index in enumerate((0, 1, 2)):
                text = document[1 + position].get_text()
                self.assertIn(f"track_{index}.flac", text)
        finally:
            document.close()

    def test_images_do_not_inflate_pdf(self):
        """The PNGs are recompressed: the PDF weighs noticeably less than its originals."""
        try:
            import PIL                                     # noqa: F401
            from PIL import Image as _
        except ImportError:
            self.skipTest("Pillow not installed: the original PNG is embedded")
        results = analyze_album(self.album, save_png=True)
        originales = [r["esp"]["espectrograma"] for r in results
                      if (r.get("esp") or {}).get("espectrograma")]
        self.assertTrue(originales)
        png_size = sum(os.path.getsize(r) for r in originales if os.path.exists(r))
        report = pdf.generate(self.album, results)
        self.assertTrue(report["ok"], report.get("error"))
        pdf_size = os.path.getsize(report["ruta"])
        self.assertLess(pdf_size, png_size * 0.6,
                        f"the PDF ({pdf_size/1024:.0f} KB) does not take advantage of the "
                        f"recompression of the PNGs ({png_size/1024:.0f} KB)")

    def test_without_spectrograms_report_generates_equal(self):
        """Without PNGs (for example without matplotlib) the PDF still comes out, with the notice."""
        results = analyze_album(self.album, save_png=False)
        report = pdf.generate(self.album, results)
        self.assertTrue(report["ok"], report.get("error"))
        self.assertGreater(os.path.getsize(report["ruta"]), 8 * 1024)
        text = text_pdf(report["ruta"])
        self.assertIn("Spectrogram", text)
        self.assertIn("(no image:", text)

    def test_image_deleted_after_analysis_no_breaks_report(self):
        results = analyze_album(self.album, save_png=True)
        deleted = 0
        for result in results:
            path = (result.get("esp") or {}).get("espectrograma")
            if path and os.path.exists(path):
                os.remove(path)
                deleted += 1
        self.assertGreater(deleted, 0)
        report = pdf.generate(self.album, results)
        self.assertTrue(report["ok"], report.get("error"))
        self.assertIn("is no longer available", text_pdf(report["ruta"]))

    # ── layout: the record must not overflow its page ───────────────────────
    def _result_with_problems(self, how_many):
        """A real result with a list of long issues."""
        base = [r for r in analyze_album(self.album, save_png=True)
                if (r.get("esp") or {}).get("espectrograma")][0]
        copy = dict(base)
        copy["esp"] = dict(base["esp"])
        copy["problemas"] = [
            f"{i + 1}) declares 24 bits at 44.1 kHz but its high band is cut at "
            f"16.4 kHz: the declared resolution is not backed by the content"
            for i in range(how_many)]
        return copy

    def test_card_with_many_problems_no_overflows_page(self):
        """Before, 12 issues pushed the spectrogram onto the next page
        (the record went from 1 page to 2). The image shrinks so that it fits."""
        clean = self.fx.subfolder("maqueta_larga", ("ok16",))
        destination = os.path.join(clean, "informe_largo.pdf")
        report = pdf.generate(clean, [self._result_with_problems(12)], destination=destination)
        self.assertTrue(report["ok"], report.get("error"))
        # cover + 1 song + summary: if the record overflowed it would be 4
        self.assertEqual(report["paginas"], 3)
        self.assertEqual(pages_pdf(destination), 3)

    def test_card_normal_still_using_image_size_full(self):
        results = analyze_album(self.album, save_png=True)
        report = pdf.generate(self.album, results)
        self.assertEqual(report["paginas"], len(results) + 2)
        self.assertTrue(os.path.exists(report["ruta"]))

    @unittest.skipUnless(_fitz_available(), "PyMuPDF not installed")
    def test_title_image_never_separate_page(self):
        """The symptom that was fixed: a loose image at the top of the next page,
        far from its title."""
        import fitz
        clean = self.fx.subfolder("maqueta_separa", ("ok16",))
        for how_many in (2, 6, 12, 20):
            with self.subTest(problems=how_many):
                destination = os.path.join(clean, f"informe_{how_many}.pdf")
                report = pdf.generate(clean, [self._result_with_problems(how_many)],
                                      destination=destination)
                self.assertTrue(report["ok"], report.get("error"))
                document = fitz.open(destination)
                try:
                    with_title = [i + 1 for i, p in enumerate(document)
                                  if "Spectrogram" in p.get_text()]
                    # The cover now carries the logo, so only the song pages
                    # count for this pairing.
                    with_image = [i + 1 for i, p in enumerate(document)
                                  if i > 0 and any(p.get_image_rects(im[0])
                                                   for im in p.get_images(full=True))]
                    self.assertEqual(with_title, with_image,
                                     "the title and its image ended up on different pages")
                    for i, page in enumerate(document, start=1):
                        for im in page.get_images(full=True):
                            for rect in page.get_image_rects(im[0]):
                                self.assertGreaterEqual(rect.y0, 10 * 2.8346)
                                self.assertLessEqual(rect.y1, (297 - 8) * 2.8346)
                finally:
                    document.close()
                os.remove(destination)

    # ── error handling: it never aborts ─────────────────────────────────────
    def test_without_reportlab_warns_without_generate_nothing(self):
        clean = self.fx.subfolder("album_sin_reportlab", ("ok16",))
        original = pdf.REPORTLAB_OK
        pdf.REPORTLAB_OK = False
        try:
            report = pdf.generate(clean, [{"archivo": "x.flac"}])
            self.assertFalse(report["ok"])
            self.assertIn("reportlab", report["error"])
            self.assertIsNone(report["ruta"])
            self.assertFalse(os.path.exists(pdf.report_path(clean)))
        finally:
            pdf.REPORTLAB_OK = original

    def test_destination_impossible_warns_without_raise(self):
        results = analyze_album(self.album, save_png=False)
        destination = os.path.join(self.fx["ok16"], pdf.REPORT_NAME)   # a file
        report = pdf.generate(self.album, results, destination=destination)
        self.assertFalse(report["ok"])
        self.assertIsNone(report["ruta"])
        self.assertTrue(report["error"])

    def test_without_results_warns(self):
        report = pdf.generate(self.album, [])
        self.assertFalse(report["ok"])
        self.assertIn("there are no results", report["error"].lower())

    def test_failure_generator_no_aborts_analysis(self):
        """The engine turns any issue in the report into a notice."""
        probe = self.fx.subfolder("album_roto", ("ok16",))
        # the report destination is a DIRECTORY: writing into it is bound to fail
        os.makedirs(os.path.join(probe, pdf.REPORT_NAME), exist_ok=True)
        environment = {k: v for k, v in os.environ.items() if k != "PYTHONIOENCODING"}
        p = subprocess.run([sys.executable, fx.CLI], input=f"n\ny\n{probe}\nn\n",
                           cwd=fx.ROOT, capture_output=True, text=True,
                           encoding="utf-8", timeout=900, env=environment)
        self.assertEqual(p.returncode, 0, p.stderr[-1500:])
        self.assertNotIn("Traceback", p.stderr or "")
        self.assertIn("Could not generate the PDF report", p.stdout)
        self.assertIn("Summary: 1", p.stdout.replace("SUMMARY:", "Summary:"))

    # ── integration with the CLIs ───────────────────────────────────────────
    def test_engine_emits_event_report_before_end(self):
        probe = self.fx.subfolder("album_cli", ("ok16", "corte_16k"))
        p = fx.run_engine(probe, extra=("--pdf",))
        events = [json.loads(l) for l in p.stdout.splitlines() if l.strip()]
        tipos = [e["tipo"] for e in events]
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn("informe", tipos)
        self.assertEqual(tipos[-1], "fin")
        self.assertLess(tipos.index("informe"), tipos.index("fin"))
        event = events[tipos.index("informe")]
        self.assertEqual(os.path.dirname(event["ruta"]), os.path.abspath(probe))
        self.assertTrue(os.path.exists(event["ruta"]))
        self.assertEqual(event["paginas"], 4)              # cover + 2 + summary
        # --pdf generates the spectrograms even when --png is not requested
        for result in (e for e in events if e["tipo"] == "resultado"):
            if not result.get("error"):
                self.assertIsNotNone(result["esp"].get("espectrograma"))

    def test_without_pdf_no_emits_event_report(self):
        probe = self.fx.subfolder("album_sin_pdf", ("ok16",))
        p = fx.run_engine(probe)
        tipos = [json.loads(l)["tipo"] for l in p.stdout.splitlines() if l.strip()]
        self.assertNotIn("informe", tipos)
        self.assertFalse(os.path.exists(os.path.join(probe, pdf.REPORT_NAME)))

    def test_cli_interactive_also_generates_report(self):
        probe = self.fx.subfolder("album_interactivo", ("ok16", "ok24"))
        environment = {k: v for k, v in os.environ.items() if k != "PYTHONIOENCODING"}
        p = subprocess.run([sys.executable, fx.CLI], input=f"n\ny\n{probe}\nn\n",
                           cwd=fx.ROOT, capture_output=True, text=True,
                           encoding="utf-8", timeout=900, env=environment)
        self.assertEqual(p.returncode, 0, p.stderr[-1500:])
        self.assertIn("PDF report:", p.stdout)
        self.assertTrue(os.path.exists(os.path.join(probe, pdf.REPORT_NAME)))

    def test_pdf_png_are_combinable(self):
        probe = self.fx.subfolder("album_combinado", ("ok16",))
        p = fx.run_engine(probe, extra=("--png", "--pdf"))
        events = [json.loads(l) for l in p.stdout.splitlines() if l.strip()]
        tipos = [e["tipo"] for e in events]
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn("informe", tipos)
        self.assertFalse(os.path.exists(os.path.join(probe, "_spectrograms")))
        result_ev = next(e for e in events if e["tipo"] == "resultado")
        png_path = (result_ev.get("esp") or {}).get("espectrograma")
        self.assertTrue(png_path and os.path.exists(png_path))
        self.assertTrue(os.path.exists(os.path.join(probe, pdf.REPORT_NAME)))

    def test_output_dir_writes_pdf_outside_music_folder(self):
        album_dir = os.path.join(self.fx.dir, "Dark Side")
        os.makedirs(album_dir, exist_ok=True)
        shutil.copy(self.fx["ok16"], os.path.join(album_dir, "01_ok16.flac"))
        shutil.copy(self.fx["corte_16k"], os.path.join(album_dir, "02_corte.flac"))
        before_list = sorted(os.listdir(album_dir))
        out_dir = os.path.join(self.fx.dir, "pdf_exports")

        p = fx.run_engine(album_dir, extra=("--pdf", "--output-dir", out_dir))
        self.assertEqual(p.returncode, 0, p.stderr)
        events = [json.loads(line) for line in p.stdout.splitlines() if line.strip()]
        report_events = [e for e in events if e.get("tipo") == "informe"]
        self.assertEqual(len(report_events), 1)
        expected_pdf = os.path.join(
            os.path.abspath(out_dir), f"Dark Side_{pdf.REPORT_NAME}"
        )
        self.assertEqual(report_events[0]["ruta"], expected_pdf)
        self.assertTrue(os.path.isfile(expected_pdf))
        self.assertGreater(os.path.getsize(expected_pdf), 10 * 1024)
        self.assertEqual(sorted(os.listdir(album_dir)), before_list)

    def test_output_dir_disambiguates_multiple_album_reports(self):
        shared_out = os.path.join(self.fx.dir, "shared_pdf_out")
        os.makedirs(shared_out, exist_ok=True)
        results = analyze_album(self.album, save_png=False)

        one_dir = os.path.join(self.fx.dir, "Artist", "AlbumOne")
        two_dir = os.path.join(self.fx.dir, "Artist", "AlbumTwo")
        os.makedirs(one_dir, exist_ok=True)
        os.makedirs(two_dir, exist_ok=True)
        rep_one = pdf.generate(one_dir, results, output_dir=shared_out)
        rep_two = pdf.generate(two_dir, results, output_dir=shared_out)
        self.assertTrue(rep_one["ok"], rep_one.get("error"))
        self.assertTrue(rep_two["ok"], rep_two.get("error"))
        self.assertEqual(
            os.path.basename(rep_one["ruta"]), f"AlbumOne_{pdf.REPORT_NAME}"
        )
        self.assertEqual(
            os.path.basename(rep_two["ruta"]), f"AlbumTwo_{pdf.REPORT_NAME}"
        )

        box_a = os.path.join(self.fx.dir, "BoxA", "CD1")
        box_b = os.path.join(self.fx.dir, "BoxB", "CD1")
        os.makedirs(box_a, exist_ok=True)
        os.makedirs(box_b, exist_ok=True)
        rep_a = pdf.generate(box_a, results, output_dir=shared_out)
        rep_b = pdf.generate(box_b, results, output_dir=shared_out)
        rep_b_again = pdf.generate(box_b, results, output_dir=shared_out)
        self.assertTrue(rep_a["ok"], rep_a.get("error"))
        self.assertTrue(rep_b["ok"], rep_b.get("error"))
        self.assertTrue(rep_b_again["ok"], rep_b_again.get("error"))
        self.assertEqual(
            os.path.basename(rep_a["ruta"]), f"CD1_{pdf.REPORT_NAME}"
        )
        self.assertEqual(
            os.path.basename(rep_b["ruta"]), f"BoxB_CD1_{pdf.REPORT_NAME}"
        )
        self.assertEqual(
            os.path.basename(rep_b_again["ruta"]), f"CD1_2_{pdf.REPORT_NAME}"
        )

    def test_read_only_album_folder_pdf_emits_warning_without_aborting(self):
        probe = self.fx.subfolder("readonly_pdf_sim", ("ok16",))
        stream = io.StringIO()
        with mock.patch.object(
            pdf,
            "SimpleDocTemplate",
            side_effect=PermissionError("Read-only file system"),
        ):
            with contextlib.redirect_stdout(stream):
                code = engine.main_cli(["--path", probe, "--pdf", "--workers", "1"])
        self.assertEqual(code, 0)
        events = [
            json.loads(line) for line in stream.getvalue().splitlines() if line.strip()
        ]
        self.assertEqual(events[-1]["tipo"], "fin")
        self.assertTrue(any(e.get("tipo") == "resultado" for e in events))
        warnings = [e for e in events if e.get("tipo") == "aviso"]
        self.assertEqual(len(warnings), 1)
        self.assertIn("could not generate the PDF report", warnings[0]["mensaje"])
        self.assertIn("Read-only file system", warnings[0]["mensaje"])

    def test_generate_never_raises_on_malformed_index_or_destination(self):
        results = analyze_album(self.album, save_png=False)
        results[0]["indice_original"] = True
        results[1]["indice_original"] = "not-an-int"
        results[2].pop("indice_original", None)
        out_ok = os.path.join(self.fx.dir, "safe_order_report.pdf")
        rep = pdf.generate(self.album, results, destination=out_ok)
        self.assertTrue(rep["ok"], rep.get("error"))
        self.assertTrue(os.path.isfile(out_ok))

        with mock.patch.object(pdf, "report_path", side_effect=OSError("bad path")):
            rep_err = pdf.generate(self.album, results)
        self.assertFalse(rep_err["ok"])
        self.assertIn("bad path", rep_err["error"])

    def test_pdf_tones_independent_of_active_theme_mode(self):
        """Reloading informe_pdf under light mode yields identical high-contrast print tones."""
        import importlib
        import theme

        def _contrast_ratio(fg_hex, bg_hex):
            def _lum(hex_val):
                r, g, b = (int(hex_val.lstrip("#")[i:i + 2], 16) / 255.0 for i in (0, 2, 4))
                lin = [c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4 for c in (r, g, b)]
                return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]

            l1, l2 = _lum(fg_hex), _lum(bg_hex)
            hi, lo = max(l1, l2), min(l1, l2)
            return (hi + 0.05) / (lo + 0.05)

        prev_mode = theme.MODE
        try:
            theme.set_mode("dark")
            importlib.reload(pdf)
            dark_tones = (
                pdf.OK_TONE,
                pdf.PROBABLE_TONE,
                pdf.WARN_TONE,
                pdf.BAD_TONE,
                pdf.UNKNOWN_TONE,
                pdf.DANGER_TONE,
            )
            theme.set_mode("light")
            importlib.reload(pdf)
            light_tones = (
                pdf.OK_TONE,
                pdf.PROBABLE_TONE,
                pdf.WARN_TONE,
                pdf.BAD_TONE,
                pdf.UNKNOWN_TONE,
                pdf.DANGER_TONE,
            )
            self.assertEqual(light_tones, dark_tones)
            for text_hex, _bg_hex, _border_hex in light_tones:
                self.assertGreaterEqual(_contrast_ratio(text_hex, pdf.PAPER), 4.5)
        finally:
            theme.set_mode(prev_mode)
            importlib.reload(pdf)

    def test_lazy_stream_open_slices_materialize_remaining_items(self):
        """_LazyStream open slices materialize tail elements on read and deletion."""
        stream = pdf._LazyStream(iter([10, 20, 30, 40]))
        self.assertEqual(stream[0], 10)
        self.assertEqual(stream[1:], [20, 30, 40])
        self.assertEqual(stream[:], [10, 20, 30, 40])

        stream2 = pdf._LazyStream(iter(["a", "b", "c", "d"]))
        self.assertEqual(stream2[:], ["a", "b", "c", "d"])
        del stream2[1:]
        self.assertEqual(stream2[:], ["a"])

    def test_hires_source_nyquist_cutoff_never_says_lossy_codec_signature(self):
        """Engine 17.3: PDF attribute table distinguishes Hi-Res 44.1/48 kHz Nyquist
        limits, genuine analogue/DSD passbands, and actual lossy codec signatures."""
        meta96 = {"sample_rate": 96000, "bits_per_sample": 24, "canales": 2}
        meta44 = {"sample_rate": 44100, "bits_per_sample": 16, "canales": 2}

        self.assertEqual(
            pdf._cutoff_class_label(
                meta96,
                {"clase_corte": "far_cutoff", "frecuencia_corte": 23930, "muro_brickwall_nyquist": True},
            ),
            "source sample-rate Nyquist limit (44.1/48 kHz)",
        )
        self.assertEqual(
            pdf._cutoff_class_label(
                meta96,
                {"clase_corte": "far_cutoff", "frecuencia_corte": 22500, "rolloff_analogico_genuino": True},
            ),
            "natural analogue roll-off",
        )
        self.assertEqual(
            pdf._cutoff_class_label(
                meta96,
                {"clase_corte": "far_cutoff", "frecuencia_corte": 23500, "es_transferencia_dsd": True},
            ),
            "DSD/SACD passband",
        )
        self.assertEqual(
            pdf._cutoff_class_label(
                meta96,
                {
                    "clase_corte": "far_cutoff",
                    "frecuencia_corte": 23930,
                    "mdct_lattice_detected": True,
                },
            ),
            "lossy codec signature",
        )
        self.assertEqual(
            pdf._cutoff_class_label(
                meta44,
                {"clase_corte": "far_cutoff", "frecuencia_corte": 16000},
            ),
            "lossy codec signature",
        )

    def test_pdf_png_matches_interactive_full_track_dbfs130_view(self):
        """PDF/CLI PNG spectrograms match v3.0 Canvas: full track (00:00..MM:SS),
        absolute [-130, 0] dBFS scale (no peak normalization), and Magma LUT."""
        import tempfile
        import numpy as np
        import soundfile as sf
        from PIL import Image
        import _motor_espectral as spectral
        import spectrogram_bridge as sb

        sr = 44100
        rng = np.random.default_rng(301)

        # 6 s track: 2 s silent intro, 2 s active -6 dBFS burst, 2 s silent outro.
        seg = sr * 2
        quiet_seg = np.zeros((seg, 2), dtype=np.float32)
        burst_mono = rng.standard_normal(seg).astype(np.float32)
        burst_mono *= 0.5 / max(float(np.max(np.abs(burst_mono))), 1e-6)
        burst_seg = np.column_stack([burst_mono, burst_mono])
        gated_audio = np.vstack([quiet_seg, burst_seg, quiet_seg])

        # Quiet 6 s full-band track at -54 dBFS (must render darker than -6 dBFS).
        low_mono = rng.standard_normal(sr * 6).astype(np.float32)
        low_mono *= (10.0 ** (-54.0 / 20.0)) / max(float(np.max(np.abs(low_mono))), 1e-6)
        low_audio = np.column_stack([low_mono, low_mono])

        with tempfile.TemporaryDirectory() as d:
            gated_path = os.path.join(d, "01_gated.flac")
            low_path = os.path.join(d, "02_quiet.flac")
            sf.write(gated_path, gated_audio, sr, subtype="PCM_16", format="FLAC")
            sf.write(low_path, low_audio, sr, subtype="PCM_16", format="FLAC")

            # 1. Magma LUT endpoints match ui_v3/spectrogram.js MAGMA_STOPS.
            self.assertEqual(tuple(int(v) for v in spectral._LUT_SPECTROGRAM[0]), (8, 8, 14))
            self.assertEqual(tuple(int(v) for v in spectral._LUT_SPECTROGRAM[255]), (252, 238, 176))
            self.assertEqual(spectral._format_clock_mmss(0.0), "00:00")
            self.assertEqual(spectral._format_clock_mmss(6.0), "00:06")
            self.assertEqual(spectral._format_clock_mmss(185.0), "03:05")

            # 2. 1:1 grid parity between engine accumulator and spectrogram_bridge at 720x320.
            spec_cache_dir = os.path.join(d, "spec_cache")
            bridge_res = sb.get_interactive_spectrogram(
                gated_path, cache_dir=spec_cache_dir
            )
            self.assertTrue(bridge_res["ok"])
            self.assertEqual(bridge_res["width"], spectral.PNG_FULLTRACK_COLS)
            self.assertEqual(bridge_res["height"], spectral.PNG_FULLTRACK_ROWS)
            self.assertAlmostEqual(bridge_res["duration_s"], 6.0, places=2)
            self.assertEqual(bridge_res["min_db"], -130.0)
            self.assertEqual(bridge_res["max_db"], 0.0)

            pcm_gated, _ = sf.read(gated_path, dtype="float32", always_2d=True)
            acc = spectral._FullTrackSpectrogramAccumulator(
                sr,
                width=spectral.PNG_FULLTRACK_COLS,
                height=spectral.PNG_FULLTRACK_ROWS,
                total_frames=len(pcm_gated),
            )
            acc.add_block(pcm_gated, mono=pcm_gated.mean(axis=1))
            direct_grid, direct_dur = acc.finalize_grid()
            direct_q = np.frombuffer(
                sb._quantize_db_to_u8(direct_grid, spectral.SPECTRO_DB_MIN, spectral.SPECTRO_DB_MAX),
                dtype=np.uint8,
            ).reshape(spectral.PNG_FULLTRACK_ROWS, spectral.PNG_FULLTRACK_COLS)
            bridge_q = np.frombuffer(
                base64.b64decode(bridge_res["grid_b64"]), dtype=np.uint8
            ).reshape(spectral.PNG_FULLTRACK_ROWS, spectral.PNG_FULLTRACK_COLS)
            self.assertAlmostEqual(direct_dur, bridge_res["duration_s"], places=3)
            self.assertTrue(np.array_equal(direct_q, bridge_q))

            # 3. Full-track PNG via analyze_file_data preserves intro/outro silence
            #    and uses absolute [-130, 0] dBFS scaling (no peak normalization).
            res_gated = engine.analyze_file_data(
                gated_path, save_png=True, use_cache=False
            )
            res_low = engine.analyze_file_data(
                low_path, save_png=True, use_cache=False
            )
            png_gated = res_gated["esp"].get("espectrograma")
            png_low = res_low["esp"].get("espectrograma")
            self.assertTrue(png_gated and os.path.isfile(png_gated))
            self.assertTrue(png_low and os.path.isfile(png_low))

            with Image.open(png_gated) as img_g:
                self.assertEqual(img_g.size, (spectral.WIDTH_PNG, spectral.HEIGHT_PNG))
                arr_g = np.asarray(img_g, dtype=np.float32)
            with Image.open(png_low) as img_l:
                arr_l = np.asarray(img_l, dtype=np.float32)

            # Plot box margins match render_spectrogram_fast (left=130, right=160, top=55, bottom=75).
            plot_g = arr_g[55 : spectral.HEIGHT_PNG - 75, 130 : spectral.WIDTH_PNG - 160, :]
            plot_l = arr_l[55 : spectral.HEIGHT_PNG - 75, 130 : spectral.WIDTH_PNG - 160, :]
            w = plot_g.shape[1]
            # Avoid the dashed reference lines by sampling interior strips of each third.
            intro_luma = float(plot_g[:, int(w * 0.05) : int(w * 0.25), :].mean())
            middle_luma = float(plot_g[:, int(w * 0.40) : int(w * 0.60), :].mean())
            outro_luma = float(plot_g[:, int(w * 0.75) : int(w * 0.95), :].mean())
            low_luma = float(plot_l[:, int(w * 0.40) : int(w * 0.60), :].mean())

            # Silent intro/outro stay near the obsidian floor (~10 luma), middle is bright.
            self.assertLess(intro_luma, 25.0)
            self.assertLess(outro_luma, 25.0)
            self.assertGreater(middle_luma, 90.0)
            # Absolute dBFS: -54 dBFS noise renders clearly darker than -6 dBFS burst.
            self.assertLess(low_luma + 35.0, middle_luma)

            # 4. Real PDF embeds the unified full-track PNG without errors.
            pdf_path = os.path.join(d, "unified_spectrogram.pdf")
            rep = pdf.generate(d, [res_gated, res_low], destination=pdf_path)
            self.assertTrue(rep.get("ok"), rep)
            self.assertTrue(os.path.isfile(pdf_path))
            self.assertGreaterEqual(pages_pdf(pdf_path), 2)


if __name__ == "__main__":
    unittest.main(verbosity=2)
