// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Presentation coherence tests for Web UI display formatters.

import test from 'node:test';
import assert from 'node:assert/strict';
import {
  verdictDisplay,
  scoreText,
  issueCountText,
  matchesFilter,
  cutoffText,
  lsbText,
  ceilingText,
  channelsText,
  coherenceText,
  inspectorEmptyState,
  integrityAxisLabel,
  originAxisLabel,
  integrityOriginCaveat,
  fmtDepthMeta,
  containerLabel,
} from '../display.js';

test('PROBABLY LOSSLESS renders with ok tone and is not confused with warnings', () => {
  const res = { veredicto: 'PROBABLY LOSSLESS', score: 0.78, problemas: [] };
  assert.deepEqual(verdictDisplay(res), { label: 'PROBABLY LOSSLESS', tone: 'ok' });
  assert.equal(scoreText(res), '78');
  assert.equal(matchesFilter(res, 'suspicious'), false);
  assert.equal(matchesFilter(res, 'flagged'), false);
  assert.equal(matchesFilter(res, 'errors'), false);
});

test('CORRUPT MD5, digital silence, and indeterminate verdicts are cleanly separated', () => {
  const md5Bad = {
    veredicto: 'GENUINE LOSSLESS',
    score: 0.99,
    md5: { estado: 'mismatch' },
    problemas: ['Corrupt MD5'],
  };
  assert.deepEqual(verdictDisplay(md5Bad), { label: 'CORRUPT MD5', tone: 'danger' });
  assert.equal(scoreText(md5Bad), '—');
  assert.equal(matchesFilter(md5Bad, 'errors'), true);

  const silence = { error: 'Digital silence: no analyzable audio' };
  assert.deepEqual(verdictDisplay(silence), { label: 'INDETERMINATE', tone: 'unknown' });
  assert.equal(scoreText(silence), '—');
  assert.equal(issueCountText(silence), '0');
  assert.equal(matchesFilter(silence, 'errors'), false);
  assert.deepEqual(inspectorEmptyState(silence), [
    'Indeterminate: insufficient analyzable audio to issue a verdict.',
    'unknown',
  ]);

  const indet = { veredicto: 'indeterminate', score: 0.0, problemas: [] };
  assert.deepEqual(verdictDisplay(indet), { label: 'INDETERMINATE', tone: 'unknown' });
  assert.equal(scoreText(indet), '—');
  assert.equal(inspectorEmptyState(indet)[1], 'unknown');
});

test('cutoffText, lsbText, ceilingText, channelsText, and coherenceText reflect Engine 18.0 telemetry', () => {
  assert.equal(
    cutoffText({
      esp: { corte_detectado: true, clase_corte: 'far_cutoff', es_transferencia_dsd: true, frecuencia_corte: 22100 },
    }),
    'DSD/SACD passband · 22.1 kHz',
  );
  assert.equal(
    cutoffText({
      esp: { corte_detectado: true, clase_corte: 'far_cutoff', rolloff_analogico_genuino: true, frecuencia_corte: 21500 },
    }),
    'natural analogue roll-off · 21.5 kHz',
  );
  assert.equal(
    cutoffText({
      esp: { corte_detectado: true, clase_corte: 'far_cutoff', finding_codes: ['hires_upscale_cutoff'], frecuencia_corte: 22050 },
    }),
    'source Nyquist limit · 22.1 kHz',
  );
  assert.equal(
    lsbText({ meta: { bits_per_sample: 24 }, bdi: { aplica: true, lsbs: 'active', resolucion_efectiva_bits: 24 } }),
    'active · 24/24 bits',
  );
  assert.equal(
    lsbText({ meta: { bits_per_sample: 24 }, bdi: { aplica: true, lsbs: 'indeterminate' } }),
    'indeterminate (insufficient signal)',
  );
  assert.equal(ceilingText({ esp: { techo_hz: 22050, techo_rel_nyquist: 1.0 } }), '22.1 kHz (100% Nyq)');
  assert.equal(channelsText({ canales: 1 }), 'Mono');
  assert.equal(channelsText({ canales: 2 }), 'Stereo');
  assert.equal(channelsText({ canales: 6 }), '6 ch');
  assert.equal(coherenceText({ album_coherence_action: 'rescued_lossless' }), 'Verified by album coherence');
});

test('two-axis Stream Integrity (MD5) and Origin Analysis helpers preserve labels and caveats', () => {
  assert.equal(integrityAxisLabel({ md5: { estado: 'match' } }), 'Verified (MD5 match)');
  assert.equal(integrityAxisLabel({ md5: { estado: 'mismatch' } }), 'Corrupt (MD5 mismatch)');
  assert.equal(integrityAxisLabel({ md5: { estado: 'absent' } }), 'Not embedded (no MD5)');
  assert.equal(integrityAxisLabel({ md5: { estado: 'not_supported' } }), 'Not supported by container');
  assert.equal(integrityAxisLabel({ md5: { estado: 'unverifiable' } }), 'Not verifiable at bit depth');
  assert.equal(integrityAxisLabel({}), '-');
  assert.equal(containerLabel({ meta: { format: 'WAV' } }), 'WAV');
  assert.equal(containerLabel({ meta: { format: 'AIFF' } }), 'AIFF');
  assert.equal(containerLabel({ meta: { format: 'ALAC' } }), 'ALAC');
  assert.equal(containerLabel({ meta: { format: 'WavPack' } }), 'WavPack');
  assert.equal(containerLabel({ archivo: '01.m4a' }), 'ALAC');
  assert.equal(
    containerLabel({ archivo: '01.m4a', error: 'Lossy AAC inside .m4a container (not ALAC lossless)' }),
    'M4A (AAC)',
  );
  assert.equal(
    containerLabel({ archivo: '01.m4a', primary_finding: 'Lossy AAC (.m4a)' }),
    'M4A (AAC)',
  );
  assert.equal(containerLabel({ archivo: '02.wv' }), 'WavPack');
  assert.equal(containerLabel({ meta: {} }), 'FLAC');
  assert.equal(fmtDepthMeta({ bits_per_sample: 32, is_float_pcm: true }), '32 bit float');
  assert.equal(fmtDepthMeta({ bits_per_sample: 32, is_float_pcm: true }, 'es'), '32 bits float');

  assert.equal(originAxisLabel({ veredicto: 'GENUINE LOSSLESS' }), 'No lossy evidence detected');
  assert.equal(originAxisLabel({ veredicto: 'PROBABLY LOSSLESS' }), 'No lossy evidence detected');
  assert.equal(originAxisLabel({ veredicto: 'PROBABLE UPSCALE' }), 'Lossy or upscale evidence detected');
  assert.equal(originAxisLabel({ veredicto: 'SUSPICIOUS' }), 'Review recommended');
  assert.equal(originAxisLabel({ veredicto: 'indeterminate' }), 'Inconclusive');
  assert.equal(originAxisLabel({ error: 'Digital silence: no analyzable audio' }), 'Inconclusive');
  assert.equal(originAxisLabel({ error: 'Could not decode the audio' }), 'Inconclusive');
  assert.equal(originAxisLabel({ veredicto: 'GENUINE LOSSLESS', md5: { estado: 'mismatch' } }), 'Inconclusive');

  const cleanCaveat = integrityOriginCaveat({ veredicto: 'GENUINE LOSSLESS', md5: { estado: 'match' } });
  assert.match(cleanCaveat, /proves stream integrity rather than lossless provenance/);
  assert.match(cleanCaveat, /transparent lossy master/);
  assert.doesNotMatch(cleanCaveat, /detected lossy or upscaled evidence inside/);

  const upscaleCaveat = integrityOriginCaveat({ veredicto: 'PROBABLE UPSCALE', md5: { estado: 'match' } });
  assert.match(upscaleCaveat, /Stream integrity is intact \(MD5 verified\)/);
  assert.match(upscaleCaveat, /detected lossy or upscaled evidence inside/);
  assert.match(upscaleCaveat, /transparent lossy master/);

  const suspCaveat = integrityOriginCaveat({ veredicto: 'SUSPICIOUS', md5: { estado: 'match' } });
  assert.match(suspCaveat, /Stream integrity is intact \(MD5 verified\)/);
});
