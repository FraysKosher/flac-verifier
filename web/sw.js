// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Cache worker: WASM engine assets are cached cache-first by content hash;
// HTML/JS/CSS and /samples/*.flac demo assets are network-first so GitHub Pages
// deploys appear immediately while persisted samples remain usable offline.

// assemble.sh replaces the placeholder with a hash of flac_verifier_wasm.wasm.
// Bump BRAND_REV whenever static brand/CSS/icon assets (including favicon.svg)
// change so returning visitors immediately evict older cached styles & icons.
const WASM_REV = '__WASM_HASH__';
const BRAND_REV = 'v8';
const CACHE = `fv-wasm-${BRAND_REV}-${WASM_REV}`;
const PREFIX = 'fv-wasm-';
const LEGACY_PREFIX = 'fv-engine-';
const SHELL_ASSETS = [
  './',
  './index.html',
  './style.css',
  './app.js',
  './display.js',
  './i18n.js',
  './intake.js',
  './scheduler.js',
  './cache.js',
  './flac_verifier_wasm.js',
  './worker.js',
];
const inflight = new Map();

self.addEventListener('install', (event) => {
  event.waitUntil((async () => {
    try {
      const cache = await caches.open(CACHE);
      await cache.addAll(SHELL_ASSETS);
    } catch { /* offline or partial pre-cache is non-fatal */ }
    await self.skipWaiting();
  })());
});
self.addEventListener('activate', (event) => {
  event.waitUntil((async () => {
    for (const key of await caches.keys()) {
      if ((key.startsWith(PREFIX) && key !== CACHE) || key.startsWith(LEGACY_PREFIX)) {
        await caches.delete(key);
      }
    }
    await self.clients.claim();
  })());
});

const cacheable = (res) => res.status === 200 && res.type !== 'opaque' && res.type !== 'error';

async function cacheFirst(request) {
  const cache = await caches.open(CACHE);
  const hit = await cache.match(request.url);
  if (hit) return hit;
  let pending = inflight.get(request.url);
  if (!pending) {
    pending = (async () => {
      const res = await fetch(request.url, { credentials: 'omit' });
      if (!cacheable(res)) return () => res.clone();
      await cache.put(request.url, res);
      return async () => (await cache.match(request.url)) ?? fetch(request.url);
    })().finally(() => inflight.delete(request.url));
    inflight.set(request.url, pending);
  }
  return (await pending)();
}

async function networkFirst(request) {
  const cache = await caches.open(CACHE);
  try {
    const res = await fetch(new Request(request, { cache: 'no-cache' }));
    if (cacheable(res)) await cache.put(request.url, res.clone());
    return res;
  } catch (err) {
    const hit = await cache.match(request.url);
    if (hit) return hit;
    throw err;
  }
}

self.addEventListener('fetch', (event) => {
  const { request } = event;
  if (request.method !== 'GET' || request.headers.has('range')) return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;
  if (url.pathname.endsWith('/flac_verifier_wasm.wasm')) {
    event.respondWith(cacheFirst(request));
  } else {
    event.respondWith(networkFirst(request));
  }
});
