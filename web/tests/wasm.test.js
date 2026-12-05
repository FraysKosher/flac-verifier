// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Native Node.js integration tests for the Rust/WASM SIMD128 Engine 17.6 module:
// verifies SIMD128 detection, 16-bit, 24-bit/96 kHz, and 32-bit (RFC 9639) FLAC
// decoding, album coherence, and spectrogram grid generation.

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadFlacVerifierWasm, supportsWasmSimd128 } from '../flac_verifier_wasm.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const wasmPath = path.join(here, '..', 'flac_verifier_wasm.wasm');

// Minimal deterministic uncompressed verbatim FLAC encoder supporting 16-bit,
// 24-bit, and 32-bit (RFC 9639) PCM for self-contained Node tests without ffmpeg.
function crc8(bytes) {
  let c = 0;
  for (const b of bytes) {
    c ^= b;
    for (let i = 0; i < 8; i++) c = (c & 0x80) ? ((c << 1) ^ 0x07) & 0xff : (c << 1) & 0xff;
  }
  return c;
}

function crc16(bytes) {
  let c = 0;
  for (const b of bytes) {
    c ^= b << 8;
    for (let i = 0; i < 8; i++) c = (c & 0x8000) ? ((c << 1) ^ 0x8005) & 0xffff : (c << 1) & 0xffff;
  }
  return c;
}

function makeSyntheticFlac({ sampleRate = 44100, bitsPerSample = 16, channels = 2, numFrames = 4096 } = {}) {
  const chunks = [];
  const push = (arr) => chunks.push(arr instanceof Uint8Array ? arr : Uint8Array.from(arr));

  // fLaC magic
  push([0x66, 0x4c, 0x61, 0x43]);

  // STREAMINFO block (last = 1, type = 0, length = 34)
  const si = new Uint8Array(34);
  const blockSize = 1024;
  si[0] = (blockSize >> 8) & 0xff;
  si[1] = blockSize & 0xff;
  si[2] = (blockSize >> 8) & 0xff;
  si[3] = blockSize & 0xff;
  // min/max frame size = 0 (bytes 4..9)
  // sample_rate (20 bits) | channels-1 (3 bits) | bps-1 (5 bits) | total_samples (36 bits)
  const sr = sampleRate & 0xfffff;
  const ch = (channels - 1) & 0x07;
  const bps = (bitsPerSample - 1) & 0x1f;
  const tot = BigInt(numFrames);
  si[10] = (sr >> 12) & 0xff;
  si[11] = (sr >> 4) & 0xff;
  si[12] = ((sr & 0x0f) << 4) | (ch << 1) | ((bps >> 4) & 0x01);
  si[13] = ((bps & 0x0f) << 4) | Number((tot >> 32n) & 0x0fn);
  si[14] = Number((tot >> 24n) & 0xffn);
  si[15] = Number((tot >> 16n) & 0xffn);
  si[16] = Number((tot >> 8n) & 0xffn);
  si[17] = Number(tot & 0xffn);
  // MD5 = zeros (absent)
  push([0x80, 0x00, 0x00, 0x22]);
  push(si);

  // Encode verbatim frames
  const sampleRateCode = sampleRate === 44100 ? 0x09 : sampleRate === 48000 ? 0x0a : sampleRate === 96000 ? 0x0b : 0x00;
  const bpsCode = bitsPerSample === 16 ? 0x04 : bitsPerSample === 24 ? 0x06 : 0x00; // 0 = get from STREAMINFO (RFC 9639 for 32-bit!)
  const bytesPerSample = bitsPerSample / 8;
  const amp = bitsPerSample === 16 ? 12000 : bitsPerSample === 24 ? 3000000 : 800000000;

  let seed = 0x12345678;
  const nextSample = () => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const u = (seed / 0x100000000) * 2 - 1;
    return Math.trunc(u * amp);
  };

  let frameNo = 0;
  for (let off = 0; off < numFrames; off += blockSize) {
    const n = Math.min(blockSize, numFrames - off);
    const frameBytes = [];
    // Frame header: sync (0xfff8), blocksize code (0x06 = 16-bit blocksize-1 at end), sr code
    frameBytes.push(0xff, 0xf8);
    frameBytes.push((0x07 << 4) | sampleRateCode);
    frameBytes.push(((channels - 1) << 4) | (bpsCode << 1));
    // UTF-8 coded frame number (frameNo < 128)
    frameBytes.push(frameNo & 0x7f);
    // 16-bit blocksize - 1
    const bs1 = n - 1;
    frameBytes.push((bs1 >> 8) & 0xff, bs1 & 0xff);
    // CRC-8
    frameBytes.push(crc8(frameBytes));

    // Subframes (all verbatim: 0 | 000001 | 0 = 0x02)
    for (let c = 0; c < channels; c++) {
      frameBytes.push(0x02);
      for (let i = 0; i < n; i++) {
        const s = nextSample();
        for (let b = bytesPerSample - 1; b >= 0; b--) {
          frameBytes.push((s >>> (b * 8)) & 0xff);
        }
      }
    }

    // CRC-16 footer
    const c16 = crc16(frameBytes);
    frameBytes.push((c16 >> 8) & 0xff, c16 & 0xff);
    push(frameBytes);
    frameNo++;
  }

  const totalLen = chunks.reduce((acc, c) => acc + c.length, 0);
  const out = new Uint8Array(totalLen);
  let pos = 0;
  for (const c of chunks) {
    out.set(c, pos);
    pos += c.length;
  }
  return out;
}

test('WASM SIMD128 is supported and loads Engine 17.6 cleanly', async () => {
  assert.equal(supportsWasmSimd128(), true);
  assert.ok(fs.existsSync(wasmPath), 'web/flac_verifier_wasm.wasm must exist');
  const engine = await loadFlacVerifierWasm(fs.readFileSync(wasmPath));
  assert.equal(engine.engineVersion, '17.6');
});

test('WASM analyzes 16-bit, 24-bit/96kHz, and 32-bit RFC 9639 FLACs plus coherence and spectrogram', async () => {
  const engine = await loadFlacVerifierWasm(fs.readFileSync(wasmPath));

  const f16 = makeSyntheticFlac({ sampleRate: 44100, bitsPerSample: 16, channels: 2, numFrames: 44100 });
  const r16 = engine.analyzeFlacBytes(f16, 'track_16bit.flac', { mode: 'full' });
  assert.equal(r16.error, undefined);
  assert.equal(r16.meta.bits_per_sample, 16);
  assert.equal(r16.meta.sample_rate, 44100);
  assert.ok(typeof r16.veredicto === 'string' && r16.veredicto.length > 0);
  assert.ok(typeof r16.score === 'number');

  const f24 = makeSyntheticFlac({ sampleRate: 96000, bitsPerSample: 24, channels: 2, numFrames: 48000 });
  const r24 = engine.analyzeFlacBytes(f24, 'track_24_96.flac', { mode: 'full' });
  assert.equal(r24.error, undefined);
  assert.equal(r24.meta.bits_per_sample, 24);
  assert.equal(r24.meta.sample_rate, 96000);
  assert.ok(typeof r24.veredicto === 'string' && r24.veredicto.length > 0);

  const f32 = makeSyntheticFlac({ sampleRate: 48000, bitsPerSample: 32, channels: 2, numFrames: 48000 });
  const r32 = engine.analyzeFlacBytes(f32, 'track_32bit.flac', { mode: 'full' });
  assert.equal(r32.error, undefined);
  assert.equal(r32.meta.bits_per_sample, 32);
  assert.equal(r32.meta.sample_rate, 48000);
  assert.ok(typeof r32.veredicto === 'string' && r32.veredicto.length > 0);

  // Album coherence executes strictly in WASM
  const coh = engine.applyAlbumCoherence([r16, r24]);
  assert.equal(coh.results.length, 2);

  // Spectrogram grid generation in WASM
  const grid = engine.computeSpectrogramGrid(f16, { width: 720, height: 320 });
  assert.equal(grid.width, 720);
  assert.equal(grid.height, 320);
  assert.equal(grid.sampleRate, 44100);
  assert.equal(grid.gridBytes.byteLength, 720 * 320);
  assert.equal(grid.gridBytes.byteOffset, 0);

  // Single-pass combined analysis + spectrogram must match two-pass bit-for-bit
  const combined = engine.analyzeFlacAndSpectrogram(f16, 'track_16bit.flac', {
    mode: 'full',
    width: 720,
    height: 320,
  });
  assert.deepEqual(combined.result, r16);
  assert.ok(combined.spec !== null);
  assert.equal(combined.spec.width, grid.width);
  assert.equal(combined.spec.height, grid.height);
  assert.equal(combined.spec.sampleRate, grid.sampleRate);
  assert.equal(combined.spec.durationS, grid.durationS);
  assert.equal(combined.spec.minDb, grid.minDb);
  assert.equal(combined.spec.maxDb, grid.maxDb);
  assert.equal(combined.spec.gridBytes.byteOffset, 0);
  assert.equal(combined.spec.gridBytes.byteLength, grid.gridBytes.byteLength);
  let maxPixelDiff = 0;
  for (let i = 0; i < grid.gridBytes.length; i++) {
    const d = Math.abs(combined.spec.gridBytes[i] - grid.gridBytes[i]);
    if (d > maxPixelDiff) maxPixelDiff = d;
  }
  assert.equal(maxPixelDiff, 0);

  // Invalid FLAC bytes return error JSON and null spectrogram cleanly
  const bad = engine.analyzeFlacAndSpectrogram(new Uint8Array([0, 1, 2, 3]), 'bad.flac');
  assert.ok(typeof bad.result.error === 'string' && bad.result.error.length > 0);
  assert.equal(bad.spec, null);
});

test('WASM buildDiagnosticJson sanitizes local paths and enforces 6500-char GitHub Issue URL cap', async () => {
  const engine = await loadFlacVerifierWasm(fs.readFileSync(wasmPath));
  const f16 = makeSyntheticFlac({ sampleRate: 44100, bitsPerSample: 16, channels: 2, numFrames: 44100 });
  const r16 = engine.analyzeFlacBytes(f16, 'C:\\Users\\Alice\\Music\\01 - Track.flac', { mode: 'full' });
  r16.ruta = 'C:\\Users\\Alice\\Music\\PrivateAlbum\\01 - Track.flac';

  const single = engine.buildDiagnosticJson({
    scope: 'track',
    app_version: '4.1.4',
    platform: 'Web (WASM SIMD128)',
    album_title: 'C:\\Users\\Alice\\Music\\PrivateAlbum',
    include_folder_names: true,
    track: r16,
    tracks: [r16],
  });
  assert.equal(single.payload.schema, 'flac-verifier-diagnostic-v1');
  assert.equal(single.payload.scope, 'track');
  assert.equal(single.payload.track.archivo, '01 - Track.flac');
  assert.equal(single.json_prefilled, true);
  assert.ok(single.issue_url.length <= 6500, `URL exceeded 6500 chars: ${single.issue_url.length}`);
  assert.ok(single.issue_url.includes('template=verdict-report.yml'));
  assert.ok(!single.json_compact.includes('Alice'));
  assert.ok(!single.json_compact.includes('C:\\\\'));
  assert.ok(!single.json_compact.includes('"ruta"'));

  const album = engine.buildDiagnosticJson({
    scope: 'album',
    app_version: '4.1.4',
    platform: 'Web (WASM SIMD128)',
    album_title: '/Users/bob/Desktop/TestAlbum',
    include_folder_names: true,
    tracks: [r16, r16],
  });
  assert.equal(album.payload.scope, 'album');
  assert.equal(album.json_prefilled, false);
  assert.equal(album.suggested_filename, 'TestAlbum - Diagnostic.json');
  assert.ok(album.issue_url.length <= 6500);
  assert.ok(!album.json_compact.includes('bob'));
});
