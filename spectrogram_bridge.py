# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright (C) 2026 FLAC VERIFIER Contributors
"""High-resolution interactive spectrogram grid builder and disk cache for v3 Canvas UI.

Produces a `720 x 320` uint8 dBFS grid (`[-130, 0]` dBFS) on demand when a track
is inspected — matching `PNG_FULLTRACK_COLS x PNG_FULLTRACK_ROWS` pixel-for-pixel
with the PDF/CLI PNG renderer — reusing `_motor_espectral._FullTrackSpectrogramAccumulator`
and `_rfft_f32` (compiled C++ `pypocketfft`, zero `scipy` Python imports) with
bounded streaming memory and fast zlib (`level=1`) disk caching under `<data_dir>/specs/`.

Design invariants:
  - Presentation-only: computes zero forensic verdicts, cut-offs, or scores.
    All forensic overlay markers are read strictly from the already-computed
    engine result dictionary.
  - Zero impact on Engine 17.3 analysis speed or NDJSON payload size: mass
    library scans never serialize grids into NDJSON or SQLite.
"""
from __future__ import annotations

import base64
import hashlib
import os
import struct
import tempfile
import threading
from typing import Any
import zlib

import numpy as np
import soundfile as sf

import _motor_espectral as spectral_mod
from library_db import normalize_path, path_key, resolve_data_dir

SPECS_SUBDIR = "specs"
GRID_WIDTH = int(spectral_mod.PNG_FULLTRACK_COLS)
GRID_HEIGHT = int(spectral_mod.PNG_FULLTRACK_ROWS)
MIN_DB = float(spectral_mod.SPECTRO_DB_MIN)
MAX_DB = float(spectral_mod.SPECTRO_DB_MAX)
_CACHE_MAGIC = b"FVSP02"
_LEGACY_CACHE_MAGIC = b"FVSP01"
_HEADER_FMT = "<6sHHIdff"  # magic, width, height, sample_rate, duration_s, min_db, max_db
_HEADER_SIZE = struct.calcsize(_HEADER_FMT)
_STREAM_BLOCK = 262144
_ZLIB_LEVEL = 1


def default_specs_dir(
    base_dir: str | None = None,
    *,
    executable_path: str | None = None,
) -> str:
    """Returns `%APPDATA%\\FLAC Verifier\\specs` (or portable `<app>\\data\\specs`)."""
    return os.path.join(
        resolve_data_dir(base_dir, executable_path=executable_path),
        SPECS_SUBDIR,
    )


def _grid_cache_key(
    file_path: str,
    file_size: int,
    file_mtime_ns: int,
    width: int,
    height: int,
) -> str:
    token = f"{path_key(file_path)}|{file_size}|{file_mtime_ns}|{width}x{height}|v2"
    return hashlib.sha256(token.encode("utf-8")).hexdigest()[:20]


def _expected_root_hint(file_path: str) -> str:
    """Extracts a concise drive or share root hint for offline error messages."""
    norm = normalize_path(file_path)
    if not norm:
        return ""
    if norm.startswith("\\\\"):
        parts = [p for p in norm.lstrip("\\").split("\\") if p]
        if len(parts) >= 2:
            return f"\\\\{parts[0]}\\{parts[1]}"
        return f"\\\\{parts[0]}" if parts else norm
    drive, _tail = os.path.splitdrive(norm)
    if drive:
        return drive + "\\"
    if norm.startswith("/"):
        parts = [p for p in norm.split("/") if p]
        if len(parts) >= 2 and parts[0] in ("Volumes", "mnt", "media"):
            return f"/{parts[0]}/{parts[1]}"
        return f"/{parts[0]}" if parts else "/"
    return os.path.dirname(norm) or norm


def _resolve_offline_cached_grid(
    file_path: str,
    *,
    cache_root: str,
    width: int,
    height: int,
    cached_spec_path: str | None = None,
    file_size: int | None = None,
    file_mtime: float | None = None,
) -> dict[str, Any] | None:
    """Attempts to load a previously cached `.specz` grid when the audio file is offline."""
    candidates: list[str] = []
    seen: set[str] = set()

    def _add(candidate: str | None) -> None:
        if not candidate:
            return
        norm_c = normalize_path(candidate)
        if not norm_c or not norm_c.lower().endswith(".specz"):
            return
        ckey = path_key(norm_c)
        if ckey not in seen:
            seen.add(ckey)
            candidates.append(norm_c)

    if cached_spec_path:
        raw_spec = str(cached_spec_path).strip()
        if raw_spec.lower().endswith(".specz"):
            _add(raw_spec)
            base = os.path.basename(raw_spec)
            if base and cache_root:
                _add(os.path.join(cache_root, base))

    if (
        cache_root
        and isinstance(file_size, (int, float))
        and int(file_size) > 0
        and isinstance(file_mtime, (int, float))
        and float(file_mtime) > 0.0
    ):
        size_i = int(file_size)
        mtime_f = float(file_mtime)
        ns_candidates = (
            int(round(mtime_f * 1_000_000_000)),
            int(mtime_f) * 1_000_000_000,
        )
        for ns in ns_candidates:
            key = _grid_cache_key(file_path, size_i, ns, width, height)
            _add(os.path.join(cache_root, f"{key}.specz"))

    for cand in candidates:
        cached = _read_cached_grid(cand, allow_legacy=True)
        if cached is not None:
            return cached
    return None


def _read_cached_grid(
    cache_path: str,
    *,
    expected_width: int | None = None,
    expected_height: int | None = None,
    allow_legacy: bool = False,
) -> dict[str, Any] | None:
    if not os.path.isfile(cache_path):
        return None
    try:
        with open(cache_path, "rb") as fh:
            raw = fh.read()
        if len(raw) <= _HEADER_SIZE:
            return None
        magic, width, height, sr, duration_s, min_db, max_db = struct.unpack(
            _HEADER_FMT, raw[:_HEADER_SIZE]
        )
        valid_magics = (_CACHE_MAGIC, _LEGACY_CACHE_MAGIC) if allow_legacy else (_CACHE_MAGIC,)
        if magic not in valid_magics or width <= 0 or height <= 0 or sr <= 0:
            return None
        if expected_width is not None and int(width) != int(expected_width):
            return None
        if expected_height is not None and int(height) != int(expected_height):
            return None
        grid_bytes = zlib.decompress(raw[_HEADER_SIZE:])
        if len(grid_bytes) != width * height:
            return None
        return {
            "width": int(width),
            "height": int(height),
            "sample_rate": int(sr),
            "nyquist_hz": float(sr) / 2.0,
            "duration_s": round(float(duration_s), 3),
            "min_db": float(min_db),
            "max_db": float(max_db),
            "grid_bytes": grid_bytes,
            "from_cache": True,
            "cache_path": cache_path,
        }
    except Exception:
        return None


def _write_cached_grid(
    cache_path: str,
    *,
    width: int,
    height: int,
    sample_rate: int,
    duration_s: float,
    min_db: float,
    max_db: float,
    grid_bytes: bytes,
) -> bool:
    folder = os.path.dirname(cache_path)
    tmp_path = ""
    try:
        os.makedirs(folder, exist_ok=True)
        header = struct.pack(
            _HEADER_FMT,
            _CACHE_MAGIC,
            int(width),
            int(height),
            int(sample_rate),
            float(duration_s),
            float(min_db),
            float(max_db),
        )
        compressed = zlib.compress(grid_bytes, level=_ZLIB_LEVEL)
        fd, tmp_path = tempfile.mkstemp(prefix=".spec-", suffix=".specz", dir=folder)
        with os.fdopen(fd, "wb") as fh:
            fh.write(header)
            fh.write(compressed)
        os.replace(tmp_path, cache_path)
        tmp_path = ""
        return True
    except Exception:
        return False
    finally:
        if tmp_path and os.path.exists(tmp_path):
            try:
                os.unlink(tmp_path)
            except OSError:
                pass


def _quantize_db_to_u8(power_grid: np.ndarray, min_db: float, max_db: float) -> bytes:
    """Converts linear power `[height, width]` to quantized uint8 dBFS bytes."""
    eps = np.float32(1e-16)
    db = np.float32(10.0) * np.log10(np.maximum(power_grid, eps))
    span = float(max_db - min_db)
    norm = np.clip((db - np.float32(min_db)) / np.float32(span), 0.0, 1.0)
    u8 = np.rint(norm * np.float32(255.0)).astype(np.uint8)
    return u8.tobytes()


def _compute_spectrogram_grid(
    file_path: str,
    width: int = GRID_WIDTH,
    height: int = GRID_HEIGHT,
    cancel_event: threading.Event | None = None,
) -> dict[str, Any]:
    """Computes a bounded-memory `[height, width]` uint8 dBFS grid in one streaming pass.

    Delegates directly to `_motor_espectral._FullTrackSpectrogramAccumulator` so
    the interactive v3.0 Canvas spectrogram and the PDF/CLI PNG spectrogram share
    one single-pass streaming implementation and identical absolute dBFS scale.
    """
    with sf.SoundFile(file_path) as handle:
        sr = int(handle.samplerate)
        total_frames = int(handle.frames)
        if sr <= 0:
            raise ValueError("Invalid sample rate in audio file")
        acc = spectral_mod._FullTrackSpectrogramAccumulator(
            sr,
            width=width,
            height=height,
            total_frames=total_frames if total_frames > 0 else None,
        )
        for block in handle.blocks(
            blocksize=_STREAM_BLOCK, dtype="float32", always_2d=True
        ):
            if cancel_event is not None and cancel_event.is_set():
                return {"ok": False, "cancelled": True, "error": "Spectrogram render cancelled"}
            if block.shape[0] == 0:
                break
            acc.add_block(block)
        grid, duration_s = acc.finalize_grid()

    grid_bytes = _quantize_db_to_u8(grid, MIN_DB, MAX_DB)
    return {
        "width": int(width),
        "height": int(height),
        "sample_rate": int(sr),
        "nyquist_hz": float(sr) / 2.0,
        "duration_s": round(float(duration_s), 3),
        "min_db": MIN_DB,
        "max_db": MAX_DB,
        "grid_bytes": grid_bytes,
        "from_cache": False,
        "cache_path": None,
    }


def extract_forensic_markers(result: dict[str, Any] | None) -> list[dict[str, Any]]:
    """Extracts presentation-only frequency overlay markers from an engine result."""
    if not isinstance(result, dict):
        return []
    spectrum = result.get("esp") or {}
    meta = result.get("meta") or {}
    bdi = result.get("bdi") or {}
    forensic = bdi.get("forense_bits") or {}
    sr = int(meta.get("sample_rate") or 0)
    nyquist = sr / 2.0 if sr > 0 else 0.0
    markers: list[dict[str, Any]] = []

    if spectrum.get("muro_brickwall_nyquist"):
        ceiling = float(spectrum.get("techo_hz") or 22050.0)
        grad = float(spectrum.get("gradiente_nyquist_db_khz") or 0.0)
        label = f"Brickwall {ceiling/1000.0:.1f} kHz"
        if grad > 0:
            label += f" (-{grad:.1f} dB/kHz)"
        markers.append({"freq_hz": ceiling, "label": label, "kind": "brickwall"})

    if spectrum.get("mdct_lattice_detected"):
        family = str(spectrum.get("mdct_lattice_family") or "MDCT")
        snr = float(spectrum.get("mdct_lattice_snr") or 0.0)
        freq = float(spectrum.get("frecuencia_corte") or spectrum.get("techo_hz") or (nyquist * 0.8))
        label = f"{family} · {snr:.1f} σ" if snr > 0 else family
        markers.append({"freq_hz": freq, "label": label, "kind": "lattice"})
    elif spectrum.get("corte_artificial"):
        fc = float(spectrum.get("frecuencia_corte") or spectrum.get("techo_hz") or 0.0)
        has_lossy = bool(
            spectrum.get("sbr_qmf_detectado")
            or spectrum.get("islas_mdct_sfb21")
            or spectrum.get("sospecha_excitador_armonico")
            or spectrum.get("neural_vocoder_detected")
            or spectrum.get("spectral_folding_detected")
            or spectrum.get("sospecha_corte_opus_20k")
            or spectrum.get("modulacion_psicoacustica_20k")
        )
        if fc > 0 and not (
            spectrum.get("rolloff_analogico_genuino")
            or spectrum.get("es_transferencia_dsd")
        ):
            is_hires_src_nyq = sr >= 88200 and not has_lossy and (20500.0 <= fc <= 24800.0)
            lbl = (
                f"Source Nyquist cut-off {fc/1000.0:.2f} kHz"
                if is_hires_src_nyq
                else f"Codec cut-off {fc/1000.0:.2f} kHz"
            )
            markers.append({
                "freq_hz": fc,
                "label": lbl,
                "kind": "cutoff",
            })

    if spectrum.get("sospecha_corte_opus_20k"):
        drop = float(spectrum.get("caida_opus_20k_db") or 0.0)
        label = f"20.0 kHz shelf (-{drop:.0f} dB)" if drop > 0 else "20.0 kHz codec shelf"
        markers.append({"freq_hz": 20000.0, "label": label, "kind": "shelf"})

    if spectrum.get("neural_vocoder_detected"):
        spacing = float(spectrum.get("vocoder_comb_spacing_hz") or 1200.0)
        z_val = float(spectrum.get("vocoder_hf_comb_z") or 0.0)
        anchor = min(nyquist * 0.5, max(4000.0, spacing * 10.0)) if nyquist > 0 else 12000.0
        label = f"Neural comb {spacing:.0f} Hz"
        if z_val > 0:
            label += f" ({z_val:.1f} σ)"
        markers.append({"freq_hz": anchor, "label": label, "kind": "neural"})

    if spectrum.get("spectral_folding_detected"):
        pivot = float(spectrum.get("spectral_folding_pivot_hz") or 0.0)
        if pivot > 0:
            markers.append({
                "freq_hz": pivot,
                "label": f"Spectral folding pivot {pivot/1000.0:.2f} kHz",
                "kind": "folding",
            })

    if not markers and (
        forensic.get("es_padded_16_en_24")
        or forensic.get("es_16bit_dither_en_24")
        or forensic.get("es_24bit_escalado_en_peine")
        or spectrum.get("noise_shaped_16_in_24")
    ):
        ceiling = float(spectrum.get("techo_hz") or (nyquist * 0.9 if nyquist else 20000.0))
        markers.append({
            "freq_hz": ceiling,
            "label": "Inflated 24-bit container (16-bit core)",
            "kind": "bitdepth",
        })

    # Hi-Res ultrasonic ceiling & low-spectral-ceiling markers (e.g. hires_no_ultrasonic / hires_below_cd).
    raw_codes: set[str] = set()
    for src_codes in (
        result.get("hallazgos") or (),
        result.get("finding_codes") or (),
        spectrum.get("finding_codes") or (),
    ):
        for entry in src_codes:
            if isinstance(entry, dict) and entry.get("code"):
                raw_codes.add(str(entry["code"]))
            elif isinstance(entry, str):
                raw_codes.add(entry)
    ceiling_hz = float(spectrum.get("techo_hz") or 0.0)
    verdict = str(result.get("veredicto") or "")
    has_ceiling_marker = any(
        m.get("kind") in ("brickwall", "cutoff", "hires_ceiling", "ceiling")
        for m in markers
    )
    hires_verified_analog = bool(
        (spectrum.get("rolloff_analogico_genuino") or spectrum.get("es_transferencia_dsd"))
        and verdict in ("GENUINE LOSSLESS", "PROBABLY LOSSLESS")
    )
    if sr >= 88200 and ceiling_hz > 0:
        if not has_ceiling_marker and not hires_verified_analog and (
            ceiling_hz < 22050.0
            or "hires_no_ultrasonic" in raw_codes
            or "hires_below_cd" in raw_codes
            or (verdict in ("SUSPICIOUS", "PROBABLE UPSCALE") and ceiling_hz < 24500.0)
        ):
            if ceiling_hz < 22050.0:
                lbl = f"Ceiling {ceiling_hz/1000.0:.1f} kHz (below 22.05 kHz CD limit)"
            else:
                lbl = f"Ceiling {ceiling_hz/1000.0:.1f} kHz (no ultrasonic content)"
            markers.append({"freq_hz": ceiling_hz, "label": lbl, "kind": "hires_ceiling"})
        # Subtle 22.05 kHz CD Nyquist reference line on Hi-Res tracks unless a marker sits right at 22.05 kHz.
        near_cd_ref = any(abs(float(m.get("freq_hz") or 0.0) - 22050.0) < 250.0 for m in markers)
        if not near_cd_ref and nyquist > 26000.0:
            markers.append({
                "freq_hz": 22050.0,
                "label": "CD Nyquist (22.05 kHz)",
                "kind": "reference",
                "subtle": True,
            })
    elif not markers and ceiling_hz > 0 and (
        "low_spectral_ceiling" in raw_codes
        or (nyquist > 0 and ceiling_hz < nyquist * 0.72 and verdict in ("SUSPICIOUS", "PROBABLE UPSCALE"))
    ):
        markers.append({
            "freq_hz": ceiling_hz,
            "label": f"Low spectral ceiling ({ceiling_hz/1000.0:.1f} kHz)",
            "kind": "ceiling",
        })

    return markers


def get_interactive_spectrogram(
    file_path: str,
    *,
    result: dict[str, Any] | None = None,
    cache_dir: str | None = None,
    width: int = GRID_WIDTH,
    height: int = GRID_HEIGHT,
    use_cache: bool = True,
    cancel_event: threading.Event | None = None,
    cached_spec_path: str | None = None,
    file_size: int | None = None,
    file_mtime: float | None = None,
) -> dict[str, Any]:
    """Returns a Canvas-ready interactive spectrogram payload for `file_path`.

    Uses zlib-compressed disk cache under `<data_dir>/specs/<key>.specz`. When
    the source audio file is offline (e.g. disconnected external drive or SMB
    share), falls back to any persisted `.specz` cache before reporting an
    offline error with the expected root path.
    """
    norm = normalize_path(file_path)
    root = normalize_path(cache_dir) if cache_dir else default_specs_dir()
    if not norm or not os.path.isfile(norm):
        if norm and use_cache:
            offline_cached = _resolve_offline_cached_grid(
                norm,
                cache_root=root,
                width=width,
                height=height,
                cached_spec_path=cached_spec_path,
                file_size=file_size,
                file_mtime=file_mtime,
            )
            if offline_cached is not None:
                grid_bytes = offline_cached.pop("grid_bytes")
                offline_cached["ok"] = True
                offline_cached["offline_cache"] = True
                offline_cached["grid_b64"] = base64.b64encode(grid_bytes).decode("ascii")
                offline_cached["markers"] = extract_forensic_markers(result)
                return offline_cached
        root_hint = _expected_root_hint(norm) if norm else ""
        msg = (
            f"Audio file is offline or no longer accessible ({root_hint})"
            if root_hint
            else "Audio file is offline or no longer accessible"
        )
        return {
            "ok": False,
            "offline": True,
            "expected_root": root_hint,
            "error": msg,
        }

    cache_path: str | None = None
    if use_cache:
        try:
            st = os.stat(norm)
            key = _grid_cache_key(norm, int(st.st_size), int(st.st_mtime_ns), width, height)
            cache_path = os.path.join(root, f"{key}.specz")
            cached = _read_cached_grid(
                cache_path,
                expected_width=width,
                expected_height=height,
            )
            if cached is not None:
                grid_bytes = cached.pop("grid_bytes")
                cached["ok"] = True
                cached["grid_b64"] = base64.b64encode(grid_bytes).decode("ascii")
                cached["markers"] = extract_forensic_markers(result)
                return cached
        except OSError:
            cache_path = None

    try:
        computed = _compute_spectrogram_grid(
            norm, width=width, height=height, cancel_event=cancel_event
        )
    except Exception as exc:
        return {"ok": False, "error": f"Could not render spectrogram ({type(exc).__name__}: {exc})"}

    if computed.get("cancelled"):
        return computed

    grid_bytes = computed.pop("grid_bytes")
    if cache_path:
        if _write_cached_grid(
            cache_path,
            width=computed["width"],
            height=computed["height"],
            sample_rate=computed["sample_rate"],
            duration_s=computed["duration_s"],
            min_db=computed["min_db"],
            max_db=computed["max_db"],
            grid_bytes=grid_bytes,
        ):
            computed["cache_path"] = cache_path

    computed["ok"] = True
    computed["grid_b64"] = base64.b64encode(grid_bytes).decode("ascii")
    computed["markers"] = extract_forensic_markers(result)
    return computed
