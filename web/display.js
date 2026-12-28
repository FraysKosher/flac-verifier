// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Pure presentation formatters for the Web UI. Zero DSP, thresholds, or scoring.

import {
  normalizeLang,
  t,
  translateVerdict,
  translateFilter,
  translateCutoffLabel,
  translateMd5Short,
  translateIntegrityAxis,
  translateOriginAxis,
  translateAxisCaveat,
  translateLsbState,
  translateCoreMessage,
} from './i18n.js';

export const VERDICT_TONES = {
  'GENUINE LOSSLESS': 'ok',
  'PROBABLY LOSSLESS': 'ok',
  SUSPICIOUS: 'warn',
  'PROBABLE UPSCALE': 'bad',
  'CORRUPT MD5': 'danger',
  indeterminate: 'unknown',
};

export const FILTERS = [
  ['all', 'All', 'accent'],
  ['flagged', 'Flagged', 'bad'],
  ['suspicious', 'Suspicious', 'warn'],
  ['errors', 'Errors', 'danger'],
];

export function getFilters(lang = 'en') {
  const l = normalizeLang(lang);
  return FILTERS.map(([key, , tone]) => [key, translateFilter(l, key), tone]);
}

export const CUTOFF_LABELS = {
  no_cutoff: 'no cut-off',
  near_nyquist_cutoff: 'near Nyquist (inconclusive)',
  far_cutoff: 'artificial cut-off',
};

export const MD5_LABELS = {
  match: 'verified',
  mismatch: 'mismatch',
  absent: 'absent',
  unverifiable: 'unverifiable',
  not_supported: 'not supported',
};

export const INTEGRITY_AXIS_LABELS = {
  match: 'Verified (MD5 match)',
  mismatch: 'Corrupt (MD5 mismatch)',
  absent: 'Not embedded (no MD5)',
  unverifiable: 'Not verifiable at bit depth',
  not_supported: 'Not supported by container',
};

export const LSBS = ['active', 'partial', 'empty', 'indeterminate'];
const DASH = '\u2014';

export const isSilenceError = (e) =>
  typeof e?.error === 'string' && e.error.toLowerCase().includes('silence');

export const isMd5Mismatch = (e) => Boolean(e?.md5 && e.md5.estado === 'mismatch');

export const isIndeterminate = (e) =>
  !isMd5Mismatch(e)
  && (isSilenceError(e)
    || (!e?.error && String(e?.veredicto || '').toLowerCase() === 'indeterminate'));

export const isFailed = (e) =>
  isMd5Mismatch(e)
  || (Boolean(e?.error) && !isSilenceError(e))
  || (!e?.veredicto && !isSilenceError(e));

function canonicalVerdict(e) {
  if (isMd5Mismatch(e)) return { label: 'CORRUPT MD5', tone: 'danger' };
  if (isSilenceError(e)) return { label: 'INDETERMINATE', tone: 'unknown' };
  if (e?.error || !e?.veredicto) return { label: 'ERROR', tone: 'danger' };
  const raw = String(e.veredicto);
  if (raw.toLowerCase() === 'indeterminate') {
    return { label: 'INDETERMINATE', tone: 'unknown' };
  }
  return { label: raw.toUpperCase(), tone: VERDICT_TONES[raw] || 'unknown' };
}

export function verdictDisplay(e, lang = 'en') {
  const canon = canonicalVerdict(e);
  const l = normalizeLang(lang);
  if (l === 'en') return canon;
  return { label: translateVerdict(l, canon.label), tone: canon.tone };
}

export function rowTone(e) {
  return canonicalVerdict(e).tone;
}

export function scoreText(e, _lang = 'en') {
  if (isFailed(e) || isIndeterminate(e)) return DASH;
  return typeof e?.score === 'number' ? String(Math.round(e.score * 100)) : DASH;
}

export function issueCountText(e, _lang = 'en') {
  if (isMd5Mismatch(e)) return String(Math.max(1, (e.problemas || []).length));
  if (isSilenceError(e)) return '0';
  if (e?.error) return '1';
  return String((e?.problemas || []).length);
}

export function matchesFilter(e, mode) {
  if (mode === 'all') return true;
  if (mode === 'errors') return isFailed(e);
  if (isFailed(e) || isIndeterminate(e)) return false;
  if (mode === 'flagged') return e.veredicto === 'PROBABLE UPSCALE';
  return e.veredicto === 'SUSPICIOUS';
}

export const fmtDepth = (b, lang = 'en') => (
  typeof b === 'number' && b ? `${b} ${t(lang, 'telemetry.bitUnit')}` : DASH
);
export const fmtDepthMeta = (meta, lang = 'en') => {
  if (!meta || typeof meta.bits_per_sample !== 'number' || !meta.bits_per_sample) return DASH;
  const base = fmtDepth(meta.bits_per_sample, lang);
  return meta.is_float_pcm ? `${base} float` : base;
};
export const containerLabel = (e) => {
  const explicit = String(e?.meta?.format || '').trim();
  if (explicit) {
    const low = explicit.toLowerCase();
    if (low === 'wavpack') return 'WavPack';
    if (low === 'flac' || low === 'wav' || low === 'aiff' || low === 'alac') {
      return low.toUpperCase();
    }
    return explicit;
  }
  const err = String(e?.error || '');
  const finding = String(e?.primary_finding || '');
  if (
    err.includes('Lossy AAC inside .m4a')
    || err.includes('Lossy AAC (.m4a)')
    || finding.includes('Lossy AAC inside .m4a')
    || finding.includes('Lossy AAC (.m4a)')
  ) {
    return 'M4A (AAC)';
  }
  const name = String(e?.archivo || e?.ruta || '').toLowerCase();
  if (name.endsWith('.wav')) return 'WAV';
  if (name.endsWith('.aiff') || name.endsWith('.aif')) return 'AIFF';
  if (name.endsWith('.m4a')) return 'ALAC';
  if (name.endsWith('.wv')) return 'WavPack';
  return 'FLAC';
};
export const fmtRate = (r, _lang = 'en') => (typeof r !== 'number' || r <= 0 ? DASH
  : r % 1000 === 0 ? `${r / 1000} kHz` : `${(r / 1000).toFixed(1)} kHz`);

export function channelsText(meta, lang = 'en') {
  const ch = meta?.canales;
  if (ch === 1) return t(lang, 'telemetry.mono');
  if (ch === 2) return t(lang, 'telemetry.stereo');
  if (typeof ch === 'number' && ch > 2) return `${ch} ${t(lang, 'telemetry.channelsUnit')}`;
  return DASH;
}

export function ceilingText(e, lang = 'en') {
  const s = e?.esp;
  if (!s || !Object.keys(s).length) return DASH;
  if (s.error) return t(lang, 'telemetry.notAnalyzed');
  if (typeof s.techo_hz !== 'number' || s.techo_hz <= 0) return DASH;
  const khz = `${(s.techo_hz / 1000).toFixed(1)} kHz`;
  if (typeof s.techo_rel_nyquist === 'number' && s.techo_rel_nyquist > 0) {
    return `${khz} (${Math.round(s.techo_rel_nyquist * 100)}% ${t(lang, 'telemetry.nyqAbbr')})`;
  }
  return khz;
}

export function cutoffText(e, lang = 'en') {
  const l = normalizeLang(lang);
  const s = e?.esp;
  if (!s || !Object.keys(s).length) return DASH;
  if (s.error) return t(l, 'telemetry.notAnalyzed');
  if (!s.corte_detectado) return translateCutoffLabel(l, 'no_cutoff');
  const codes = Array.isArray(s.finding_codes) ? s.finding_codes : [];
  let catKey = CUTOFF_LABELS[s.clase_corte] ? s.clase_corte : 'generic_cutoff';
  if (s.clase_corte === 'far_cutoff') {
    if (s.es_transferencia_dsd) catKey = 'dsd_passband';
    else if (s.rolloff_analogico_genuino) catKey = 'natural_analogue';
    else if (codes.includes('hires_upscale_cutoff')) catKey = 'hires_upscale_cutoff';
  }
  const cat = translateCutoffLabel(l, catKey);
  return s.frecuencia_corte ? `${cat} · ${(s.frecuencia_corte / 1000).toFixed(1)} kHz` : cat;
}

export function lsbText(e, lang = 'en') {
  const l = normalizeLang(lang);
  const b = e?.bdi;
  if (!b || !Object.keys(b).length) return DASH;
  if (!b.aplica) return t(l, 'telemetry.lsbNotApplicable');
  if (b.lsbs === 'indeterminate') return t(l, 'telemetry.lsbIndeterminate');
  if (!LSBS.includes(b.lsbs)) return DASH;
  const stateLabel = translateLsbState(l, b.lsbs);
  const eff = b.resolucion_efectiva_bits;
  const tot = e?.meta?.bits_per_sample;
  if (typeof eff === 'number' && typeof tot === 'number' && tot > 0) {
    return `${stateLabel} · ${eff}/${tot} ${t(l, 'telemetry.bitsUnit')}`;
  }
  return stateLabel;
}

export function clippingText(e, lang = 'en') {
  const c = e?.clip;
  if (!c || !Object.keys(c).length) return DASH;
  const runs = c.runs_clip || 0;
  return c.hay_clipping || runs
    ? t(lang, 'telemetry.clippingRuns', { runs })
    : t(lang, 'telemetry.clippingNone');
}

export function md5Detail(e, lang = 'en') {
  const m = e?.md5;
  if (!m || !Object.keys(m).length) return DASH;
  const state = translateMd5Short(lang, m.estado) || DASH;
  return m.calculado ? `${state} · ${String(m.calculado).slice(0, 8)}…` : state;
}

export function coherenceText(e, lang = 'en') {
  const l = normalizeLang(lang);
  const act = String(e?.album_coherence_action || '');
  if (act === 'rescued_lossless') return t(l, 'telemetry.coherenceRescued');
  if (act === 'convicted_hires_upscale') return t(l, 'telemetry.coherenceHires');
  if (act === 'convicted_lossy') return t(l, 'telemetry.coherenceLossy');
  if (e?.coherencia_album) {
    return e.album_coherence_note
      ? translateCoreMessage(l, e.album_coherence_note)
      : t(l, 'telemetry.coherenceApplied');
  }
  return DASH;
}

export function inspectorEmptyState(e, lang = 'en') {
  if (isIndeterminate(e)) {
    return [t(lang, 'inspector.emptyIndeterminate'), 'unknown'];
  }
  if (isFailed(e)) {
    return [t(lang, 'inspector.emptyFailed'), 'danger'];
  }
  return [t(lang, 'inspector.emptyClean'), 'ok'];
}

export function integrityAxisLabel(e, lang = 'en') {
  return translateIntegrityAxis(lang, e?.md5?.estado);
}

export function originAxisLabel(e, lang = 'en') {
  const { label } = canonicalVerdict(e);
  return translateOriginAxis(lang, label);
}

export function integrityOriginCaveat(e, lang = 'en') {
  const md5State = e?.md5?.estado;
  const { label } = canonicalVerdict(e);
  const isContrast = md5State === 'match' && (label === 'PROBABLE UPSCALE' || label === 'SUSPICIOUS');
  return translateAxisCaveat(lang, isContrast);
}
