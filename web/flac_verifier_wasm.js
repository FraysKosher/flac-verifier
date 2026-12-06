// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Zero-dependency ES module wrapper around `flac_verifier_wasm.wasm` (Engine 17.6 SIMD128).
// Works in browsers, Web Workers, and Node.js with zero bundler required.

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder('utf-8');

const MODE_CODES = {
  full: 0,
  center: 1,
  seconds: 2,
};

export const SIMD_UNSUPPORTED_MESSAGE =
  'Your browser does not support WebAssembly SIMD128, which is required by FLAC Verifier Web (v4.2.1 · Engine 17.6). '
  + 'Update to a modern Chrome, Edge, Firefox, or Safari release, or download the native Desktop app from GitHub Releases.';

// Minimal valid WebAssembly module exercising a single `v128.const` SIMD128 opcode.
const SIMD128_PROBE_WASM = new Uint8Array([
  0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
  0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7b,
  0x03, 0x02, 0x01, 0x00,
  0x0a, 0x16, 0x01, 0x14, 0x00,
  0xfd, 0x0c,
  0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
  0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
  0x0b,
]);

/**
 * Returns true if the current JavaScript runtime supports WebAssembly SIMD128.
 */
export function supportsWasmSimd128() {
  try {
    return typeof WebAssembly === 'object'
      && typeof WebAssembly.validate === 'function'
      && WebAssembly.validate(SIMD128_PROBE_WASM);
  } catch {
    return false;
  }
}

/**
 * Instantiates the FLAC VERIFIER WebAssembly engine from a URL, Response,
 * ArrayBuffer, or Uint8Array.
 */
export async function loadFlacVerifierWasm(source) {
  if (!supportsWasmSimd128()) {
    throw new Error(SIMD_UNSUPPORTED_MESSAGE);
  }

  let instance;
  if (typeof source === 'string' || source instanceof URL) {
    const res = await fetch(source);
    if (!res.ok) throw new Error(`Failed to fetch WASM (${res.status}): ${source}`);
    if (typeof WebAssembly.instantiateStreaming === 'function') {
      try {
        ({ instance } = await WebAssembly.instantiateStreaming(res.clone(), {}));
      } catch {
        const buf = await res.arrayBuffer();
        ({ instance } = await WebAssembly.instantiate(buf, {}));
      }
    } else {
      const buf = await res.arrayBuffer();
      ({ instance } = await WebAssembly.instantiate(buf, {}));
    }
  } else if (source instanceof Uint8Array || source instanceof ArrayBuffer) {
    ({ instance } = await WebAssembly.instantiate(source, {}));
  } else {
    throw new TypeError('Unsupported WASM source: expected URL, string, ArrayBuffer, or Uint8Array');
  }

  const ex = instance.exports;
  let cachedMemBuf = null;
  let cachedMemU8 = null;
  const mem = () => {
    const buf = ex.memory.buffer;
    if (buf !== cachedMemBuf) {
      cachedMemBuf = buf;
      cachedMemU8 = new Uint8Array(buf);
    }
    return cachedMemU8;
  };

  const withResultView = (fn) => {
    const ptr = ex.fv_result_ptr() >>> 0;
    const len = ex.fv_result_len() >>> 0;
    try {
      return fn(ptr, len);
    } finally {
      ex.fv_result_clear();
    }
  };

  const readResultJson = () => withResultView((ptr, len) => {
    const text = len > 0 ? textDecoder.decode(mem().subarray(ptr, ptr + len)) : '{}';
    return JSON.parse(text);
  });

  const withBuffer = (bytes, fn) => {
    const len = bytes.byteLength >>> 0;
    const ptr = len > 0 ? (ex.fv_alloc(len) >>> 0) : 0;
    if (len > 0 && ptr === 0) {
      throw new Error(`WASM allocation failed for ${len} bytes`);
    }
    try {
      if (len > 0) mem().set(bytes, ptr);
      return fn(ptr, len);
    } finally {
      if (ptr !== 0) ex.fv_dealloc(ptr, len);
    }
  };

  const hasReusableInput = typeof ex.fv_ensure_input_buf === 'function';
  const withInputPair = (bytesA, bytesB, fn) => {
    if (!hasReusableInput) {
      return withBuffer(bytesA, (ptrA, lenA) => {
        if (!bytesB) return fn(ptrA, lenA, 0, 0);
        return withBuffer(bytesB, (ptrB, lenB) => fn(ptrA, lenA, ptrB, lenB));
      });
    }
    const lenA = bytesA.byteLength >>> 0;
    const lenB = bytesB ? (bytesB.byteLength >>> 0) : 0;
    const total = lenA + lenB;
    if (total === 0) {
      return fn(0, 0, 0, 0);
    }
    const ptr = ex.fv_ensure_input_buf(total) >>> 0;
    if (ptr === 0) {
      throw new Error(`WASM input buffer reservation failed for ${total} bytes`);
    }
    try {
      const dst = mem();
      if (lenA > 0) dst.set(bytesA, ptr);
      if (lenB > 0) dst.set(bytesB, ptr + lenA);
      return fn(lenA > 0 ? ptr : 0, lenA, lenB > 0 ? ptr + lenA : 0, lenB);
    } finally {
      if (typeof ex.fv_input_buf_release === 'function') {
        ex.fv_input_buf_release();
      }
    }
  };

  const verPtr = ex.fv_engine_version_ptr() >>> 0;
  const verLen = ex.fv_engine_version_len() >>> 0;
  const engineVersion = textDecoder.decode(mem().subarray(verPtr, verPtr + verLen));

  return {
    engineVersion,

    /**
     * Returns the retained reusable input buffer capacity in bytes (for diagnostics/tests).
     */
    inputBufferCapacity() {
      return typeof ex.fv_input_buf_cap === 'function' ? (ex.fv_input_buf_cap() >>> 0) : 0;
    },

    /**
     * Runs full Engine 17.6 forensic analysis on one FLAC Uint8Array.
     * Supports 16-bit, 24-bit, and 32-bit (RFC 9639) FLAC natively.
     */
    analyzeFlacBytes(flacBytes, filename = 'track.flac', { mode = 'full', seconds = 0 } = {}) {
      const u8 = flacBytes instanceof Uint8Array ? flacBytes : new Uint8Array(flacBytes);
      const nameBytes = textEncoder.encode(String(filename || 'track.flac'));
      const modeCode = MODE_CODES[String(mode || 'full').toLowerCase()] ?? 0;
      const secVal = Number.isFinite(seconds) && seconds > 0 ? Number(seconds) : 0;

      return withInputPair(u8, nameBytes, (dataPtr, dataLen, namePtr, nameLen) => {
        ex.fv_analyze_flac(dataPtr, dataLen, namePtr, nameLen, modeCode, secVal);
        return readResultJson();
      });
    },

    /**
     * Runs full Engine 17.6 forensic analysis AND computes the `[height, width]`
     * uint8 dBFS spectrogram grid in a single FLAC decode pass and single JS->WASM copy.
     */
    analyzeFlacAndSpectrogram(
      flacBytes,
      filename = 'track.flac',
      { mode = 'full', seconds = 0, width = 720, height = 320 } = {},
    ) {
      const u8 = flacBytes instanceof Uint8Array ? flacBytes : new Uint8Array(flacBytes);
      const nameBytes = textEncoder.encode(String(filename || 'track.flac'));
      const modeCode = MODE_CODES[String(mode || 'full').toLowerCase()] ?? 0;
      const secVal = Number.isFinite(seconds) && seconds > 0 ? Number(seconds) : 0;

      return withInputPair(u8, nameBytes, (dataPtr, dataLen, namePtr, nameLen) => {
        ex.fv_analyze_and_spectrogram(
          dataPtr,
          dataLen,
          namePtr,
          nameLen,
          modeCode,
          secVal,
          width >>> 0,
          height >>> 0,
        );
        return withResultView((ptr, len) => {
          if (len < 8) {
            throw new Error('Unexpected empty combined analysis response from WASM');
          }
          const u8mem = mem();
          const dv = new DataView(ex.memory.buffer, ptr, len);
          const jsonLen = dv.getUint32(0, true);
          const specStatus = dv.getUint32(4, true);
          if (8 + jsonLen > len) {
            throw new Error('Truncated combined analysis JSON response from WASM');
          }
          const result = JSON.parse(
            textDecoder.decode(u8mem.subarray(ptr + 8, ptr + 8 + jsonLen)),
          );
          let spec = null;
          if (specStatus === 1) {
            const specOff = 8 + jsonLen;
            if (specOff + 28 <= len) {
              const w = dv.getUint32(specOff, true);
              const h = dv.getUint32(specOff + 4, true);
              const sampleRate = dv.getUint32(specOff + 8, true);
              const durationS = dv.getFloat64(specOff + 12, true);
              const minDb = dv.getFloat32(specOff + 20, true);
              const maxDb = dv.getFloat32(specOff + 24, true);
              const pixStart = ptr + specOff + 28;
              const pixLen = len - (specOff + 28);
              const pixels = pixLen > 0 ? u8mem.slice(pixStart, pixStart + pixLen) : new Uint8Array(0);
              spec = {
                width: w,
                height: h,
                sampleRate,
                nyquistHz: sampleRate / 2.0,
                durationS,
                minDb,
                maxDb,
                gridBytes: pixels,
              };
            }
          }
          return { result, spec };
        });
      });
    },

    /**
     * Runs Engine 17.6 album coherence over an array of track result objects.
     * Returns `{ updated, results }`.
     */
    applyAlbumCoherence(tracks) {
      const payload = textEncoder.encode(JSON.stringify(tracks || []));
      return withInputPair(payload, null, (ptr, len) => {
        ex.fv_apply_album_coherence(ptr, len);
        return readResultJson();
      });
    },

    /**
     * Runs Engine 17.6 album coherence directly from a pre-serialized JSON array string.
     * Returns `{ updated, results }`.
     */
    applyAlbumCoherenceJson(tracksJson) {
      const payload = textEncoder.encode(typeof tracksJson === 'string' ? tracksJson : '[]');
      return withInputPair(payload, null, (ptr, len) => {
        ex.fv_apply_album_coherence(ptr, len);
        return readResultJson();
      });
    },

    /**
     * Computes a `[height, width]` uint8 dBFS spectrogram grid (`[-130, 0]` dBFS).
     */
    computeSpectrogramGrid(flacBytes, { width = 720, height = 320 } = {}) {
      const u8 = flacBytes instanceof Uint8Array ? flacBytes : new Uint8Array(flacBytes);
      return withInputPair(u8, null, (dataPtr, dataLen) => {
        ex.fv_spectrogram_grid(dataPtr, dataLen, width >>> 0, height >>> 0);
        return withResultView((ptr, len) => {
          if (len < 16) {
            throw new Error('Unexpected empty spectrogram response from WASM');
          }
          const u8mem = mem();
          const dv = new DataView(ex.memory.buffer, ptr, len);
          const status = dv.getUint32(12, true);
          if (status !== 1) {
            const errMsg = textDecoder.decode(u8mem.subarray(ptr + 16, ptr + len));
            throw new Error(errMsg || 'Spectrogram decode failed');
          }
          if (len < 32) {
            throw new Error('Truncated spectrogram header from WASM');
          }
          const w = dv.getUint32(0, true);
          const h = dv.getUint32(4, true);
          const sampleRate = dv.getUint32(8, true);
          const durationS = dv.getFloat64(16, true);
          const minDb = dv.getFloat32(24, true);
          const maxDb = dv.getFloat32(28, true);
          const pixLen = len - 32;
          const pixels = pixLen > 0 ? u8mem.slice(ptr + 32, ptr + len) : new Uint8Array(0);
          return {
            width: w,
            height: h,
            sampleRate,
            nyquistHz: sampleRate / 2.0,
            durationS,
            minDb,
            maxDb,
            gridBytes: pixels,
          };
        });
      });
    },

    /**
     * Builds a privacy-sanitized `flac-verifier-diagnostic-v1` JSON payload and
     * pre-filled GitHub Issue Form URL strictly inside Rust/WASM.
     */
    buildDiagnosticJson(request) {
      const payload = textEncoder.encode(JSON.stringify(request || {}));
      return withInputPair(payload, null, (ptr, len) => {
        ex.fv_build_diagnostic_json(ptr, len);
        return readResultJson();
      });
    },
  };
}
