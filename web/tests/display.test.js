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

test('cutoffText, lsbText, ceilingText, channelsText, and coherenceText reflect Engine 17.5 telemetry', () => {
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
