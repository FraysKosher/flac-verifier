// SPDX-License-Identifier: AGPL-3.0-or-later
import test from 'node:test';
import assert from 'node:assert/strict';
import { createScheduler } from '../scheduler.js';
import { openCache, memoryBackend } from '../cache.js';

const verdict = (v, ruta) => JSON.stringify({ ruta, veredicto: v });

// Fake engine: `script` maps vpath -> {json, deferred, error, crash}.
function makeEnv(script, { coherence } = {}) {
  const env = { workers: [], analyzed: [], coherenceInputs: [], factoryCalls: 0 };
  env.factory = () => {
    env.factoryCalls++;
    const w = {
      terminated: false,
      terminate() { this.terminated = true; },
      postMessage(m) {
        if (this.terminated) return;
        const reply = (r) => setTimeout(() => !this.terminated && this.onmessage({ data: r }), 1);
        if (m.type === 'init') return reply({ type: 'ready', engineVersion: 'v1' });
        if (m.type === 'analyze') {
          env.analyzed.push(m.vpath);
          const s = script[m.vpath];
          if (s.crash) { setTimeout(() => this.onerror({ message: 'oom' }), 1); return; }
          if (s.error) return reply({ type: 'error', id: m.id, message: s.error });
          return reply({ type: 'result', id: m.id, json: s.json, png: null });
        }
        if (m.fn === 'sort_names') {
          return reply({ type: 'return', id: m.id, value: JSON.stringify(JSON.parse(m.args[0]).sort()) });
        }
        if (m.fn === 'disposition') {
          const r = JSON.parse(m.args[0]);
          return reply({ type: 'return', id: m.id, value: script[r.ruta].deferred ? 'deferred' : 'immediate' });
        }
        if (m.fn === 'album_coherence') {
          env.coherenceInputs.push(JSON.parse(m.args[0]));
          const out = (coherence || ((x) => x))(JSON.parse(m.args[0]));
          return reply({ type: 'return', id: m.id, value: JSON.stringify(out) });
        }
      },
    };
    env.workers.push(w);
    return w;
  };
  return env;
}

const album = (key, names) => ({
  key, label: key,
  tracks: names.map((n) => ({
    file: { size: 1, lastModified: 1, name: n }, relPath: `${key}/${n}`, vpath: `/albums/${key}/${n}`,
  })),
});
const V = (key, n) => `/albums/${key}/${n}`;

function setup(script, opts = {}) {
  const env = makeEnv(script, opts);
  const events = [];
  const cache = openCache(memoryBackend());
  const sched = createScheduler({
    workerFactory: env.factory, poolSize: opts.poolSize ?? 2, cache, base: '/',
    onEvent: (e) => events.push(e),
  });
  return { env, events, cache, sched };
}
const done = (events) => new Promise((resolve) => {
  const t = setInterval(() => {
    if (events.some((e) => e.type === 'done' || e.type === 'fatal')) { clearInterval(t); resolve(); }
  }, 2);
});
const opts = { mode: 'full', seconds: 15 };

test('immediate results stream before album completes', async () => {
  const script = {
    [V('A', 'a.flac')]: { json: verdict('ok', V('A', 'a.flac')) },
    [V('A', 'b.flac')]: { json: verdict('ok', V('A', 'b.flac')), deferred: true },
  };
  const { events, sched } = setup(script);
  sched.run([album('A', ['b.flac', 'a.flac'])], opts);
  await done(events);
  const types = events.map((e) => e.type);
  assert.ok(types.indexOf('track') < types.indexOf('album-done'));
  assert.equal(events[0].total, 2);
  assert.equal(events.find((e) => e.type === 'track').relPath, 'A/a.flac');
});

test('deferred results released after coherence with coherence output', async () => {
  const p = V('A', 'b.flac');
  const script = {
    [V('A', 'a.flac')]: { json: verdict('ok', V('A', 'a.flac')) },
    [p]: { json: verdict('ok', p), deferred: true },
  };
  const flip = (list) => list.map((r) => (r.ruta === p ? { ...r, veredicto: 'flipped' } : r));
  const { events, sched } = setup(script, { coherence: flip });
  sched.run([album('A', ['a.flac', 'b.flac'])], opts);
  await done(events);
  const held = events.find((e) => e.type === 'track' && e.relPath === 'A/b.flac');
  assert.equal(held.result.veredicto, 'flipped');
  const types = events.map((e) => e.type);
  assert.ok(types.indexOf('album-done') > events.indexOf(held));
});

test('cache stores pre-coherence result', async () => {
  const p = V('A', 'b.flac');
  const script = { [p]: { json: verdict('ok', p), deferred: true } };
  const { events, sched, cache } = setup(script, {
    coherence: (l) => l.map((r) => ({ ...r, veredicto: 'flipped' })),
  });
  sched.run([album('A', ['b.flac'])], opts);
  await done(events);
  const { cacheKey } = await import('../cache.js');
  const key = cacheKey({ relPath: 'A/b.flac', size: 1, lastModified: 1, mode: 'full', seconds: 15, engineVersion: 'v1' });
  assert.equal(JSON.parse((await cache.get(key)).json).veredicto, 'ok');
});

test('cache hit skips analyze; ignoreCache forces it', async () => {
  const p = V('A', 'a.flac');
  const script = { [p]: { json: verdict('ok', p) } };
  const { env, events, sched } = setup(script);
  const albums = [album('A', ['a.flac'])];
  sched.run(albums, opts); await done(events);
  assert.equal(env.analyzed.length, 1);
  events.length = 0;
  sched.run(albums, opts); await done(events);
  assert.equal(env.analyzed.length, 1);
  assert.equal(events.find((e) => e.type === 'track').fromCache, true);
  events.length = 0;
  sched.run(albums, { ...opts, ignoreCache: true }); await done(events);
  assert.equal(env.analyzed.length, 2);
});

test('error result does not block album', async () => {
  const [a, b, c] = ['a', 'b', 'c'].map((n) => V('A', `${n}.flac`));
  const script = {
    [a]: { json: verdict('ok', a), deferred: true },
    [b]: { error: 'bad file' },
    [c]: { json: verdict('ok', c), deferred: true },
  };
  const { env, events, sched } = setup(script);
  sched.run([album('A', ['a.flac', 'b.flac', 'c.flac'])], opts);
  await done(events);
  const tracks = events.filter((e) => e.type === 'track');
  assert.equal(tracks.length, 3);
  assert.equal(tracks.find((e) => e.relPath === 'A/b.flac').result.error, 'bad file');
  assert.ok(events.some((e) => e.type === 'album-done'));
  assert.deepEqual(env.coherenceInputs[0].map((r) => r.ruta).sort(), [a, c]);
});

test('worker crash shrinks pool to 1 and finishes', async () => {
  const names = ['a', 'b', 'c', 'd'];
  const script = {};
  for (const n of names) script[V('A', `${n}.flac`)] = { json: verdict('ok', V('A', `${n}.flac`)) };
  script[V('A', 'b.flac')] = { crash: true };
  const { env, events, sched } = setup(script);
  sched.run([album('A', names.map((n) => `${n}.flac`))], opts);
  await done(events);
  const tracks = events.filter((e) => e.type === 'track');
  assert.equal(tracks.length, 4);
  assert.equal(tracks.find((e) => e.relPath === 'A/b.flac').result.error, 'oom');
  assert.ok(events.some((e) => e.type === 'album-done'));
  assert.ok(env.workers.filter((w) => !w.terminated).length <= 1);
});

test('stop then run emits nothing from old run', async () => {
  const p = V('A', 'a.flac');
  const script = { [p]: { json: verdict('ok', p) } };
  const { events, sched } = setup(script);
  sched.run([album('A', ['a.flac'])], opts);
  await new Promise((r) => setTimeout(r, 3));
  sched.stop();
  events.length = 0;
  sched.run([album('B', ['a.flac'])], opts);
  script[V('B', 'a.flac')] = { json: verdict('ok', V('B', 'a.flac')) };
  await done(events);
  assert.ok(events.every((e) => e.album === undefined || e.album === 'B'));
  assert.equal(events.filter((e) => e.type === 'start').length, 1);
});

test('init failure reports fatal', async () => {
  const events = [];
  const sched = createScheduler({
    cache: openCache(memoryBackend()), poolSize: 1, onEvent: (e) => events.push(e),
    workerFactory: () => ({
      terminate() {},
      postMessage() { setTimeout(() => this.onmessage({ data: { type: 'fatal', message: 'engine down' } }), 1); },
    }),
  });
  sched.run([album('A', ['a.flac'])], opts);
  await done(events);
  assert.equal(events.at(-1).type, 'fatal');
  assert.equal(events.at(-1).message, 'engine down');
});

test('coherence fails once: second attempt output is used', async () => {
  const p = V('A', 'a.flac');
  const script = { [p]: { json: verdict('ok', p), deferred: true } };
  let n = 0;
  const { events, sched } = setup(script, {
    coherence: (l) => { if (n++ === 0) throw new Error('x'); return l.map((r) => ({ ...r, veredicto: 'second' })); },
  });
  sched.run([album('A', ['a.flac'])], opts);
  await done(events);
  const t = events.find((e) => e.type === 'track');
  assert.equal(t.result.veredicto, 'second');
  assert.equal(t.coherence_failed, undefined);
});

test('coherence fails twice: coherence_failed and warning before album-done', async () => {
  const p = V('A', 'a.flac');
  const script = { [p]: { json: verdict('ok', p), deferred: true } };
  const { events, sched } = setup(script, { coherence: () => { throw new Error('x'); } });
  sched.run([album('A', ['a.flac'])], opts);
  await done(events);
  const t = events.find((e) => e.type === 'track');
  assert.equal(t.coherence_failed, true);
  assert.equal(t.result.veredicto, 'ok');
  const types = events.map((e) => e.type);
  assert.ok(types.indexOf('album-warning') < types.indexOf('album-done'));
  assert.equal(events.find((e) => e.type === 'album-warning').message,
    'Album consistency check failed. Re-analyze this album.');
});

test('throwing cache backend still yields real results', async () => {
  const p = V('A', 'a.flac');
  const env = makeEnv({ [p]: { json: verdict('ok', p) } });
  const events = [];
  const bad = { get: async () => { throw new Error('g'); }, put: async () => { throw new Error('p'); }, clear: async () => {} };
  const sched = createScheduler({ workerFactory: env.factory, poolSize: 1, cache: bad, onEvent: (e) => events.push(e), base: '/' });
  sched.run([album('A', ['a.flac'])], opts);
  await done(events);
  const t = events.find((e) => e.type === 'track');
  assert.equal(t.result.veredicto, 'ok');
  assert.equal(t.result.error, undefined);
});

test('second worker init failure keeps batch going', async () => {
  const names = ['a', 'b', 'c'];
  const script = {};
  for (const n of names) script[V('A', `${n}.flac`)] = { json: verdict('ok', V('A', `${n}.flac`)) };
  const env = makeEnv(script);
  const events = [];
  let count = 0;
  const factory = () => {
    const w = env.factory();
    if (++count === 2) {
      w.postMessage = function () { setTimeout(() => this.onmessage({ data: { type: 'fatal', message: 'no' } }), 1); };
    }
    return w;
  };
  const sched = createScheduler({ workerFactory: factory, poolSize: 2, cache: openCache(memoryBackend()), onEvent: (e) => events.push(e), base: '/' });
  sched.run([album('A', names.map((n) => `${n}.flac`))], opts);
  await done(events);
  assert.equal(events.filter((e) => e.type === 'track' && !e.result.error).length, 3);
  assert.ok(events.some((e) => e.type === 'done'));
  assert.ok(env.workers.filter((w) => !w.terminated).length <= 1);
});

test('replacement worker init failing after a crash ends the run with fatal', { timeout: 3000 }, async () => {
  const script = {};
  for (const n of ['a', 'b', 'c']) script[V('A', `${n}.flac`)] = { json: verdict('ok', V('A', `${n}.flac`)) };
  script[V('A', 'b.flac')] = { crash: true };
  const env = makeEnv(script);
  const events = [];
  let count = 0;
  const factory = () => {
    const w = env.factory();
    if (++count === 2) {
      w.postMessage = function () { setTimeout(() => this.onmessage({ data: { type: 'fatal', message: 'reload failed' } }), 1); };
    }
    return w;
  };
  const sched = createScheduler({ workerFactory: factory, poolSize: 1, cache: openCache(memoryBackend()), onEvent: (e) => events.push(e), base: '/' });
  sched.run([album('A', ['a.flac', 'b.flac', 'c.flac'])], opts);
  await done(events);
  assert.equal(events.at(-1).type, 'fatal');
  assert.equal(count, 2);
});

test('crash:true message shrinks the pool and the batch completes', { timeout: 3000 }, async () => {
  const script = {};
  for (const n of ['a', 'b', 'c']) script[V('A', `${n}.flac`)] = { json: verdict('ok', V('A', `${n}.flac`)) };
  const env = makeEnv(script);
  const events = [];
  const factory = () => {
    const w = env.factory();
    const orig = w.postMessage;
    w.postMessage = function (m, t) {
      if (m.type === 'analyze' && m.vpath === V('A', 'b.flac')) {
        setTimeout(() => this.onmessage({ data: { type: 'error', id: m.id, message: 'wasm abort', crash: true } }), 1);
        return;
      }
      return orig.call(this, m, t);
    };
    return w;
  };
  const sched = createScheduler({ workerFactory: factory, poolSize: 2, cache: openCache(memoryBackend()), onEvent: (e) => events.push(e), base: '/' });
  sched.run([album('A', ['a.flac', 'b.flac', 'c.flac'])], opts);
  await done(events);
  const tracks = events.filter((e) => e.type === 'track');
  assert.equal(tracks.length, 3);
  assert.equal(tracks.filter((e) => e.result.error).length, 1);
  assert.ok(events.some((e) => e.type === 'done'));
  assert.ok(env.workers.some((w) => w.terminated));
});

test('a worker that never answers times out, errors the track and the batch continues', { timeout: 5000 }, async () => {
  const script = {};
  for (const n of ['a', 'b', 'c']) script[V('A', `${n}.flac`)] = { json: verdict('ok', V('A', `${n}.flac`)) };
  const env = makeEnv(script);
  const events = [];
  const factory = () => {
    const w = env.factory();
    const orig = w.postMessage;
    w.postMessage = function (m, t) {
      if (m.type === 'analyze' && m.vpath === V('A', 'b.flac')) return;
      return orig.call(this, m, t);
    };
    return w;
  };
  const sched = createScheduler({ workerFactory: factory, poolSize: 2, cache: openCache(memoryBackend()), onEvent: (e) => events.push(e), base: '/', fileTimeoutMs: 100 });
  sched.run([album('A', ['a.flac', 'b.flac', 'c.flac'])], opts);
  await done(events);
  const errs = events.filter((e) => e.type === 'track' && e.result.error);
  assert.equal(errs.length, 1);
  assert.match(errs[0].result.error, /took too long/);
  assert.ok(events.some((e) => e.type === 'done'));
  assert.ok(env.workers.some((w) => w.terminated));
});

test('LPT dispatches largest files first while preserving natural emission order for held tracks', async () => {
  const [a, b, c] = ['01.flac', '02.flac', '03.flac'].map((n) => V('A', n));
  const script = {
    [a]: { json: verdict('ok', a), deferred: true },
    [b]: { json: verdict('ok', b), deferred: true },
    [c]: { json: verdict('ok', c), deferred: true },
  };
  const { env, events, sched } = setup(script, { poolSize: 1 });
  const sizedAlbum = {
    key: 'A',
    label: 'A',
    tracks: [
      { file: { size: 100, lastModified: 1, name: '01.flac' }, relPath: 'A/01.flac', vpath: a },
      { file: { size: 900, lastModified: 1, name: '02.flac' }, relPath: 'A/02.flac', vpath: b },
      { file: { size: 400, lastModified: 1, name: '03.flac' }, relPath: 'A/03.flac', vpath: c },
    ],
  };
  sched.run([sizedAlbum], opts);
  await done(events);
  assert.deepEqual(env.analyzed, [b, c, a]);
  const emitted = events.filter((e) => e.type === 'track').map((e) => e.relPath);
  assert.deepEqual(emitted, ['A/01.flac', 'A/02.flac', 'A/03.flac']);
  assert.deepEqual(env.coherenceInputs[0].map((r) => r.ruta), [a, b, c]);
});
