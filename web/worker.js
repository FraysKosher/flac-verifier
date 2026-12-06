// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Web Worker host for the Rust WebAssembly Engine 17.6 (SIMD128).
// All forensic analysis, album coherence, and spectrogram grid calculation run
// strictly inside WASM. Zero scores, thresholds, or verdicts are computed in JS.

import { loadFlacVerifierWasm, supportsWasmSimd128, SIMD_UNSUPPORTED_MESSAGE } from './flac_verifier_wasm.js';

const naturalCmp = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' }).compare;

let engine = null;
let currentId = null;
let messageQueue = Promise.resolve();

async function handleInit({ base, wasmUrl }) {
  try {
    if (!supportsWasmSimd128()) {
      postMessage({ type: 'fatal', message: SIMD_UNSUPPORTED_MESSAGE });
      return;
    }
    const target = wasmUrl || new URL('flac_verifier_wasm.wasm', new URL(base || '.', self.location.href));
    engine = await loadFlacVerifierWasm(target);
    postMessage({ type: 'ready', engineVersion: engine.engineVersion });
  } catch (err) {
    postMessage({
      type: 'fatal',
      message: String(err && err.message ? err.message : err),
    });
  }
}

async function handleAnalyze({ id, file, bytes, vpath, filename, mode = 'full', seconds = 0 }) {
  const name = filename || (file && file.name) || (vpath ? vpath.slice(vpath.lastIndexOf('/') + 1) : 'track.flac');
  const raw = bytes
    ? (bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes))
    : new Uint8Array(await file.arrayBuffer());

  let result;
  let spec = null;
  if (typeof engine.analyzeFlacAndSpectrogram === 'function') {
    ({ result, spec } = engine.analyzeFlacAndSpectrogram(raw, name, {
      mode,
      seconds: seconds || 0,
      width: 720,
      height: 320,
    }));
  } else {
    result = engine.analyzeFlacBytes(raw, name, { mode, seconds: seconds || 0 });
    if (!result.error) {
      try {
        spec = engine.computeSpectrogramGrid(raw, { width: 720, height: 320 });
      } catch {
        spec = null;
      }
    }
  }
  if (vpath) result.ruta = vpath;

  const transfer = spec && spec.gridBytes && spec.gridBytes.buffer ? [spec.gridBytes.buffer] : [];
  postMessage(
    { type: 'result', id, json: JSON.stringify(result), png: null, spec, disposition: 'deferred' },
    transfer,
  );
}

function handleCall({ id, fn, args }) {
  if (fn === 'sort_names') {
    const names = JSON.parse(args[0]);
    const ordered = [...names].sort(naturalCmp);
    postMessage({ type: 'return', id, value: JSON.stringify(ordered) });
    return;
  }
  if (fn === 'disposition') {
    // Always defer to WASM album coherence so JS never inspects verdicts or scores.
    postMessage({ type: 'return', id, value: 'deferred' });
    return;
  }
  if (fn === 'album_coherence') {
    const out = typeof engine.applyAlbumCoherenceJson === 'function'
      ? engine.applyAlbumCoherenceJson(args[0])
      : engine.applyAlbumCoherence(JSON.parse(args[0]));
    postMessage({ type: 'return', id, value: out.results ? JSON.stringify(out.results) : args[0] });
    return;
  }
  throw new Error(`Unknown worker call: ${fn}`);
}

async function dispatchMessage(msg) {
  if (msg.type === 'init') return handleInit(msg);
  currentId = msg.id;
  try {
    if (!engine) throw new Error('WASM engine not initialized');
    if (msg.type === 'analyze') await handleAnalyze(msg);
    else if (msg.type === 'call') handleCall(msg);
    else throw new Error(`Unknown worker message type: ${msg.type}`);
  } catch (err) {
    const isCrash = err instanceof WebAssembly.RuntimeError;
    if (isCrash) engine = null;
    postMessage({
      type: 'error',
      id: msg.id,
      message: String(err && err.message ? err.message : err),
      crash: isCrash,
    });
    if (isCrash) self.close();
  }
}

onmessage = (event) => {
  const msg = event.data;
  // Serialize messages so `await file.arrayBuffer()` calls never interleave or clobber `currentId`.
  messageQueue = messageQueue.then(() => dispatchMessage(msg));
};

onunhandledrejection = (event) => {
  postMessage({
    type: 'error',
    id: currentId,
    message: String(event.reason && event.reason.message ? event.reason.message : event.reason),
    crash: true,
  });
  self.close();
};
