// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Pure presentation formatters for the Web UI. Zero DSP, thresholds, or scoring.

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
};

export const INTEGRITY_AXIS_LABELS = {
  match: 'Verified (MD5 match)',
  mismatch: 'Corrupt (MD5 mismatch)',
  absent: 'Not embedded (no MD5)',
  unverifiable: 'Not verifiable at bit depth',
};

const BASE_AXIS_CAVEAT =
  'A valid MD5 proves stream integrity rather than lossless provenance; no detected artifacts does not constitute absolute proof against every transparent lossy master.';
const MATCH_FLAGGED_CAVEAT =
  'Stream integrity is intact (MD5 verified), meaning the FLAC container is uncorrupted, while origin analysis detected lossy or upscaled evidence inside.';

export const LSBS = ['active', 'partial', 'empty', 'indeterminate'];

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

export function verdictDisplay(e) {
  if (isMd5Mismatch(e)) return { label: 'CORRUPT MD5', tone: 'danger' };
  if (isSilenceError(e)) return { label: 'INDETERMINATE', tone: 'unknown' };
  if (e?.error || !e?.veredicto) return { label: 'ERROR', tone: 'danger' };
  const raw = String(e.veredicto);
  if (raw.toLowerCase() === 'indeterminate') {
    return { label: 'INDETERMINATE', tone: 'unknown' };
  }
  return { label: raw.toUpperCase(), tone: VERDICT_TONES[raw] || 'unknown' };
}

export function rowTone(e) {
  return verdictDisplay(e).tone;
}

export function scoreText(e) {
  if (isFailed(e) || isIndeterminate(e)) return '—';
  return typeof e?.score === 'number' ? String(Math.round(e.score * 100)) : '—';
}

export function issueCountText(e) {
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

export const fmtDepth = (b) => (typeof b === 'number' && b ? `${b} bit` : '—');
export const fmtRate = (r) => (typeof r !== 'number' || r <= 0 ? '—'
  : r % 1000 === 0 ? `${r / 1000} kHz` : `${(r / 1000).toFixed(1)} kHz`);

export function channelsText(meta) {
  const ch = meta?.canales;
  if (ch === 1) return 'Mono';
  if (ch === 2) return 'Stereo';
  if (typeof ch === 'number' && ch > 2) return `${ch} ch`;
  return '—';
}

export function ceilingText(e) {
  const s = e?.esp;
  if (!s || !Object.keys(s).length) return '—';
  if (s.error) return 'not analyzed';
  if (typeof s.techo_hz !== 'number' || s.techo_hz <= 0) return '—';
  const khz = `${(s.techo_hz / 1000).toFixed(1)} kHz`;
  if (typeof s.techo_rel_nyquist === 'number' && s.techo_rel_nyquist > 0) {
    return `${khz} (${Math.round(s.techo_rel_nyquist * 100)}% Nyq)`;
  }
  return khz;
}

export function cutoffText(e) {
  const s = e?.esp;
  if (!s || !Object.keys(s).length) return '—';
  if (s.error) return 'not analyzed';
  if (!s.corte_detectado) return 'no cut-off';
  const codes = Array.isArray(s.finding_codes) ? s.finding_codes : [];
  let cat = CUTOFF_LABELS[s.clase_corte] || 'cut-off';
  if (s.clase_corte === 'far_cutoff') {
    if (s.es_transferencia_dsd) cat = 'DSD/SACD passband';
    else if (s.rolloff_analogico_genuino) cat = 'natural analogue roll-off';
    else if (codes.includes('hires_upscale_cutoff')) cat = 'source Nyquist limit';
  }
  return s.frecuencia_corte ? `${cat} · ${(s.frecuencia_corte / 1000).toFixed(1)} kHz` : cat;
}

export function lsbText(e) {
  const b = e?.bdi;
  if (!b || !Object.keys(b).length) return '—';
  if (!b.aplica) return 'not applicable';
  if (b.lsbs === 'indeterminate') return 'indeterminate (insufficient signal)';
  if (!LSBS.includes(b.lsbs)) return '—';
  const eff = b.resolucion_efectiva_bits;
  const tot = e?.meta?.bits_per_sample;
  if (typeof eff === 'number' && typeof tot === 'number' && tot > 0) {
    return `${b.lsbs} · ${eff}/${tot} bits`;
  }
  return b.lsbs;
}

export function clippingText(e) {
  const c = e?.clip;
  if (!c || !Object.keys(c).length) return '—';
  const runs = c.runs_clip || 0;
  return c.hay_clipping || runs ? `${runs} run(s) at full scale` : 'no clipping';
}

export function md5Detail(e) {
  const m = e?.md5;
  if (!m || !Object.keys(m).length) return '—';
  const state = MD5_LABELS[m.estado] || '—';
  return m.calculado ? `${state} · ${String(m.calculado).slice(0, 8)}…` : state;
}

export function coherenceText(e) {
  const act = String(e?.album_coherence_action || '');
  if (act === 'rescued_lossless') return 'Verified by album coherence';
  if (act === 'convicted_hires_upscale') return 'Flagged by Hi-Res album quorum';
  if (act === 'convicted_lossy') return 'Flagged by lossy album quorum';
  if (e?.coherencia_album) return e.album_coherence_note || 'Applied';
  return '—';
}

export function inspectorEmptyState(e) {
  if (isIndeterminate(e)) {
    return ['Indeterminate: insufficient analyzable audio to issue a verdict.', 'unknown'];
  }
  if (isFailed(e)) {
    return ['Track could not be verified.', 'danger'];
  }
  return ['No anomalies detected', 'ok'];
}

export function integrityAxisLabel(e) {
  return INTEGRITY_AXIS_LABELS[e?.md5?.estado] || '-';
}

export function originAxisLabel(e) {
  const { label } = verdictDisplay(e);
  if (label === 'GENUINE LOSSLESS' || label === 'PROBABLY LOSSLESS') {
    return 'No lossy evidence detected';
  }
  if (label === 'PROBABLE UPSCALE') {
    return 'Lossy or upscale evidence detected';
  }
  if (label === 'SUSPICIOUS') {
    return 'Review recommended';
  }
  return 'Inconclusive';
}

export function integrityOriginCaveat(e) {
  const md5State = e?.md5?.estado;
  const { label } = verdictDisplay(e);
  if (md5State === 'match' && (label === 'PROBABLE UPSCALE' || label === 'SUSPICIOUS')) {
    return `${MATCH_FLAGGED_CAVEAT} ${BASE_AXIS_CAVEAT}`;
  }
  return BASE_AXIS_CAVEAT;
}
