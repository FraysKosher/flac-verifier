// SPDX-License-Identifier: AGPL-3.0-or-later
// Album-aware scheduler. Mirrors analyze_files.in_order() (motor_flac.py):
// albums in sorted order, tracks of one album fan out over the worker pool,
// immediate results stream, deferred ones wait for album coherence.
import { cacheKey } from './cache.js';

const TIMEOUT_MESSAGE = 'File took too long to analyze. Re-analyze it, or use the desktop app.';
const MAX_PREFETCH_FILES = 2;
const MAX_PREFETCH_BYTES = 64 * 1024 * 1024;
const MAX_ACTIVE_ALBUMS = 2;
const basename = (p) => p.slice(p.lastIndexOf('/') + 1);

export function createScheduler({ workerFactory, poolSize = 2, cache, onEvent, base, fileTimeoutMs = 600000 }) {
  let current = null;

  function stop() {
    if (!current) return;
    current.alive = false;
    for (const w of current.workers) w.terminate();
    current.workers.length = 0;
    current = null;
  }

  function makeRun() {
    const run = {
      alive: true, limit: poolSize, workers: [], waiters: [], nextId: 1,
      prefetchFiles: 0, prefetchBytes: 0, prefetchWaiters: [],
    };
    run.emit = (event) => { if (run.alive) onEvent(event); };

    function drainPrefetchWaiters() {
      while (run.alive && run.prefetchWaiters.length > 0) {
        if (run.prefetchFiles >= MAX_PREFETCH_FILES) break;
        const next = run.prefetchWaiters[0];
        if (run.prefetchBytes + next.size > MAX_PREFETCH_BYTES) break;
        run.prefetchWaiters.shift();
        next.start();
      }
    }

    function drop(w) {
      const i = run.workers.indexOf(w);
      if (i >= 0) run.workers.splice(i, 1);
      w.terminate();
    }
    function wake() { const next = run.waiters.shift(); if (next) next(); }

    function spawn() {
      const w = workerFactory();
      w.busy = true;
      w.pending = new Map();
      w.ready = new Promise((resolve, reject) => { w.onReady = { resolve, reject }; });
      w.onmessage = (e) => {
        if (!run.alive) return;
        const m = e.data;
        if (m.type === 'ready') { run.engineVersion = m.engineVersion; w.onReady.resolve(); return; }
        if (m.type === 'fatal') { w.onReady.reject(new Error(m.message)); return; }
        const p = w.pending.get(m.id);
        if (!p) return;
        if (!(m.type === 'error' && m.crash)) w.pending.delete(m.id);
        if (m.type === 'error' && m.crash) w.fail(new Error(m.message || 'Analysis worker crashed'));
        else if (m.type === 'error') p.reject(new Error(m.message));
        else p.resolve(m);
      };
      w.onerror = (e) => w.fail(new Error((e && e.message) || 'Analysis worker crashed'));
      w.fail = (err) => {
        if (!run.alive) return;
        run.limit = 1;
        drop(w);
        w.onReady.reject(err);
        for (const p of w.pending.values()) p.reject(err);
        w.pending.clear();
        wake();
      };
      run.workers.push(w);
      w.postMessage({ type: 'init', base });
      return w;
    }

    async function acquire() {
      for (;;) {
        if (!run.alive) throw new Error('stopped');
        const idle = run.workers.find((w) => !w.busy);
        if (idle) { idle.busy = true; return idle; }
        if (run.workers.length < run.limit) {
          const w = spawn();
          try {
            await w.ready;
          } catch (err) {
            // Init failure or crash: drop this worker; fatal only if none can start.
            drop(w);
            if (run.workers.length === 0) { err.fatal = true; throw err; }
            run.limit = Math.max(1, Math.min(run.limit, run.workers.length));
            wake();
            continue;
          }
          return w;
        }
        await new Promise((resolve) => run.waiters.push(resolve));
      }
    }

    function release(w) {
      if (!run.workers.includes(w)) return;
      if (run.workers.length > run.limit) { drop(w); return; }
      w.busy = false;
      wake();
    }

    // Send one request on a pooled worker; a crash rejects the promise.
    async function request(msg, transfer = []) {
      const w = await acquire();
      let timer;
      try {
        const id = run.nextId++;
        const reply = new Promise((resolve, reject) => w.pending.set(id, { resolve, reject }));
        timer = setTimeout(() => w.fail(new Error(TIMEOUT_MESSAGE)), fileTimeoutMs);
        timer.unref?.();
        w.postMessage({ ...msg, id }, transfer);
        return await reply;
      } finally {
        clearTimeout(timer);
        release(w);
      }
    }

    // Send an analyze request with bounded main-thread file.arrayBuffer() prefetch
    // (<= 2 files and <= 64 MiB total queued) and zero-copy ArrayBuffer transfer.
    async function requestAnalyze(file, vpath, mode, seconds) {
      const size = Number(file?.size) || 0;
      const canPrefetch = typeof file?.arrayBuffer === 'function'
        && size > 0
        && size <= MAX_PREFETCH_BYTES;

      let bufPromise = null;
      let reserved = false;
      let waiterEntry = null;

      const releasePrefetch = () => {
        if (waiterEntry) {
          const idx = run.prefetchWaiters.indexOf(waiterEntry);
          if (idx >= 0) run.prefetchWaiters.splice(idx, 1);
          waiterEntry = null;
        }
        if (reserved) {
          reserved = false;
          run.prefetchFiles = Math.max(0, run.prefetchFiles - 1);
          run.prefetchBytes = Math.max(0, run.prefetchBytes - size);
          drainPrefetchWaiters();
        }
      };

      const startPrefetch = () => {
        if (reserved || bufPromise || !run.alive) return;
        reserved = true;
        run.prefetchFiles += 1;
        run.prefetchBytes += size;
        bufPromise = file.arrayBuffer().then(
          (buf) => ({ buf }),
          (err) => {
            releasePrefetch();
            return { err };
          },
        );
      };

      const hasIdleNow = run.workers.some((w) => !w.busy);
      if (canPrefetch && !hasIdleNow) {
        if (run.prefetchFiles < MAX_PREFETCH_FILES && run.prefetchBytes + size <= MAX_PREFETCH_BYTES) {
          startPrefetch();
        } else {
          waiterEntry = { size, start: startPrefetch };
          run.prefetchWaiters.push(waiterEntry);
        }
      }

      let w;
      try {
        w = await acquire();
      } catch (err) {
        releasePrefetch();
        throw err;
      }

      let timer;
      try {
        let bytes = null;
        let transfer = [];
        if (bufPromise) {
          const prefetched = await bufPromise;
          releasePrefetch();
          if (prefetched.err) throw prefetched.err;
          bytes = prefetched.buf;
          if (bytes instanceof ArrayBuffer) {
            transfer = [bytes];
          }
        } else if (waiterEntry) {
          const idx = run.prefetchWaiters.indexOf(waiterEntry);
          if (idx >= 0) run.prefetchWaiters.splice(idx, 1);
          waiterEntry = null;
        }

        if (!run.alive) throw new Error('stopped');
        const id = run.nextId++;
        const reply = new Promise((resolve, reject) => w.pending.set(id, { resolve, reject }));
        timer = setTimeout(() => w.fail(new Error(TIMEOUT_MESSAGE)), fileTimeoutMs);
        timer.unref?.();
        const msg = bytes
          ? { type: 'analyze', id, file, bytes, vpath, mode, seconds }
          : { type: 'analyze', id, file, vpath, mode, seconds };
        w.postMessage(msg, transfer);
        return await reply;
      } finally {
        releasePrefetch();
        clearTimeout(timer);
        release(w);
      }
    }

    run.call = async (fn, ...args) => (await request({ type: 'call', fn, args })).value;
    run.analyze = (file, vpath, mode, seconds) =>
      requestAnalyze(file, vpath, mode, seconds);
    return run;
  }

  async function sorted(run, names) {
    return JSON.parse(await run.call('sort_names', JSON.stringify(names)));
  }

  async function analyzeTrack(run, track, opts) {
    const key = cacheKey({
      relPath: track.relPath, size: track.file.size, lastModified: track.file.lastModified,
      mode: opts.mode, seconds: opts.seconds, engineVersion: run.engineVersion,
    });
    try {
      // Cache failures are never allowed to turn a good analysis into an error.
      let entry = null;
      if (!opts.ignoreCache) {
        try { entry = await cache.get(key); } catch { entry = null; }
      }
      const fromCache = !!entry;
      if (!entry) {
        const r = await run.analyze(track.file, track.vpath, opts.mode, opts.seconds ?? null);
        entry = {
          json: r.json,
          png: r.png ?? null,
          spec: r.spec ?? null,
          disposition: r.disposition,
        };
        try { await cache.put(key, entry); } catch { /* ignore */ }
      }
      const kind = entry.disposition || (await run.call('disposition', entry.json));
      return { track, json: entry.json, png: entry.png ?? null, spec: entry.spec ?? null, fromCache, kind };
    } catch (err) {
      if (err.fatal) throw err;
      return {
        track, json: null, png: null, spec: null, fromCache: false, kind: 'immediate',
        error: { ruta: track.vpath, error: err.message },
      };
    }
  }

  async function processAlbum(run, album, opts, albumIdx = 0, turnCtrl = null) {
    const order = await sorted(run, album.tracks.map((t) => basename(t.vpath)));
    const orderIndex = new Map(order.map((name, idx) => [name, idx]));
    const byName = new Map(album.tracks.map((t) => [basename(t.vpath), t]));
    // Longest-Processing-Time (LPT) dispatch: largest files start first so
    // tail workers stay busy, while ties and emitted album order stay natural.
    const dispatchOrder = [...order].sort((a, b) => {
      const sa = Number(byName.get(a)?.file?.size) || 0;
      const sb = Number(byName.get(b)?.file?.size) || 0;
      return sb - sa;
    });
    const buffered = [];
    const flushBuffered = () => {
      if (!buffered.length) return;
      for (const ev of buffered) run.emit(ev);
      buffered.length = 0;
    };
    if (turnCtrl) turnCtrl.registerFlusher(albumIdx, flushBuffered);

    const emitOrBuffer = (ev) => {
      if (!turnCtrl || turnCtrl.getTurn() === albumIdx) {
        flushBuffered();
        run.emit(ev);
      } else {
        buffered.push(ev);
      }
    };

    const held = [];
    const ok = [];
    const emitTrack = (r, result, extra = {}) => emitOrBuffer({
      type: 'track', album: album.key, relPath: r.track.relPath,
      result, png: r.png, spec: r.spec ?? null, fromCache: r.fromCache, ...extra,
    });
    await Promise.all(dispatchOrder.map(async (name) => {
      const r = await analyzeTrack(run, byName.get(name), opts);
      if (r.error) { emitTrack(r, r.error); return; }
      ok.push(r);
      if (r.kind === 'immediate') emitTrack(r, JSON.parse(r.json));
      else held.push(r);
    }));
    if (held.length) {
      ok.sort((a, b) => orderIndex.get(basename(a.track.vpath)) - orderIndex.get(basename(b.track.vpath)));
      const payloadJson = `[${ok.map((r) => r.json).join(',')}]`;
      const coherent = new Map();
      let failed = true;
      for (let attempt = 0; attempt < 2 && failed; attempt++) {
        try {
          const out = JSON.parse(await run.call('album_coherence', payloadJson));
          for (const res of out) coherent.set(res.ruta, res);
          failed = false;
        } catch (err) {
          if (err.fatal) throw err;
        }
      }
      held.sort((a, b) => orderIndex.get(basename(a.track.vpath)) - orderIndex.get(basename(b.track.vpath)));
      for (const r of held) {
        emitTrack(r, coherent.get(r.track.vpath) ?? JSON.parse(r.json), failed ? { coherence_failed: true } : {});
      }
      if (failed) {
        emitOrBuffer({
          type: 'album-warning', album: album.key,
          message: 'Album consistency check failed. Re-analyze this album.',
        });
      }
    }
    if (turnCtrl) await turnCtrl.waitTurn(albumIdx);
    flushBuffered();
    run.emit({ type: 'album-done', album: album.key });
    if (turnCtrl) turnCtrl.advanceTurn();
  }

  async function runAll(albums, opts) {
    stop();
    const run = makeRun();
    current = run;
    try {
      run.emit({ type: 'start', total: albums.reduce((n, a) => n + a.tracks.length, 0) });
      const keys = await sorted(run, albums.map((a) => a.key));
      const byKey = new Map(albums.map((a) => [a.key, a]));
      const maxActive = run.limit > 1 ? Math.min(MAX_ACTIVE_ALBUMS, keys.length) : 1;

      if (maxActive <= 1) {
        for (const key of keys) await processAlbum(run, byKey.get(key), opts);
      } else {
        let emitTurn = 0;
        const turnWaiters = new Map();
        const flushers = new Map();
        const turnCtrl = {
          getTurn: () => emitTurn,
          registerFlusher: (idx, fn) => flushers.set(idx, fn),
          waitTurn: (idx) => (idx === emitTurn
            ? Promise.resolve()
            : new Promise((resolve) => turnWaiters.set(idx, resolve))),
          advanceTurn: () => {
            flushers.delete(emitTurn);
            emitTurn += 1;
            const flushNext = flushers.get(emitTurn);
            if (flushNext) flushNext();
            const wake = turnWaiters.get(emitTurn);
            if (wake) {
              turnWaiters.delete(emitTurn);
              wake();
            }
          },
        };
        let nextAlbum = 0;
        await Promise.all(Array.from({ length: maxActive }, async () => {
          while (run.alive) {
            const idx = nextAlbum++;
            if (idx >= keys.length) break;
            await processAlbum(run, byKey.get(keys[idx]), opts, idx, turnCtrl);
          }
        }));
      }
      run.emit({ type: 'done' });
    } catch (err) {
      if (run.alive) {
        run.emit({ type: 'fatal', message: err.message });
        stop();
      }
    }
  }

  return { run: runAll, stop };
}
