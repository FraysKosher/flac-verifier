// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Public JSON protocol data models.
//!
//! Field names serialized to JSON preserve the Spanish keys defined by the
//! Python engine (`motor_flac.py`) so Rust and Python remain drop-in
//! protocol-compatible. All Rust identifiers and prose are English.

use serde::Serialize;

/// STREAMINFO and Vorbis-comment metadata extracted from a FLAC header.
#[derive(Debug, Clone, Serialize)]
pub struct FlacMetadata {
    #[serde(rename = "valido")]
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bits_per_sample: Option<u32>,
    #[serde(rename = "canales", skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    #[serde(rename = "duracion", skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_samples: Option<u64>,
    /// Stored STREAMINFO MD5 as lowercase 32-char hex (or `None` when absent/all-zero).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub md5_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    /// Optional Vorbis `ALBUM` tag used by album-level coherence to avoid
    /// cross-contaminating flat folders containing tracks from multiple albums.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_tag: Option<String>,
    /// Container format label emitted for non-FLAC lossless containers (`"WAV"`, `"AIFF"`).
    /// Omitted for FLAC to preserve exact Engine 18.0 JSON snapshot parity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// Emitted as `Some(true)` only when the container carries IEEE floating-point PCM.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_float_pcm: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl FlacMetadata {
    pub fn invalid(error: Option<String>) -> Self {
        Self {
            valid: false,
            sample_rate: None,
            bits_per_sample: None,
            channels: None,
            duration: None,
            total_samples: None,
            md5_hex: None,
            vendor: None,
            album_tag: None,
            format: None,
            is_float_pcm: None,
            error,
        }
    }
}

/// STREAMINFO MD5 verification outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Md5Status {
    Match,
    Mismatch,
    Absent,
    Unverifiable,
    #[serde(rename = "not_supported")]
    NotSupported,
}

#[derive(Debug, Clone, Serialize)]
pub struct Md5Report {
    #[serde(rename = "estado")]
    pub status: Md5Status,
    #[serde(rename = "calculado", skip_serializing_if = "Option::is_none")]
    pub calculated: Option<String>,
    #[serde(rename = "almacenado", skip_serializing_if = "Option::is_none")]
    pub stored: Option<String>,
    #[serde(rename = "detalle", skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Offline AccurateRip v1/v2 CRCs for Red Book CDDA streams (16-bit, 44.1 kHz, stereo).
#[derive(Debug, Clone, Serialize)]
pub struct AccurateRipReport {
    #[serde(rename = "aplica")]
    pub applies: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sector_aligned: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v1: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v2: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v1_first: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v2_first: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v1_last: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v2_last: Option<String>,
}

/// Per-channel full-scale clipping summary.
#[derive(Debug, Clone, Serialize)]
pub struct ClipReport {
    pub runs_clip: usize,
    #[serde(rename = "hay_clipping")]
    pub has_clipping: bool,
}

/// Raw clipping run counters retained for Vector 6 classification (Phase 2/3).
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct ClipStats {
    pub events: usize,
    pub short_events: usize,
    pub total_samples: usize,
    pub max_streak: usize,
    pub clip_runs: usize,
}

/// Effective LSB utilization status for >16-bit containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LsbStatus {
    Empty,
    Partial,
    Active,
    Indeterminate,
}

/// Vector 4 native 24/32-bit integer lattice & DoP 1.0 audit report.
#[derive(Debug, Clone, Serialize)]
pub struct ForensicBitsReport {
    #[serde(rename = "aplica")]
    pub applies: bool,
    #[serde(rename = "es_padded_16_en_24", skip_serializing_if = "Option::is_none")]
    pub is_padded_16_in_24: Option<bool>,
    #[serde(rename = "trailing_zeros_lsb", skip_serializing_if = "Option::is_none")]
    pub trailing_zeros_lsb: Option<u32>,
    #[serde(rename = "lsb8_entropia_bits", skip_serializing_if = "Option::is_none")]
    pub lsb8_entropy_bits: Option<Option<f64>>,
    #[serde(rename = "lsb8_cajones_ocupados", skip_serializing_if = "Option::is_none")]
    pub lsb8_occupied_bins: Option<usize>,
    #[serde(rename = "lsb8_ocupacion_interior", skip_serializing_if = "Option::is_none")]
    pub lsb8_inner_occupancy: Option<f64>,
    #[serde(rename = "es_16bit_dither_en_24", skip_serializing_if = "Option::is_none")]
    pub is_16bit_dither_in_24: Option<bool>,
    #[serde(rename = "muestras_pasaje_bajo", skip_serializing_if = "Option::is_none")]
    pub low_passage_samples: Option<u64>,
    #[serde(rename = "paso_reticula_mediano", skip_serializing_if = "Option::is_none")]
    pub median_lattice_step: Option<f64>,
    #[serde(rename = "es_24bit_escalado_en_peine", skip_serializing_if = "Option::is_none")]
    pub is_24bit_scaled_comb: Option<bool>,
    #[serde(rename = "es_flujo_dop", skip_serializing_if = "Option::is_none")]
    pub is_dop_stream: Option<bool>,
    #[serde(rename = "dop_pares_inspeccionados", skip_serializing_if = "Option::is_none")]
    pub dop_pairs_inspected: Option<u64>,
    #[serde(rename = "dop_ratio", skip_serializing_if = "Option::is_none")]
    pub dop_ratio: Option<f64>,
}

impl ForensicBitsReport {
    pub fn not_applicable() -> Self {
        Self {
            applies: false,
            is_padded_16_in_24: None,
            trailing_zeros_lsb: None,
            lsb8_entropy_bits: None,
            lsb8_occupied_bins: None,
            lsb8_inner_occupancy: None,
            is_16bit_dither_in_24: None,
            low_passage_samples: None,
            median_lattice_step: None,
            is_24bit_scaled_comb: None,
            is_dop_stream: None,
            dop_pairs_inspected: None,
            dop_ratio: None,
        }
    }
}

/// Bit-depth & LSB utilization report (`bdi` field in the JSON protocol).
#[derive(Debug, Clone, Serialize)]
pub struct BitDepthReport {
    #[serde(rename = "aplica")]
    pub applies: bool,
    #[serde(rename = "fraccion_16bit_grid", skip_serializing_if = "Option::is_none")]
    pub grid16_fraction_pct: Option<f64>,
    #[serde(rename = "resolucion_efectiva_bits", skip_serializing_if = "Option::is_none")]
    pub effective_resolution_bits: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lsbs: Option<LsbStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<String>,
    #[serde(rename = "forense_bits", skip_serializing_if = "Option::is_none")]
    pub forensic_bits: Option<ForensicBitsReport>,
}

impl BitDepthReport {
    pub fn not_applicable() -> Self {
        Self {
            applies: false,
            grid16_fraction_pct: None,
            effective_resolution_bits: None,
            lsbs: None,
            conclusion: None,
            forensic_bits: None,
        }
    }
}

/// Phase 1 track analysis output (signature, metadata, integrity, bits, clipping, DR).
#[derive(Debug, Clone, Serialize)]
pub struct Phase1TrackResult {
    #[serde(rename = "archivo")]
    pub filename: String,
    #[serde(rename = "ruta")]
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<FlacMetadata>,
    #[serde(rename = "pico", skip_serializing_if = "Option::is_none")]
    pub peak: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub md5: Option<Md5Report>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accuraterip: Option<AccurateRipReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<ClipReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip_stats: Option<ClipStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dr: Option<Option<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bdi: Option<BitDepthReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub silence: Option<bool>,
}
