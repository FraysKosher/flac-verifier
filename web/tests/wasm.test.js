// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Native Node.js integration tests for the Rust/WASM SIMD128 Engine 18.0 module:
// verifies SIMD128 detection, 16-bit, 24-bit/96 kHz, and 32-bit (RFC 9639) FLAC
// decoding, album coherence, and spectrogram grid generation.

import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { MessageChannel } from 'node:worker_threads';
import { loadFlacVerifierWasm, supportsWasmSimd128 } from '../flac_verifier_wasm.js';
import { createScheduler } from '../scheduler.js';
import { openCache, memoryBackend } from '../cache.js';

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

function makeSyntheticFlac({ sampleRate = 44100, bitsPerSample = 16, channels = 2, numFrames = 4096, includeMd5 = false } = {}) {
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
  // Reserve STREAMINFO; MD5 will be filled after frame generation when includeMd5 = true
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

  const md5 = includeMd5 ? crypto.createHash('md5') : null;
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
    const chSamples = Array.from({ length: channels }, () => new Int32Array(n));
    for (let c = 0; c < channels; c++) {
      frameBytes.push(0x02);
      for (let i = 0; i < n; i++) {
        const s = nextSample();
        chSamples[c][i] = s;
        for (let b = bytesPerSample - 1; b >= 0; b--) {
          frameBytes.push((s >>> (b * 8)) & 0xff);
        }
      }
    }
    if (md5) {
      const pcm = Buffer.allocUnsafe(n * channels * bytesPerSample);
      let w = 0;
      for (let i = 0; i < n; i++) {
        for (let c = 0; c < channels; c++) {
          const s = chSamples[c][i];
          for (let b = 0; b < bytesPerSample; b++) {
            pcm[w++] = (s >>> (b * 8)) & 0xff;
          }
        }
      }
      md5.update(pcm);
    }

    // CRC-16 footer
    const c16 = crc16(frameBytes);
    frameBytes.push((c16 >> 8) & 0xff, c16 & 0xff);
    push(frameBytes);
    frameNo++;
  }

  if (md5) {
    si.set(md5.digest(), 18);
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

test('WASM SIMD128 is supported and loads Engine 18.0 cleanly', async () => {
  assert.equal(supportsWasmSimd128(), true);
  assert.ok(fs.existsSync(wasmPath), 'web/flac_verifier_wasm.wasm must exist');
  const engine = await loadFlacVerifierWasm(fs.readFileSync(wasmPath));
  assert.equal(engine.engineVersion, '18.0');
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

function makeSyntheticWav16FromFlacSeed({ sampleRate = 44100, channels = 2, numFrames = 44100 } = {}) {
  const amp = 12000;
  let seed = 0x12345678;
  const nextSample = () => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const u = (seed / 0x100000000) * 2 - 1;
    return Math.trunc(u * amp);
  };
  const blockSize = 1024;
  const chArrays = Array.from({ length: channels }, () => new Int16Array(numFrames));
  for (let off = 0; off < numFrames; off += blockSize) {
    const n = Math.min(blockSize, numFrames - off);
    for (let c = 0; c < channels; c++) {
      for (let i = 0; i < n; i++) {
        chArrays[c][off + i] = nextSample();
      }
    }
  }
  const dataBytes = numFrames * channels * 2;
  const buf = Buffer.alloc(44 + dataBytes);
  buf.write('RIFF', 0, 'ascii');
  buf.writeUInt32LE(36 + dataBytes, 4);
  buf.write('WAVE', 8, 'ascii');
  buf.write('fmt ', 12, 'ascii');
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(1, 20);
  buf.writeUInt16LE(channels, 22);
  buf.writeUInt32LE(sampleRate, 24);
  buf.writeUInt32LE(sampleRate * channels * 2, 28);
  buf.writeUInt16LE(channels * 2, 32);
  buf.writeUInt16LE(16, 34);
  buf.write('data', 36, 'ascii');
  buf.writeUInt32LE(dataBytes, 40);
  let p = 44;
  for (let i = 0; i < numFrames; i++) {
    for (let c = 0; c < channels; c++) {
      buf.writeInt16LE(chArrays[c][i], p);
      p += 2;
    }
  }
  return new Uint8Array(buf);
}

function makeSyntheticAiff16FromFlacSeed({ sampleRate = 44100, channels = 2, numFrames = 44100 } = {}) {
  const amp = 12000;
  let seed = 0x12345678;
  const nextSample = () => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const u = (seed / 0x100000000) * 2 - 1;
    return Math.trunc(u * amp);
  };
  const blockSize = 1024;
  const chArrays = Array.from({ length: channels }, () => new Int16Array(numFrames));
  for (let off = 0; off < numFrames; off += blockSize) {
    const n = Math.min(blockSize, numFrames - off);
    for (let c = 0; c < channels; c++) {
      for (let i = 0; i < n; i++) {
        chArrays[c][off + i] = nextSample();
      }
    }
  }
  const pcmBytes = numFrames * channels * 2;
  const ssndSize = 8 + pcmBytes;
  const formSize = 4 + (8 + 18) + (8 + ssndSize);
  const buf = Buffer.alloc(8 + formSize);
  buf.write('FORM', 0, 'ascii');
  buf.writeUInt32BE(formSize, 4);
  buf.write('AIFF', 8, 'ascii');
  buf.write('COMM', 12, 'ascii');
  buf.writeUInt32BE(18, 16);
  buf.writeUInt16BE(channels, 20);
  buf.writeUInt32BE(numFrames, 22);
  buf.writeUInt16BE(16, 26);
  // 44100 Hz as IEEE 754 80-bit extended: 40 0E AC 44 00 00 00 00 00 00
  const srExt = Buffer.from([0x40, 0x0e, 0xac, 0x44, 0, 0, 0, 0, 0, 0]);
  srExt.copy(buf, 28);
  buf.write('SSND', 38, 'ascii');
  buf.writeUInt32BE(ssndSize, 42);
  buf.writeUInt32BE(0, 46);
  buf.writeUInt32BE(0, 50);
  let p = 54;
  for (let i = 0; i < numFrames; i++) {
    for (let c = 0; c < channels; c++) {
      buf.writeInt16BE(chArrays[c][i], p);
      p += 2;
    }
  }
  return new Uint8Array(buf);
}

test('WASM analyzes WAV and AIFF with bit-exact FLAC parity and md5.estado = not_supported', async () => {
  const engine = await loadFlacVerifierWasm(fs.readFileSync(wasmPath));
  const flacBytes = makeSyntheticFlac({ sampleRate: 44100, bitsPerSample: 16, channels: 2, numFrames: 44100 });
  const wavBytes = makeSyntheticWav16FromFlacSeed({ sampleRate: 44100, channels: 2, numFrames: 44100 });
  const aiffBytes = makeSyntheticAiff16FromFlacSeed({ sampleRate: 44100, channels: 2, numFrames: 44100 });

  const flacOut = engine.analyzeFlacAndSpectrogram(flacBytes, 'ref.flac', { mode: 'full', width: 128, height: 64 });
  const wavOut = engine.analyzeFlacAndSpectrogram(wavBytes, 'ref.wav', { mode: 'full', width: 128, height: 64 });
  const aiffOut = engine.analyzeFlacAndSpectrogram(aiffBytes, 'ref.aiff', { mode: 'full', width: 128, height: 64 });

  for (const [label, out, expectedFmt] of [['WAV', wavOut, 'WAV'], ['AIFF', aiffOut, 'AIFF']]) {
    assert.equal(out.result.error, undefined, `${label} must decode without error`);
    assert.equal(out.result.meta.format, expectedFmt);
    assert.equal(out.result.md5.estado, 'not_supported');
    assert.equal(out.result.veredicto, flacOut.result.veredicto);
    assert.equal(out.result.score, flacOut.result.score);
    assert.deepEqual(out.result.esp.finding_codes, flacOut.result.esp.finding_codes);
    assert.deepEqual(out.result.dr, flacOut.result.dr);
    assert.deepEqual(out.result.bdi, flacOut.result.bdi);
    assert.ok(out.spec !== null);
    let maxPixelDiff = 0;
    for (let i = 0; i < flacOut.spec.gridBytes.length; i++) {
      const d = Math.abs(out.spec.gridBytes[i] - flacOut.spec.gridBytes[i]);
      if (d > maxPixelDiff) maxPixelDiff = d;
    }
    assert.equal(maxPixelDiff, 0, `${label} spectrogram must match FLAC bit-for-bit`);
  }
});

test('WASM evaluates CC0 demo comparison samples cleanly (GENUINE LOSSLESS vs PROBABLE UPSCALE)', async () => {
  const engine = await loadFlacVerifierWasm(fs.readFileSync(wasmPath));
  const samplesDir = path.join(here, '..', 'samples');

  const losslessBytes = fs.readFileSync(path.join(samplesDir, 'demo_lossless_reference.flac'));
  const losslessRes = engine.analyzeFlacBytes(losslessBytes, 'demo_lossless_reference.flac', { mode: 'full' });
  assert.equal(losslessRes.error, undefined);
  assert.equal(losslessRes.veredicto, 'GENUINE LOSSLESS');
  assert.equal(losslessRes.score, 1.0);
  assert.equal(losslessRes.md5.estado, 'match');

  const mp3TranscodeBytes = fs.readFileSync(path.join(samplesDir, 'demo_mp3_320_transcode.flac'));
  const mp3Res = engine.analyzeFlacBytes(mp3TranscodeBytes, 'demo_mp3_320_transcode.flac', { mode: 'full' });
  assert.equal(mp3Res.error, undefined);
  assert.equal(mp3Res.veredicto, 'PROBABLE UPSCALE');
  assert.equal(mp3Res.score, 0.0);
  assert.equal(mp3Res.md5.estado, 'match');
  assert.equal(mp3Res.esp.mdct_lattice_detected, true);
});

test('WASM decodes ID3v2.3 + ID3v1 wrapped FLAC cleanly with MD5 match and wrapper note', async () => {
  const engine = await loadFlacVerifierWasm(fs.readFileSync(wasmPath));
  const flacBytes = makeSyntheticFlac({
    sampleRate: 44100,
    bitsPerSample: 16,
    channels: 2,
    numFrames: 44100,
    includeMd5: true,
  });

  // Leading ID3v2.3.0 header (10 bytes) + 128-byte payload (syncsafe 128 = 0x00 0x00 0x01 0x00)
  const id3v2PayloadLen = 128;
  const id3v2 = new Uint8Array(10 + id3v2PayloadLen);
  id3v2.set([0x49, 0x44, 0x33, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00], 0);
  // Trailing 128-byte ID3v1 TAG trailer
  const id3v1 = new Uint8Array(128);
  id3v1.set([0x54, 0x41, 0x47], 0);

  const wrapped = new Uint8Array(id3v2.length + flacBytes.length + id3v1.length);
  wrapped.set(id3v2, 0);
  wrapped.set(flacBytes, id3v2.length);
  wrapped.set(id3v1, id3v2.length + flacBytes.length);

  const res = engine.analyzeFlacBytes(wrapped, 'wrapped_id3.flac', { mode: 'full' });
  assert.equal(res.error, undefined);
  assert.equal(res.veredicto, 'GENUINE LOSSLESS');
  assert.equal(res.md5.estado, 'match');
  assert.ok(
    Array.isArray(res.notes)
      && res.notes.some(
        (n) => n.includes('Non-standard FLAC wrapper detected')
          && n.includes('ID3v2 header 138 bytes')
          && n.includes('trailing 128-byte ID3v1 tag'),
      ),
    `expected skipped wrapper note in notes, got: ${JSON.stringify(res.notes)}`,
  );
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

test('WASM reusable input buffer retains <= 8 MiB and shrinks after > 8 MiB calls', async () => {
  const wasmBytes = fs.readFileSync(wasmPath);
  const { instance } = await WebAssembly.instantiate(wasmBytes, {});
  const ex = instance.exports;
  const maxRetained = 8 * 1024 * 1024;

  const p1 = ex.fv_ensure_input_buf(1024 * 1024) >>> 0;
  assert.ok(p1 !== 0);
  const cap1 = ex.fv_input_buf_cap() >>> 0;
  assert.ok(cap1 >= 1024 * 1024 && cap1 <= maxRetained);

  ex.fv_input_buf_release();
  assert.equal(ex.fv_input_buf_cap() >>> 0, cap1);

  const p2 = ex.fv_ensure_input_buf(512 * 1024) >>> 0;
  assert.equal(p2, p1, 'buffer <= retained capacity must reuse pointer without reallocating');

  const pBig = ex.fv_ensure_input_buf(maxRetained + 65536) >>> 0;
  assert.ok(pBig !== 0);
  assert.ok((ex.fv_input_buf_cap() >>> 0) > maxRetained);

  ex.fv_input_buf_release();
  assert.ok((ex.fv_input_buf_cap() >>> 0) <= maxRetained, 'buffer > 8 MiB must shrink on release');

  const engine = await loadFlacVerifierWasm(wasmBytes);
  const f16 = makeSyntheticFlac({ sampleRate: 44100, bitsPerSample: 16, channels: 2, numFrames: 4096 });
  engine.analyzeFlacBytes(f16, 'reuse.flac', { mode: 'full' });
  assert.ok(engine.inputBufferCapacity() > 0 && engine.inputBufferCapacity() <= maxRetained);
});

test('WASM gridBytes ArrayBuffer is transferable zero-copy and applyAlbumCoherenceJson matches', async () => {
  const engine = await loadFlacVerifierWasm(fs.readFileSync(wasmPath));
  const f16 = makeSyntheticFlac({ sampleRate: 44100, bitsPerSample: 16, channels: 2, numFrames: 44100 });
  const f24 = makeSyntheticFlac({ sampleRate: 96000, bitsPerSample: 24, channels: 2, numFrames: 48000 });

  const combined = engine.analyzeFlacAndSpectrogram(f16, 'transfer.flac', {
    mode: 'full',
    width: 720,
    height: 320,
  });
  assert.ok(combined.spec !== null);
  const expectedCopy = new Uint8Array(combined.spec.gridBytes);
  assert.equal(combined.spec.gridBytes.byteOffset, 0);
  assert.equal(combined.spec.gridBytes.buffer.byteLength, expectedCopy.byteLength);

  const { port1, port2 } = new MessageChannel();
  const received = await new Promise((resolve) => {
    port2.once('message', (msg) => resolve(msg));
    port1.postMessage(combined.spec, [combined.spec.gridBytes.buffer]);
  });
  port1.close();
  port2.close();

  assert.equal(combined.spec.gridBytes.buffer.byteLength, 0, 'sender ArrayBuffer should be neutered');
  assert.deepEqual(received.gridBytes, expectedCopy);

  const r24 = engine.analyzeFlacBytes(f24, 't24.flac', { mode: 'full' });
  const objOut = engine.applyAlbumCoherence([combined.result, r24]);
  const rawOut = engine.applyAlbumCoherenceJson(JSON.stringify([combined.result, r24]));
  assert.deepEqual(rawOut, objOut);
});

test('scheduler skips disposition RPC when attached, bounds prefetch, and orders overlapping albums', async () => {
  let dispositionCalls = 0;
  let inFlightPrefetches = 0;
  let maxInFlightPrefetches = 0;
  const maxConcurrentBytes = { cur: 0, max: 0 };

  const albums = ['AlbumA', 'AlbumB', 'AlbumC'].map((alb) => ({
    key: alb,
    label: alb,
    tracks: Array.from({ length: 4 }, (_, i) => {
      const name = `0${i + 1}.flac`;
      const size = 20 * 1024 * 1024; // 20 MiB -> max 2 files (40 MiB <= 64 MiB)
      return {
        relPath: `${alb}/${name}`,
        vpath: `/albums/${alb}/${name}`,
        file: {
          name,
          size,
          lastModified: 1,
          async arrayBuffer() {
            inFlightPrefetches += 1;
            maxConcurrentBytes.cur += size;
            maxInFlightPrefetches = Math.max(maxInFlightPrefetches, inFlightPrefetches);
            maxConcurrentBytes.max = Math.max(maxConcurrentBytes.max, maxConcurrentBytes.cur);
            await new Promise((r) => setTimeout(r, 2));
            inFlightPrefetches -= 1;
            maxConcurrentBytes.cur -= size;
            return new ArrayBuffer(8);
          },
        },
      };
    }),
  }));

  const events = [];
  const workerFactory = () => ({
    terminated: false,
    terminate() { this.terminated = true; },
    postMessage(m) {
      if (this.terminated) return;
      const reply = (d, delay = 1) => setTimeout(() => !this.terminated && this.onmessage({ data: d }), delay);
      if (m.type === 'init') return reply({ type: 'ready', engineVersion: '18.0' });
      if (m.type === 'analyze') {
        // Make AlbumA slower than AlbumB to exercise overlapping completion order.
        const delay = m.vpath.includes('AlbumA') ? 12 : 2;
        return reply({
          type: 'result',
          id: m.id,
          json: JSON.stringify({ ruta: m.vpath, veredicto: 'GENUINE LOSSLESS' }),
          png: null,
          spec: null,
          disposition: 'deferred',
        }, delay);
      }
      if (m.fn === 'sort_names') {
        return reply({ type: 'return', id: m.id, value: JSON.stringify(JSON.parse(m.args[0]).sort()) });
      }
      if (m.fn === 'disposition') {
        dispositionCalls += 1;
        return reply({ type: 'return', id: m.id, value: 'deferred' });
      }
      if (m.fn === 'album_coherence') {
        return reply({ type: 'return', id: m.id, value: m.args[0] });
      }
    },
  });

  const sched = createScheduler({
    workerFactory,
    poolSize: 4,
    cache: openCache(memoryBackend()),
    onEvent: (e) => events.push(e),
    base: '/',
  });
  await sched.run(albums, { mode: 'full', seconds: 15, ignoreCache: true });

  assert.equal(dispositionCalls, 0, 'disposition RPC must be skipped when worker attaches disposition');
  assert.ok(maxInFlightPrefetches <= 2, `expected <= 2 concurrent prefetches, got ${maxInFlightPrefetches}`);
  assert.ok(maxConcurrentBytes.max <= 64 * 1024 * 1024, `prefetch exceeded 64 MiB: ${maxConcurrentBytes.max}`);

  const doneOrder = events.filter((e) => e.type === 'album-done').map((e) => e.album);
  assert.deepEqual(doneOrder, ['AlbumA', 'AlbumB', 'AlbumC']);
  const trackAlbums = events.filter((e) => e.type === 'track').map((e) => e.album);
  assert.deepEqual(trackAlbums, [
    'AlbumA', 'AlbumA', 'AlbumA', 'AlbumA',
    'AlbumB', 'AlbumB', 'AlbumB', 'AlbumB',
    'AlbumC', 'AlbumC', 'AlbumC', 'AlbumC',
  ]);
});

const PARITY_CORPUS_DIR = process.env.FLAC_VERIFIER_PARITY_CORPUS_DIR || '';
const BASELINE_NDJSON = process.env.FLAC_VERIFIER_BASELINE_NDJSON || '';
const BASELINE_GRIDS_DIR = process.env.FLAC_VERIFIER_BASELINE_GRIDS_DIR || '';
const HAS_PARITY_BASELINE = Boolean(
  PARITY_CORPUS_DIR
  && BASELINE_NDJSON
  && fs.existsSync(PARITY_CORPUS_DIR)
  && fs.existsSync(BASELINE_NDJSON),
);

test('WASM matches baseline album verdicts, scores, and spectrogram grids (<= 1 ULP)', {
  skip: !HAS_PARITY_BASELINE && 'Set FLAC_VERIFIER_PARITY_CORPUS_DIR and FLAC_VERIFIER_BASELINE_NDJSON to run corpus parity test',
}, async () => {
  const engine = await loadFlacVerifierWasm(fs.readFileSync(wasmPath));
  const baselineByFile = new Map();
  for (const line of fs.readFileSync(BASELINE_NDJSON, 'utf8').trim().split(/\r?\n/)) {
    const obj = JSON.parse(line);
    if (obj.tipo === 'resultado') baselineByFile.set(obj.archivo, obj);
  }

  const files = fs.readdirSync(PARITY_CORPUS_DIR)
    .filter((f) => f.toLowerCase().endsWith('.flac'))
    .sort();
  assert.ok(files.length > 0, 'expected at least one .flac file in parity corpus directory');

  const checkGrids = Boolean(BASELINE_GRIDS_DIR && fs.existsSync(BASELINE_GRIDS_DIR));
  const trackResults = [];
  for (const fname of files) {
    const raw = fs.readFileSync(path.join(PARITY_CORPUS_DIR, fname));
    const { result, spec } = engine.analyzeFlacAndSpectrogram(raw, fname, {
      mode: 'full',
      width: 720,
      height: 320,
    });
    result.ruta = `/albums/parity/${fname}`;
    trackResults.push(result);

    if (checkGrids) {
      assert.ok(spec !== null, `expected spectrogram for ${fname}`);
      const stem = path.parse(fname).name;
      const gridPath = path.join(BASELINE_GRIDS_DIR, `${stem}.grid.bin`);
      if (fs.existsSync(gridPath)) {
        const baseGrid = fs.readFileSync(gridPath);
        assert.equal(spec.gridBytes.length, baseGrid.length);
        let maxPixelDiff = 0;
        for (let i = 0; i < baseGrid.length; i++) {
          const d = Math.abs(spec.gridBytes[i] - baseGrid[i]);
          if (d > maxPixelDiff) maxPixelDiff = d;
        }
        // Native x86_64 baseline uses FMA while wasm32 simd128 rounds per-op (<= 1 ULP at u8 bin boundary).
        assert.ok(maxPixelDiff <= 1, `expected maxPixelDiff <= 1 for ${fname}, got ${maxPixelDiff}`);
      }
    }
  }

  const coh = engine.applyAlbumCoherence(trackResults);
  for (const res of coh.results) {
    const base = baselineByFile.get(res.archivo);
    assert.ok(base, `missing baseline entry for ${res.archivo}`);
    assert.equal(res.veredicto, base.veredicto, `veredicto mismatch for ${res.archivo}`);
    assert.equal(res.score, base.score, `score mismatch for ${res.archivo}`);
    assert.deepEqual(res.esp.finding_codes, base.esp.finding_codes);
    assert.deepEqual(res.esp.familias_evidencia_lossy, base.esp.familias_evidencia_lossy);
    assert.deepEqual(res.md5, base.md5);
    assert.deepEqual(res.accuraterip, base.accuraterip);
    assert.deepEqual(res.bdi, base.bdi);
    assert.deepEqual(res.clip, base.clip);
    assert.equal(res.coherencia_album ?? false, base.coherencia_album ?? false);
    assert.equal(res.album_coherence_action ?? null, base.album_coherence_action ?? null);
  }
});

// ─── STAGE 2: ALAC (.m4a), AAC-IN-.m4a, AND WAVPACK (.wv) WASM TESTS ─────────

function genFlacSeedStereo16(numFrames = 44100) {
  const amp = 12000;
  let seed = 0x12345678;
  const nextSample = () => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const u = (seed / 0x100000000) * 2 - 1;
    return Math.trunc(u * amp);
  };
  const ch0 = new Int16Array(numFrames);
  const ch1 = new Int16Array(numFrames);
  const blockSize = 1024;
  for (let off = 0; off < numFrames; off += blockSize) {
    const n = Math.min(blockSize, numFrames - off);
    for (let i = 0; i < n; i++) ch0[off + i] = nextSample();
    for (let i = 0; i < n; i++) ch1[off + i] = nextSample();
  }
  return [ch0, ch1];
}

function mp4Box(fourcc, payload) {
  const out = Buffer.allocUnsafe(8 + payload.length);
  out.writeUInt32BE(8 + payload.length, 0);
  out.write(fourcc, 4, 'ascii');
  Buffer.from(payload).copy(out, 8);
  return out;
}

function mp4FullBox(fourcc, ver, flags, payload) {
  const body = Buffer.allocUnsafe(4 + payload.length);
  body[0] = ver;
  body[1] = (flags >> 16) & 0xff;
  body[2] = (flags >> 8) & 0xff;
  body[3] = flags & 0xff;
  Buffer.from(payload).copy(body, 4);
  return mp4Box(fourcc, body);
}

function makeSyntheticAlac16FromFlacSeed({ sampleRate = 44100, numFrames = 44100 } = {}) {
  const [ch0, ch1] = genFlacSeedStereo16(numFrames);
  const frameLen = 4096;
  const packets = [];
  const durs = [];

  for (let pos = 0; pos < numFrames; pos += frameLen) {
    const nf = Math.min(frameLen, numFrames - pos);
    const isPartial = nf !== frameLen ? 1 : 0;
    const bytes = [];
    let cur = 0;
    let used = 0;
    const writeBits = (val, n) => {
      for (let s = n - 1; s >= 0; s--) {
        cur = (cur << 1) | ((val >>> s) & 1);
        used += 1;
        if (used === 8) {
          bytes.push(cur);
          cur = 0;
          used = 0;
        }
      }
    };
    writeBits(1, 3); // CPE
    writeBits(0, 4);
    writeBits(0, 12);
    writeBits(isPartial, 1);
    writeBits(0, 2);
    writeBits(1, 1); // uncompressed
    if (isPartial) writeBits(nf >>> 0, 32);
    for (let i = 0; i < nf; i++) {
      writeBits(ch0[pos + i] & 0xffff, 16);
      writeBits(ch1[pos + i] & 0xffff, 16);
    }
    writeBits(7, 3);
    if (used > 0) bytes.push(cur << (8 - used));
    packets.push(Buffer.from(bytes));
    durs.push(nf);
  }

  const cookie = Buffer.alloc(24);
  cookie.writeUInt32BE(frameLen, 0);
  cookie[5] = 16;
  cookie[6] = 40;
  cookie[7] = 10;
  cookie[8] = 14;
  cookie[9] = 2;
  cookie.writeUInt16BE(255, 10);
  cookie.writeUInt32BE(sampleRate, 20);
  const alacBox = mp4FullBox('alac', 0, 0, cookie);

  const entry = Buffer.alloc(28 + alacBox.length);
  entry.writeUInt16BE(1, 6);
  entry.writeUInt16BE(2, 16);
  entry.writeUInt16BE(16, 18);
  entry.writeUInt32BE((sampleRate << 16) >>> 0, 24);
  alacBox.copy(entry, 28);
  const stsdP = Buffer.alloc(4 + 8 + entry.length);
  stsdP.writeUInt32BE(1, 0);
  mp4Box('alac', entry).copy(stsdP, 4);
  const stsd = mp4FullBox('stsd', 0, 0, stsdP);

  const sttsRuns = [];
  for (const d of durs) {
    if (sttsRuns.length && sttsRuns[sttsRuns.length - 1][1] === d) sttsRuns[sttsRuns.length - 1][0] += 1;
    else sttsRuns.push([1, d]);
  }
  const sttsP = Buffer.alloc(4 + sttsRuns.length * 8);
  sttsP.writeUInt32BE(sttsRuns.length, 0);
  sttsRuns.forEach(([c, d], i) => {
    sttsP.writeUInt32BE(c, 4 + i * 8);
    sttsP.writeUInt32BE(d, 8 + i * 8);
  });
  const stts = mp4FullBox('stts', 0, 0, sttsP);

  const stszP = Buffer.alloc(8 + packets.length * 4);
  stszP.writeUInt32BE(0, 0);
  stszP.writeUInt32BE(packets.length, 4);
  packets.forEach((p, i) => stszP.writeUInt32BE(p.length, 8 + i * 4));
  const stsz = mp4FullBox('stsz', 0, 0, stszP);

  const stscP = Buffer.alloc(16);
  stscP.writeUInt32BE(1, 0);
  stscP.writeUInt32BE(1, 4);
  stscP.writeUInt32BE(packets.length, 8);
  stscP.writeUInt32BE(1, 12);
  const stsc = mp4FullBox('stsc', 0, 0, stscP);

  const ftyp = mp4Box('ftyp', Buffer.from('M4A \0\0\0\0M4A isom', 'latin1'));
  const mdatPayload = Buffer.concat(packets);
  const mdat = mp4Box('mdat', mdatPayload);

  const makeMoov = (chunkOff) => {
    const stcoP = Buffer.alloc(8);
    stcoP.writeUInt32BE(1, 0);
    stcoP.writeUInt32BE(chunkOff, 4);
    const stco = mp4FullBox('stco', 0, 0, stcoP);
    const stbl = mp4Box('stbl', Buffer.concat([stsd, stts, stsc, stsz, stco]));
    const minf = mp4Box('minf', stbl);
    const mdhdP = Buffer.alloc(20);
    mdhdP.writeUInt32BE(sampleRate, 8);
    mdhdP.writeUInt32BE(numFrames, 12);
    const mdhd = mp4FullBox('mdhd', 0, 0, mdhdP);
    const hdlrP = Buffer.concat([Buffer.alloc(4), Buffer.from('soun'), Buffer.alloc(12), Buffer.from('Audio\0')]);
    const hdlr = mp4FullBox('hdlr', 0, 0, hdlrP);
    const mdia = mp4Box('mdia', Buffer.concat([mdhd, hdlr, minf]));
    return mp4Box('moov', mp4Box('trak', mdia));
  };

  const dummyMoov = makeMoov(0);
  const chunkOff = ftyp.length + dummyMoov.length + 8;
  return new Uint8Array(Buffer.concat([ftyp, makeMoov(chunkOff), mdat]));
}

function makeSyntheticAacM4a() {
  const ftyp = mp4Box('ftyp', Buffer.from('M4A \0\0\0\0M4A mp42', 'latin1'));
  const entry = Buffer.alloc(28);
  entry.writeUInt16BE(1, 6);
  entry.writeUInt16BE(2, 16);
  entry.writeUInt16BE(16, 18);
  entry.writeUInt32BE((44100 << 16) >>> 0, 24);
  const stsdP = Buffer.alloc(4 + 8 + entry.length);
  stsdP.writeUInt32BE(1, 0);
  mp4Box('mp4a', entry).copy(stsdP, 4);
  const stsd = mp4FullBox('stsd', 0, 0, stsdP);
  const stts = mp4FullBox('stts', 0, 0, Buffer.from([0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 4, 0]));
  const stsc = mp4FullBox('stsc', 0, 0, Buffer.from([0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1]));
  const stsz = mp4FullBox('stsz', 0, 0, Buffer.from([0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 16]));
  const stco = mp4FullBox('stco', 0, 0, Buffer.from([0, 0, 0, 1, 0, 0, 0, 128]));
  const minf = mp4Box('minf', mp4Box('stbl', Buffer.concat([stsd, stts, stsc, stsz, stco])));
  const hdlr = mp4FullBox('hdlr', 0, 0, Buffer.concat([Buffer.alloc(4), Buffer.from('soun'), Buffer.alloc(13)]));
  const mdia = mp4Box('mdia', Buffer.concat([mp4FullBox('mdhd', 0, 0, Buffer.alloc(20)), hdlr, minf]));
  return new Uint8Array(Buffer.concat([ftyp, mp4Box('moov', mp4Box('trak', mdia))]));
}

function makeWvSubBlock(funcId, data) {
  const odd = data.length % 2 === 1;
  const words = Math.ceil(data.length / 2);
  let id = funcId & 0x3f;
  if (odd) id |= 0x40;
  const hdr = [];
  if (words > 255) {
    id |= 0x80;
    hdr.push(id, words & 0xff, (words >>> 8) & 0xff, (words >>> 16) & 0xff);
  } else {
    hdr.push(id, words);
  }
  const pad = odd ? Buffer.from([0]) : Buffer.alloc(0);
  return Buffer.concat([Buffer.from(hdr), Buffer.from(data), pad]);
}

function makeWvpkBlock(totalSamples, blockIndex, blockSamples, flags, crc, payload) {
  const hdr = Buffer.alloc(32);
  hdr.write('wvpk', 0, 'ascii');
  hdr.writeUInt32LE(24 + payload.length, 4);
  hdr.writeUInt16LE(0x0410, 8);
  hdr[10] = 0;
  hdr[11] = 0;
  hdr.writeUInt32LE(totalSamples >>> 0, 12);
  hdr.writeUInt32LE(blockIndex >>> 0, 16);
  hdr.writeUInt32LE(blockSamples >>> 0, 20);
  hdr.writeUInt32LE(flags >>> 0, 24);
  hdr.writeUInt32LE(crc >>> 0, 28);
  return Buffer.concat([hdr, payload]);
}

function encodeWvLosslessStereoWords(ch0, ch1, start, nf) {
  const tokens = [];
  const med = [[0, 0, 0], [0, 0, 0]];
  for (let i = 0; i < nf; i++) {
    for (let ch = 0; ch < 2; ch++) {
      const w = ch === 0 ? ch0[start + i] : ch1[start + i];
      const sign = w < 0 ? 1 : 0;
      const code = w < 0 ? ((~w) >>> 0) : (w >>> 0);
      const m0 = (med[ch][0] >>> 4) + 1;
      const m1 = (med[ch][1] >>> 4) + 1;
      const m2 = (med[ch][2] >>> 4) + 1;
      let oc;
      let low;
      let high;
      if (code < m0) {
        med[ch][0] = Math.max(0, med[ch][0] - (((med[ch][0] + 126) >>> 7) * 2));
        oc = 0;
        low = 0;
        high = m0 - 1;
      } else if (code < m0 + m1) {
        med[ch][0] = (med[ch][0] + (((med[ch][0] + 128) >>> 7) * 5)) >>> 0;
        med[ch][1] = Math.max(0, med[ch][1] - (((med[ch][1] + 62) >>> 6) * 2));
        oc = 1;
        low = m0;
        high = m0 + m1 - 1;
      } else if (code < m0 + m1 + m2) {
        med[ch][0] = (med[ch][0] + (((med[ch][0] + 128) >>> 7) * 5)) >>> 0;
        med[ch][1] = (med[ch][1] + (((med[ch][1] + 64) >>> 6) * 5)) >>> 0;
        med[ch][2] = Math.max(0, med[ch][2] - (((med[ch][2] + 30) >>> 5) * 2));
        oc = 2;
        low = m0 + m1;
        high = m0 + m1 + m2 - 1;
      } else {
        oc = 2 + Math.floor((code - m0 - m1) / m2);
        low = m0 + m1 + (oc - 2) * m2;
        high = low + m2 - 1;
        med[ch][0] = (med[ch][0] + (((med[ch][0] + 128) >>> 7) * 5)) >>> 0;
        med[ch][1] = (med[ch][1] + (((med[ch][1] + 64) >>> 6) * 5)) >>> 0;
        med[ch][2] = (med[ch][2] + (((med[ch][2] + 32) >>> 5) * 5)) >>> 0;
      }
      tokens.push({ oc, rem: code - low, maxcode: high - low, sign });
    }
  }

  const out = [];
  let sr = 0;
  let bc = 0;
  const putBit = (bit) => {
    sr |= (bit & 1) << bc;
    bc += 1;
    if (bc === 8) {
      out.push(sr);
      sr = 0;
      bc = 0;
    }
  };
  const putBits = (val, n) => {
    for (let i = 0; i < n; i++) putBit((val >>> i) & 1);
  };
  const writeRaw = (raw) => {
    if (raw < 16) {
      for (let i = 0; i < raw; i++) putBit(1);
      putBit(0);
    } else {
      for (let i = 0; i < 16; i++) putBit(1);
      putBit(0);
      const rem = raw - 16;
      if (rem < 2) {
        for (let i = 0; i < rem; i++) putBit(1);
        putBit(0);
      } else {
        const cbits = 32 - Math.clz32(rem);
        for (let i = 0; i < cbits; i++) putBit(1);
        putBit(0);
        putBits(rem, cbits - 1);
      }
    }
  };
  const writeCode = (code, maxcode) => {
    if (maxcode === 0) return;
    const bitcount = 32 - Math.clz32(maxcode);
    const extras = (1 << bitcount) - maxcode - 1;
    if (code < extras) {
      putBits(code, bitcount - 1);
    } else {
      const shifted = code + extras;
      putBits(shifted >>> 1, bitcount - 1);
      putBit(shifted & 1);
    }
  };

  const mSim = [[0, 0, 0], [0, 0, 0]];
  let hZero = false;
  let hOne = false;
  for (let idx = 0; idx < tokens.length; idx++) {
    const ch = idx % 2;
    const tok = tokens[idx];
    if (ch === 0 && (mSim[0][0] & ~1) === 0 && !hZero && !hOne && (mSim[1][0] & ~1) === 0) {
      putBit(0);
    }
    if (tok.oc === 0) {
      mSim[ch][0] = Math.max(0, mSim[ch][0] - (((mSim[ch][0] + 126) >>> 7) * 2));
    } else if (tok.oc === 1) {
      mSim[ch][0] = (mSim[ch][0] + (((mSim[ch][0] + 128) >>> 7) * 5)) >>> 0;
      mSim[ch][1] = Math.max(0, mSim[ch][1] - (((mSim[ch][1] + 62) >>> 6) * 2));
    } else if (tok.oc === 2) {
      mSim[ch][0] = (mSim[ch][0] + (((mSim[ch][0] + 128) >>> 7) * 5)) >>> 0;
      mSim[ch][1] = (mSim[ch][1] + (((mSim[ch][1] + 64) >>> 6) * 5)) >>> 0;
      mSim[ch][2] = Math.max(0, mSim[ch][2] - (((mSim[ch][2] + 30) >>> 5) * 2));
    } else {
      mSim[ch][0] = (mSim[ch][0] + (((mSim[ch][0] + 128) >>> 7) * 5)) >>> 0;
      mSim[ch][1] = (mSim[ch][1] + (((mSim[ch][1] + 64) >>> 6) * 5)) >>> 0;
      mSim[ch][2] = (mSim[ch][2] + (((mSim[ch][2] + 32) >>> 5) * 5)) >>> 0;
    }
    if (hZero) {
      hZero = false;
    } else {
      const nextNz = idx + 1 < tokens.length && tokens[idx + 1].oc > 0;
      const base = hOne ? ((tok.oc - 1) << 1) : (tok.oc << 1);
      const raw = base | (nextNz ? 1 : 0);
      writeRaw(raw);
      hOne = (raw & 1) !== 0;
      hZero = !hOne;
    }
    writeCode(tok.rem, tok.maxcode);
    putBit(tok.sign);
  }
  if (bc > 0) out.push(sr);
  if (out.length % 2 === 1) out.push(0);
  return Buffer.from(out);
}

function makeSyntheticWavpack16FromFlacSeed({ numFrames = 44100, corruptMd5 = false, hybrid = false } = {}) {
  if (hybrid) {
    const payload = Buffer.concat([
      makeWvSubBlock(0x05, Buffer.alloc(6)),
      makeWvSubBlock(0x0A, Buffer.alloc(4)),
    ]);
    const flags = 1 | 0x04 | 0x08 | 0x0800 | 0x1000 | (9 << 23);
    return new Uint8Array(makeWvpkBlock(16, 0, 16, flags, 0xffffffff, payload));
  }
  const [ch0, ch1] = genFlacSeedStereo16(numFrames);
  const rawLe = Buffer.allocUnsafe(numFrames * 4);
  for (let i = 0; i < numFrames; i++) {
    rawLe.writeInt16LE(ch0[i], i * 4);
    rawLe.writeInt16LE(ch1[i], i * 4 + 2);
  }
  const md5 = crypto.createHash('md5').update(rawLe).digest();
  if (corruptMd5) md5[0] ^= 0xff;

  const blocks = [];
  const blockFrames = 4096;
  for (let pos = 0; pos < numFrames; pos += blockFrames) {
    const nf = Math.min(blockFrames, numFrames - pos);
    let crc = 0xffffffff;
    for (let i = 0; i < nf; i++) {
      crc = (Math.imul(crc, 3) + (ch0[pos + i] | 0)) >>> 0;
      crc = (Math.imul(crc, 3) + (ch1[pos + i] | 0)) >>> 0;
    }
    const parts = [];
    if (pos === 0) parts.push(makeWvSubBlock(0x26, md5));
    parts.push(makeWvSubBlock(0x05, Buffer.alloc(12)));
    parts.push(makeWvSubBlock(0x0a, encodeWvLosslessStereoWords(ch0, ch1, pos, nf)));
    const flags = 1 | 0x0800 | 0x1000 | (9 << 23);
    blocks.push(makeWvpkBlock(numFrames, pos, nf, flags, crc, Buffer.concat(parts)));
  }
  return new Uint8Array(Buffer.concat(blocks));
}

test('WASM analyzes ALAC (.m4a) + WavPack (.wv) with FLAC parity and surfaces AAC/hybrid/MD5 errors', async () => {
  const engine = await loadFlacVerifierWasm(fs.readFileSync(wasmPath));
  const flacBytes = makeSyntheticFlac({ sampleRate: 44100, bitsPerSample: 16, channels: 2, numFrames: 44100 });
  const alacBytes = makeSyntheticAlac16FromFlacSeed({ sampleRate: 44100, numFrames: 44100 });
  const wvBytes = makeSyntheticWavpack16FromFlacSeed({ numFrames: 44100 });

  const flacOut = engine.analyzeFlacAndSpectrogram(flacBytes, 'ref.flac', { mode: 'full', width: 128, height: 64 });
  const alacOut = engine.analyzeFlacAndSpectrogram(alacBytes, 'ref.m4a', { mode: 'full', width: 128, height: 64 });
  const wvOut = engine.analyzeFlacAndSpectrogram(wvBytes, 'ref.wv', { mode: 'full', width: 128, height: 64 });

  assert.equal(alacOut.result.error, undefined);
  assert.equal(alacOut.result.meta.format, 'ALAC');
  assert.equal(alacOut.result.md5.estado, 'not_supported');
  assert.equal(alacOut.result.veredicto, flacOut.result.veredicto);
  assert.equal(alacOut.result.score, flacOut.result.score);
  assert.deepEqual(alacOut.result.esp.finding_codes, flacOut.result.esp.finding_codes);
  assert.deepEqual(alacOut.result.dr, flacOut.result.dr);
  assert.deepEqual(alacOut.result.bdi, flacOut.result.bdi);

  assert.equal(wvOut.result.error, undefined);
  assert.equal(wvOut.result.meta.format, 'WavPack');
  assert.equal(wvOut.result.md5.estado, 'match');
  assert.equal(wvOut.result.veredicto, flacOut.result.veredicto);
  assert.equal(wvOut.result.score, flacOut.result.score);
  assert.deepEqual(wvOut.result.esp.finding_codes, flacOut.result.esp.finding_codes);
  assert.deepEqual(wvOut.result.dr, flacOut.result.dr);
  assert.deepEqual(wvOut.result.bdi, flacOut.result.bdi);

  for (const [label, out] of [['ALAC', alacOut], ['WavPack', wvOut]]) {
    assert.ok(out.spec !== null, `${label} spectrogram must be produced`);
    let maxPixelDiff = 0;
    for (let i = 0; i < flacOut.spec.gridBytes.length; i++) {
      const d = Math.abs(out.spec.gridBytes[i] - flacOut.spec.gridBytes[i]);
      if (d > maxPixelDiff) maxPixelDiff = d;
    }
    assert.equal(maxPixelDiff, 0, `${label} spectrogram must match FLAC bit-for-bit`);
  }

  // Lossy AAC inside .m4a is explicitly rejected
  const aacOut = engine.analyzeFlacAndSpectrogram(makeSyntheticAacM4a(), 'lossy.m4a', { mode: 'full' });
  assert.equal(aacOut.result.error, 'Lossy AAC inside .m4a container (not ALAC lossless)');
  assert.equal(aacOut.spec, null);

  // WavPack MD5 mismatch
  const wvBadMd5 = engine.analyzeFlacBytes(
    makeSyntheticWavpack16FromFlacSeed({ numFrames: 44100, corruptMd5: true }),
    'corrupt.wv',
    { mode: 'full' },
  );
  assert.equal(wvBadMd5.md5.estado, 'mismatch');
  assert.equal(wvBadMd5.error, 'WavPack MD5 does not match the decoded audio - file corrupt or modified');

  // Hybrid WavPack without .wvc in WASM memory
  const wvHybrid = engine.analyzeFlacBytes(
    makeSyntheticWavpack16FromFlacSeed({ hybrid: true }),
    'hybrid.wv',
    { mode: 'full' },
  );
  assert.equal(wvHybrid.error, 'WavPack hybrid lossy stream (missing .wvc correction file)');
});
