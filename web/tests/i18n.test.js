// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Black-box acceptance tests for Web client-side EN / ES i18n (Milestone M4).

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  DICTIONARIES,
  DEFAULT_LANG,
  SUPPORTED_LANGS,
  LANG_STORAGE_KEY,
  normalizeLang,
  detectInitialLang,
  persistLang,
  t,
  translateCoreMessage,
} from '../i18n.js';

import {
  getFilters,
  verdictDisplay,
  fmtDepth,
  channelsText,
  ceilingText,
  cutoffText,
  lsbText,
  clippingText,
  md5Detail,
  coherenceText,
  inspectorEmptyState,
  integrityAxisLabel,
  originAxisLabel,
  integrityOriginCaveat,
} from '../display.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(__dirname, '..');

function readWebText(rel) {
  return fs.readFileSync(path.join(webDir, rel), 'utf8');
}

function createMemoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem(k) { return map.has(k) ? map.get(k) : null; },
    setItem(k, v) { map.set(String(k), String(v)); },
    removeItem(k) { map.delete(k); },
  };
}

function createMinimalDomFromHtml(html) {
  const byId = new Map();
  const attrIndex = {
    'data-i18n': [],
    'data-i18n-html': [],
    'data-i18n-title': [],
    'data-i18n-aria': [],
  };

  class MockClassList {
    constructor(el) {
      this._el = el;
      this._set = new Set();
    }
    add(...names) {
      for (const n of names) if (n) this._set.add(n);
      this._el._className = [...this._set].join(' ');
    }
    remove(...names) {
      for (const n of names) this._set.delete(n);
      this._el._className = [...this._set].join(' ');
    }
    contains(name) { return this._set.has(name); }
    _syncFromString(str) {
      this._set = new Set(String(str || '').split(/\s+/).filter(Boolean));
    }
  }

  class MockElement {
    constructor(tagName) {
      this.tagName = String(tagName || 'div').toUpperCase();
      this.children = [];
      this._text = '';
      this._html = '';
      this._className = '';
      this.classList = new MockClassList(this);
      this.dataset = {};
      this.attributes = new Map();
      this.hidden = false;
      this.disabled = false;
      this.checked = false;
      this.value = '';
      this.options = [];
      this.parentNode = null;
      this._listeners = new Map();
      this.style = {
        _props: new Map(),
        setProperty(k, v) { this._props.set(k, v); },
        getPropertyValue(k) { return this._props.get(k) || ''; },
      };
      if (this.tagName === 'CANVAS') {
        this.width = 0;
        this.height = 0;
      }
    }

    get className() { return this._className; }
    set className(v) {
      this._className = String(v || '');
      this.classList._syncFromString(this._className);
    }

    get textContent() {
      if (this.children.length === 0) {
        if (this._text) return this._text;
        if (!this._html) return '';
        let out = '';
        let inTag = false;
        for (let i = 0; i < this._html.length; i += 1) {
          const ch = this._html[i];
          if (ch === '<') {
            inTag = true;
          } else if (ch === '>') {
            inTag = false;
          } else if (!inTag) {
            out += ch;
          }
        }
        return out;
      }
      return this.children
        .map((c) => (typeof c === 'string' ? c : c.textContent))
        .join(' ');
    }
    set textContent(v) {
      this.children = [];
      this._html = '';
      this._text = String(v ?? '');
    }

    get innerHTML() {
      if (this._html) return this._html;
      return this.textContent;
    }
    set innerHTML(v) {
      this.children = [];
      this._text = '';
      this._html = String(v ?? '');
    }

    setAttribute(k, v) {
      const val = String(v ?? '');
      this.attributes.set(k, val);
      if (k === 'id') {
        this.id = val;
        byId.set(val, this);
      } else if (k.startsWith('data-')) {
        const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
        this.dataset[camel] = val;
        if (k in attrIndex && !attrIndex[k].includes(this)) {
          attrIndex[k].push(this);
        }
      }
    }
    getAttribute(k) {
      return this.attributes.has(k) ? this.attributes.get(k) : null;
    }

    append(...nodes) {
      for (const n of nodes) {
        if (n && n._isFragment) {
          this.append(...n.children);
        } else if (typeof n === 'string') {
          this.children.push(n);
        } else if (n) {
          n.parentNode = this;
          this.children.push(n);
        }
      }
    }

    replaceChildren(...nodes) {
      this.children = [];
      this._text = '';
      this._html = '';
      this.append(...nodes);
    }

    removeChild(child) {
      const idx = this.children.indexOf(child);
      if (idx !== -1) this.children.splice(idx, 1);
    }

    add(opt) {
      this.options.push(opt);
      this.children.push(opt);
      if (!this.value && opt?.value !== undefined) this.value = opt.value;
    }

    addEventListener(type, fn) {
      if (!this._listeners.has(type)) this._listeners.set(type, []);
      this._listeners.get(type).push(fn);
    }

    closest() { return null; }

    getContext(kind) {
      if (this.tagName === 'CANVAS' && kind === '2d') {
        return {
          createImageData(w, h) {
            return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
          },
          putImageData(imgData) {
            this._lastImageData = imgData;
          },
        };
      }
      return null;
    }
  }

  // Parse static elements with id="..." or data-i18n* attributes from web/index.html.
  const tagRe = /<(div|span|button|a|select|option|h1|h2|p|li|summary|section|header|aside|table|thead|tbody|tr|input|label)\b([^>]*)>/gi;
  let m;
  let lastSelect = null;
  while ((m = tagRe.exec(html)) !== null) {
    const tag = m[1].toLowerCase();
    const rawAttrs = m[2];
    const attrs = {};
    const attrRe = /([a-z0-9:-]+)(?:="([^"]*)")?/gi;
    let am;
    while ((am = attrRe.exec(rawAttrs)) !== null) {
      if (am[1]) attrs[am[1]] = am[2] ?? '';
    }
    if (tag === 'option' && lastSelect) {
      const opt = new MockElement('option');
      opt.value = attrs.value ?? '';
      lastSelect.add(opt);
      continue;
    }
    if (tag !== 'select') {
      if (!attrs.id && !Object.keys(attrs).some((k) => k.startsWith('data-i18n'))) {
        continue;
      }
    }
    const el = new MockElement(tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (k === 'hidden') el.hidden = true;
      else if (k === 'disabled') el.disabled = true;
      else el.setAttribute(k, v);
    }
    if (tag === 'select') lastSelect = el;
  }

  const documentElement = new MockElement('html');
  documentElement.lang = 'en';
  documentElement.dataset.theme = 'dark';
  const body = new MockElement('body');

  const document = {
    documentElement,
    body,
    title: '',
    getElementById(id) { return byId.get(id) || null; },
    createElement(tag) { return new MockElement(tag); },
    createDocumentFragment() {
      return {
        _isFragment: true,
        children: [],
        append(...xs) { this.children.push(...xs); },
      };
    },
    querySelectorAll(sel) {
      const keyMatch = sel.match(/^\[([a-z0-9-]+)\]$/i);
      if (keyMatch && keyMatch[1] in attrIndex) {
        return attrIndex[keyMatch[1]];
      }
      return [];
    },
    addEventListener() {},
  };

  class MockOption {
    constructor(text, value) {
      this.textContent = String(text ?? '');
      this.value = String(value ?? '');
    }
  }

  return { document, Option: MockOption, byId };
}

test('EN and ES dictionaries have 100% key parity and zero empty values', () => {
  assert.deepEqual(SUPPORTED_LANGS, ['en', 'es']);
  assert.equal(DEFAULT_LANG, 'en');

  const enKeys = Object.keys(DICTIONARIES.en).sort();
  const esKeys = Object.keys(DICTIONARIES.es).sort();
  assert.deepEqual(esKeys, enKeys, 'EN and ES dictionaries must have identical key sets');
  assert.ok(enKeys.length >= 100, 'Expected comprehensive EN/ES dictionary coverage');

  for (const key of enKeys) {
    assert.equal(typeof DICTIONARIES.en[key], 'string', `EN key ${key} must be a string`);
    assert.equal(typeof DICTIONARIES.es[key], 'string', `ES key ${key} must be a string`);
    assert.ok(DICTIONARIES.en[key].trim().length > 0, `EN key ${key} must not be empty`);
    assert.ok(DICTIONARIES.es[key].trim().length > 0, `ES key ${key} must not be empty`);
  }
});

test('Zero literal U+2014 em dashes across web/i18n.js, index.html, app.js, display.js, style.css, sw.js', () => {
  const files = ['i18n.js', 'index.html', 'app.js', 'display.js', 'style.css', 'sw.js'];
  for (const f of files) {
    const content = readWebText(f);
    assert.equal(
      content.includes('\u2014'),
      false,
      `web/${f} must contain zero literal U+2014 em dashes`,
    );
  }
});

test('Default, normalization, URL query override, and localStorage persistence contract', () => {
  assert.equal(normalizeLang(undefined), 'en');
  assert.equal(normalizeLang(null), 'en');
  assert.equal(normalizeLang(''), 'en');
  assert.equal(normalizeLang('fr'), 'en');
  assert.equal(normalizeLang('de-DE'), 'en');
  assert.equal(normalizeLang('en'), 'en');
  assert.equal(normalizeLang('EN'), 'en');
  assert.equal(normalizeLang('es'), 'es');
  assert.equal(normalizeLang('ES'), 'es');
  assert.equal(normalizeLang('es-419'), 'es');

  const store = createMemoryStorage();
  assert.equal(detectInitialLang({ search: '', storage: store }), 'en');

  assert.equal(persistLang('es', store), 'es');
  assert.equal(store.getItem(LANG_STORAGE_KEY), 'es');
  assert.equal(detectInitialLang({ search: '', storage: store }), 'es');

  // ?lang= overrides persisted localStorage
  assert.equal(detectInitialLang({ search: '?lang=en', storage: store }), 'en');
  assert.equal(detectInitialLang({ search: '?foo=1&lang=es', storage: store }), 'es');
  // Unknown ?lang= falls back to persisted storage
  assert.equal(detectInitialLang({ search: '?lang=jp', storage: store }), 'es');

  // Throwing localStorage methods AND throwing globalThis.localStorage getter must never crash
  const throwingStorage = {
    getItem() { throw new Error('SecurityError'); },
    setItem() { throw new Error('QuotaExceededError'); },
  };
  assert.equal(detectInitialLang({ search: '', storage: throwingStorage }), 'en');
  assert.equal(detectInitialLang({ search: '?lang=es', storage: throwingStorage }), 'es');
  assert.equal(persistLang('es', throwingStorage), 'es');

  const prevLocalStorageDesc = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    get() { throw new Error('SecurityError'); },
  });
  try {
    assert.equal(detectInitialLang(), 'en');
    assert.equal(detectInitialLang({ search: '?lang=es' }), 'es');
    assert.equal(persistLang('es'), 'es');
  } finally {
    if (prevLocalStorageDesc) {
      Object.defineProperty(globalThis, 'localStorage', prevLocalStorageDesc);
    } else {
      delete globalThis.localStorage;
    }
  }

  assert.equal(t('en', 'rail.workerOne', { n: 1 }), '1 worker');
  assert.equal(t('es', 'rail.workerOne', { n: 1 }), '1 hilo');
  assert.equal(t('es', 'rail.workerMany', { n: 4 }), '4 hilos');
});

test('web/display.js returns English on 1-arg calls and natural Spanish forensic terminology on es calls', () => {
  const genuine = {
    veredicto: 'GENUINE LOSSLESS',
    score: 0.96,
    md5: { estado: 'match', calculado: 'a1b2c3d4e5f60708' },
    meta: { bits_per_sample: 24, sample_rate: 96000, canales: 2 },
    esp: { techo_hz: 44100, techo_rel_nyquist: 0.92, corte_detectado: false },
    bdi: { aplica: true, lsbs: 'active', resolucion_efectiva_bits: 24 },
    clip: { hay_clipping: false, runs_clip: 0 },
    album_coherence_action: 'rescued_lossless',
  };
  const upscale = {
    veredicto: 'PROBABLE UPSCALE',
    score: 0.14,
    md5: { estado: 'match', calculado: '1122334455667788' },
    meta: { bits_per_sample: 16, sample_rate: 44100, canales: 1 },
    esp: {
      techo_hz: 20000,
      techo_rel_nyquist: 0.91,
      corte_detectado: true,
      clase_corte: 'far_cutoff',
      frecuencia_corte: 20000,
    },
    bdi: { aplica: false },
    clip: { hay_clipping: true, runs_clip: 3 },
    album_coherence_action: 'convicted_lossy',
  };
  const silence = { error: 'Digital silence: no analyzable audio' };

  // 1-arg default English checks
  assert.deepEqual(verdictDisplay(genuine), { label: 'GENUINE LOSSLESS', tone: 'ok' });
  assert.deepEqual(verdictDisplay(upscale), { label: 'PROBABLE UPSCALE', tone: 'bad' });
  assert.equal(integrityAxisLabel(genuine), 'Verified (MD5 match)');
  assert.equal(originAxisLabel(upscale), 'Lossy or upscale evidence detected');

  // Spanish checks
  assert.deepEqual(verdictDisplay(genuine, 'es'), { label: 'LOSSLESS GENUINO', tone: 'ok' });
  assert.deepEqual(verdictDisplay({ veredicto: 'PROBABLY LOSSLESS' }, 'es'), { label: 'PROBABLEMENTE LOSSLESS', tone: 'ok' });
  assert.deepEqual(verdictDisplay({ veredicto: 'SUSPICIOUS' }, 'es'), { label: 'SOSPECHOSO', tone: 'warn' });
  assert.deepEqual(verdictDisplay(upscale, 'es'), { label: 'PROBABLE REESCALADO', tone: 'bad' });
  assert.deepEqual(verdictDisplay({ md5: { estado: 'mismatch' } }, 'es'), { label: 'MD5 CORRUPTO', tone: 'danger' });
  assert.deepEqual(verdictDisplay(silence, 'es'), { label: 'INDETERMINADO', tone: 'unknown' });
  assert.deepEqual(verdictDisplay({ error: 'Invalid FLAC header' }, 'es'), { label: 'ERROR', tone: 'danger' });

  assert.deepEqual(
    getFilters('es').map(([k, label]) => [k, label]),
    [
      ['all', 'Todas'],
      ['flagged', 'Marcadas'],
      ['suspicious', 'Sospechosas'],
      ['errors', 'Errores'],
    ],
  );

  assert.equal(fmtDepth(24, 'es'), '24 bits');
  assert.equal(channelsText(genuine.meta, 'es'), 'Estéreo');
  assert.equal(channelsText(upscale.meta, 'es'), 'Mono');
  assert.equal(channelsText({ canales: 6 }, 'es'), '6 can.');
  assert.equal(ceilingText(genuine, 'es'), '44.1 kHz (92% Nyq)');
  assert.equal(cutoffText(genuine, 'es'), 'sin corte');
  assert.equal(cutoffText(upscale, 'es'), 'corte artificial · 20.0 kHz');
  assert.equal(lsbText(genuine, 'es'), 'activos · 24/24 bits');
  assert.equal(lsbText(upscale, 'es'), 'no aplica');
  assert.equal(clippingText(genuine, 'es'), 'sin clipping');
  assert.equal(clippingText(upscale, 'es'), '3 ráfaga(s) a escala completa');
  assert.equal(md5Detail(genuine, 'es'), 'verificado · a1b2c3d4…');
  assert.equal(coherenceText(genuine, 'es'), 'Verificado por coherencia de álbum');
  assert.equal(coherenceText(upscale, 'es'), 'Marcado por quórum lossy de álbum');

  assert.equal(integrityAxisLabel(genuine, 'es'), 'Verificado (MD5 coincide)');
  assert.equal(integrityAxisLabel({ md5: { estado: 'mismatch' } }, 'es'), 'Corrupto (MD5 no coincide)');
  assert.equal(integrityAxisLabel({ md5: { estado: 'absent' } }, 'es'), 'No incrustado (sin MD5)');
  assert.equal(integrityAxisLabel({ md5: { estado: 'not_supported' } }, 'es'), 'No soportado por el contenedor');
  assert.equal(integrityAxisLabel({ md5: { estado: 'unverifiable' } }, 'es'), 'No verificable en esta profundidad');
  assert.equal(md5Detail({ md5: { estado: 'not_supported' } }, 'en'), 'not supported');
  assert.equal(md5Detail({ md5: { estado: 'not_supported' } }, 'es'), 'no soportado');
  assert.equal(
    translateCoreMessage('es', '32-bit float PCM container: integer bit-depth padding check skipped'),
    'Contenedor PCM flotante de 32 bits: comprobación de relleno entero omitida',
  );
  assert.equal(
    translateCoreMessage('es', 'Not supported by container (WAV)'),
    'No soportado por el contenedor (WAV)',
  );

  assert.equal(originAxisLabel(genuine, 'es'), 'Sin evidencia lossy detectada');
  assert.equal(originAxisLabel(upscale, 'es'), 'Evidencia lossy o de reescalado detectada');
  assert.equal(originAxisLabel({ veredicto: 'SUSPICIOUS' }, 'es'), 'Revisión recomendada');
  assert.equal(originAxisLabel(silence, 'es'), 'No concluyente');

  const esContrastCaveat = integrityOriginCaveat(upscale, 'es');
  assert.match(esContrastCaveat, /integridad del flujo está intacta/i);
  assert.match(esContrastCaveat, /evidencia lossy o de reescalado/i);

  assert.deepEqual(inspectorEmptyState(genuine, 'es'), ['No se detectaron anomalías', 'ok']);
  assert.deepEqual(inspectorEmptyState(silence, 'es'), [
    'Indeterminado: audio analizable insuficiente para emitir un veredicto.',
    'unknown',
  ]);
  assert.deepEqual(inspectorEmptyState({ error: 'Decode error' }, 'es'), [
    'No se pudo verificar la pista.',
    'danger',
  ]);

  // Core message translation preserves technical tokens while translating to Spanish
  const coreEs = translateCoreMessage(
    'es',
    'Full-bandwidth lossy transcode signature: phase-locked lapped transform quantization lattice detected (PQMF-576, Z = 5.40 sigma)',
  );
  assert.match(coreEs, /PQMF-576/);
  assert.match(coreEs, /Z = 5\.40 sigma/);
  assert.match(coreEs, /rejilla de cuantización/i);
  assert.equal(
    translateCoreMessage('es', 'Spectral ceiling 21.7 kHz (98% of Nyquist)'),
    'Techo espectral 21.7 kHz (98% de Nyquist)',
  );
  assert.equal(
    translateCoreMessage('es', 'STREAMINFO MD5 verified (match)'),
    'STREAMINFO MD5 verificado (coincide)',
  );
});

test('web/index.html exposes #lang selector in #topbar with en and es options', () => {
  const html = readWebText('index.html');
  const topbarStart = html.indexOf('<header id="topbar">');
  const topbarEnd = html.indexOf('</header>', topbarStart);
  assert.ok(topbarStart !== -1 && topbarEnd > topbarStart, 'Expected <header id="topbar"> in web/index.html');
  const topbarHtml = html.slice(topbarStart, topbarEnd);

  assert.match(topbarHtml, /<select[^>]*id="lang"[^>]*>/);
  assert.match(topbarHtml, /<option value="en">EN<\/option>/);
  assert.match(topbarHtml, /<option value="es">ES<\/option>/);
});

test('Live EN -> ES -> EN switch re-renders active UI, inspector, and report modal without losing scan state', async () => {
  const html = readWebText('index.html');
  const { document, Option } = createMinimalDomFromHtml(html);
  const storage = createMemoryStorage();
  const wasmPath = path.join(webDir, 'flac_verifier_wasm.wasm');
  const wasmBytes = fs.readFileSync(wasmPath);

  const specRef = {
    width: 4,
    height: 2,
    sampleRate: 44100,
    nyquistHz: 22050,
    durationS: 12.0,
    minDb: -130,
    maxDb: 0,
    gridBytes: new Uint8Array([10, 40, 80, 120, 160, 200, 220, 250]),
  };

  const trackFixtures = {
    '01_genuine.flac': {
      result: {
        archivo: '01_genuine.flac',
        veredicto: 'GENUINE LOSSLESS',
        score: 0.98,
        dr: 11,
        meta: { bits_per_sample: 24, sample_rate: 96000, canales: 2 },
        md5: { estado: 'match', calculado: 'deadbeef12345678' },
        esp: { techo_hz: 44000, techo_rel_nyquist: 0.92, corte_detectado: false },
        bdi: { aplica: true, lsbs: 'active', resolucion_efectiva_bits: 24 },
        clip: { hay_clipping: false, runs_clip: 0 },
        problemas: [],
        notes: [],
      },
      spec: null,
    },
    '02_transcode.flac': {
      result: {
        archivo: '02_transcode.flac',
        veredicto: 'PROBABLE UPSCALE',
        score: 0.12,
        dr: 8,
        meta: { bits_per_sample: 16, sample_rate: 44100, canales: 2 },
        md5: { estado: 'match', calculado: 'cafebabe87654321' },
        esp: {
          techo_hz: 20000,
          techo_rel_nyquist: 0.91,
          corte_detectado: true,
          clase_corte: 'far_cutoff',
          frecuencia_corte: 20000,
        },
        bdi: { aplica: false },
        clip: { hay_clipping: false, runs_clip: 0 },
        problemas: [
          'Full-bandwidth lossy transcode signature: phase-locked lapped transform quantization lattice detected (PQMF-576, Z = 5.40 sigma)',
        ],
        notes: [],
      },
      spec: specRef,
    },
    '03_pending.flac': {
      result: {
        archivo: '03_pending.flac',
        veredicto: 'GENUINE LOSSLESS',
        score: 0.95,
        dr: 10,
        meta: { bits_per_sample: 16, sample_rate: 44100, canales: 2 },
        md5: { estado: 'match', calculado: '12345678deadbeef' },
        esp: { techo_hz: 22050, techo_rel_nyquist: 1.0, corte_detectado: false },
        bdi: { aplica: false },
        clip: { hay_clipping: false, runs_clip: 0 },
        problemas: [],
        notes: [],
      },
      spec: null,
    },
  };

  let workerAnalyzeCalls = 0;
  let releasePendingTrack = null;
  let onSecondTrackRendered = null;
  const secondTrackPromise = new Promise((resolve) => {
    onSecondTrackRendered = resolve;
  });

  class MockWorker {
    constructor() {
      this.onmessage = null;
      this.onerror = null;
    }
    postMessage(msg) {
      if (msg.type === 'init') {
        queueMicrotask(() => this.onmessage?.({ data: { type: 'ready', engineVersion: '18.0' } }));
        return;
      }
      if (msg.type === 'call') {
        if (msg.fn === 'sort_names') {
          const names = JSON.parse(msg.args[0]).slice().sort();
          queueMicrotask(() => this.onmessage?.({ data: { type: 'value', id: msg.id, value: JSON.stringify(names) } }));
          return;
        }
        if (msg.fn === 'disposition') {
          queueMicrotask(() => this.onmessage?.({ data: { type: 'value', id: msg.id, value: 'immediate' } }));
          return;
        }
        if (msg.fn === 'coherence') {
          queueMicrotask(() => this.onmessage?.({ data: { type: 'value', id: msg.id, value: JSON.stringify({ updated: false, results: [] }) } }));
          return;
        }
      }
      if (msg.type === 'analyze') {
        workerAnalyzeCalls += 1;
        const name = path.basename(msg.vpath);
        const fixture = trackFixtures[name];
        const reply = () => this.onmessage?.({
          data: {
            type: 'result',
            id: msg.id,
            json: JSON.stringify(fixture.result),
            png: null,
            spec: fixture.spec,
            disposition: 'immediate',
          },
        });
        if (name === '03_pending.flac') {
          releasePendingTrack = reply;
          onSecondTrackRendered?.();
        } else {
          queueMicrotask(reply);
        }
      }
    }
    terminate() {}
  }

  const prevGlobals = {
    document: globalThis.document,
    window: globalThis.window,
    localStorage: globalThis.localStorage,
    Option: globalThis.Option,
    location: globalThis.location,
    fetch: globalThis.fetch,
    Worker: globalThis.Worker,
  };

  globalThis.document = document;
  globalThis.window = { open() {} };
  globalThis.localStorage = storage;
  globalThis.Option = Option;
  globalThis.location = { hostname: '', pathname: '/', search: '' };
  globalThis.Worker = MockWorker;
  globalThis.fetch = async (url) => {
    const str = String(url);
    if (str.endsWith('flac_verifier_wasm.wasm')) {
      return new Response(wasmBytes, {
        status: 200,
        headers: { 'content-type': 'application/wasm' },
      });
    }
    throw new Error(`Unexpected fetch in test: ${str}`);
  };

  try {
    const app = await import(`../app.js?t=${Date.now()}`);
    const { state, applyLanguage, openWebReportModal, renderWarnings } = app;

    // Force 1 worker so 01 and 02 complete while 03 pauses in-flight (statusKey = 'analyzing')
    document.getElementById('workers').value = '1';
    document.getElementById('ignore-cache').checked = true;

    const files = Object.keys(trackFixtures).map((name) => new File([new Uint8Array(64)], name, {
      type: 'audio/flac',
      lastModified: 1000,
    }));
    const filesInput = document.getElementById('files-input');
    filesInput.onchange({ target: { files, value: 'selected' } });

    await secondTrackPromise;
    // Allow rAF / setTimeout(16) renderTable frame to flush for the first two completed tracks
    await new Promise((resolve) => setTimeout(resolve, 40));

    assert.equal(state.statusKey, 'analyzing');
    assert.equal(state.done, 2);
    assert.equal(state.total, 3);
    assert.equal(state.rows.size, 2);

    // Select the second track via its rendered table row click handler
    const rowsEl = document.getElementById('rows');
    assert.equal(rowsEl.children.length, 2);
    const transcodeRowEl = rowsEl.children[1];
    transcodeRowEl.onclick();

    state.warnings.set('Files', { raw: 'Album consistency check failed. Re-analyze this album.' });
    renderWarnings();

    const transcodeRow = state.rows.get(state.selected);
    assert.ok(transcodeRow, 'Expected selected row for 02_transcode.flac');
    await openWebReportModal('track', transcodeRow);

    // Baseline English checks mid-scan
    assert.equal(document.documentElement.lang, 'en');
    assert.equal(document.getElementById('state').textContent, 'Analyzing');
    assert.equal(document.getElementById('report-modal').hidden, false);
    assert.equal(document.getElementById('rep-title').textContent, 'Report Verdict Issue');

    const decodeCallsBeforeSwitch = workerAnalyzeCalls;

    // Switch live via #lang selector to Spanish while scan is active
    const langSel = document.getElementById('lang');
    langSel.value = 'es';
    langSel.onchange({ target: langSel });

    assert.equal(state.lang, 'es');
    assert.equal(document.documentElement.lang, 'es');
    assert.equal(storage.getItem(LANG_STORAGE_KEY), 'es');
    assert.match(document.title, /Detector Online Gratuito/i);

    assert.equal(document.getElementById('state').textContent, 'Analizando');
    assert.equal(document.getElementById('workers').options[0].textContent, '1 hilo');
    assert.equal(document.getElementById('workers').options[1].textContent, '2 hilos');

    assert.deepEqual(
      document.getElementById('filters').children.map((b) => b.textContent),
      ['Todas (2)', 'Marcadas (1)', 'Sospechosas (0)', 'Errores (0)'],
    );
    assert.deepEqual(
      document.getElementById('head').children.map((th) => th.textContent),
      ['Pista', 'Veredicto', 'Puntuación', 'Hallazgos'],
    );

    const rowsTextEs = document.getElementById('rows').textContent;
    assert.match(rowsTextEs, /LOSSLESS GENUINO/);
    assert.match(rowsTextEs, /PROBABLE REESCALADO/);

    const inspEs = document.getElementById('inspector').textContent;
    assert.match(inspEs, /Análisis de origen/);
    assert.match(inspEs, /Integridad del flujo \(MD5\)/);
    assert.match(inspEs, /Evidencia forense/);
    assert.match(inspEs, /Telemetría/);
    assert.match(inspEs, /rejilla de cuantización/i);
    assert.match(inspEs, /PQMF-576/);
    assert.match(inspEs, /corte artificial · 20\.0 kHz/);
    assert.equal(
      document.getElementById('inspector').children.some((node) => node.children?.some((c) => c.tagName === 'CANVAS')),
      true,
      'Spectrogram canvas must be rendered from in-memory r.spec on ES switch',
    );
    assert.equal(
      workerAnalyzeCalls,
      decodeCallsBeforeSwitch,
      'Switching language must not re-decode audio via Worker',
    );

    assert.equal(document.getElementById('report-modal').hidden, false);
    assert.equal(document.getElementById('rep-title').textContent, 'Reportar fallo de veredicto');
    assert.equal(document.getElementById('rep-step1-btn').textContent, 'Copiar JSON diagnóstico');
    assert.match(document.getElementById('warnings').textContent, /Vuelve a analizar este álbum/);

    // Verify scan state and in-memory spectrogram reference remain completely preserved
    assert.equal(state.rows.size, 2);
    assert.equal(state.albums.length, 1);
    assert.equal(state.selected, transcodeRow.relPath);
    assert.equal(state.done, 2);
    assert.equal(state.total, 3);
    assert.equal(state.statusKey, 'analyzing');
    assert.strictEqual(state.rows.get(transcodeRow.relPath).spec, specRef);

    // Switch back to English via applyLanguage('en')
    applyLanguage('en');

    assert.equal(state.lang, 'en');
    assert.equal(document.documentElement.lang, 'en');
    assert.equal(storage.getItem(LANG_STORAGE_KEY), 'en');
    assert.equal(document.getElementById('state').textContent, 'Analyzing');
    assert.equal(document.getElementById('workers').options[0].textContent, '1 worker');
    assert.deepEqual(
      document.getElementById('filters').children.map((b) => b.textContent),
      ['All (2)', 'Flagged (1)', 'Suspicious (0)', 'Errors (0)'],
    );
    assert.deepEqual(
      document.getElementById('head').children.map((th) => th.textContent),
      ['Track', 'Verdict', 'Score', 'Issues'],
    );
    assert.match(document.getElementById('rows').textContent, /GENUINE LOSSLESS/);
    assert.match(document.getElementById('rows').textContent, /PROBABLE UPSCALE/);
    assert.match(document.getElementById('inspector').textContent, /Forensic Evidence/);
    assert.match(document.getElementById('inspector').textContent, /Telemetry/);
    assert.equal(document.getElementById('rep-title').textContent, 'Report Verdict Issue');
    assert.equal(workerAnalyzeCalls, decodeCallsBeforeSwitch);

    // Scan state still intact after EN -> ES -> EN round trip
    assert.equal(state.rows.size, 2);
    assert.equal(state.selected, transcodeRow.relPath);
    assert.equal(state.done, 2);
    assert.equal(state.total, 3);
    assert.equal(state.statusKey, 'analyzing');
    assert.strictEqual(state.rows.get(transcodeRow.relPath).spec, specRef);

    // Finish the in-flight 3rd track cleanly so scheduler tears down workers
    releasePendingTrack();
    await new Promise((resolve) => setTimeout(resolve, 40));
    assert.equal(state.done, 3);
    assert.equal(state.rows.size, 3);
    assert.equal(state.statusKey, 'idle');
  } finally {
    globalThis.document = prevGlobals.document;
    globalThis.window = prevGlobals.window;
    globalThis.localStorage = prevGlobals.localStorage;
    globalThis.Option = prevGlobals.Option;
    globalThis.location = prevGlobals.location;
    globalThis.fetch = prevGlobals.fetch;
    globalThis.Worker = prevGlobals.Worker;
  }
});

test('Web UX v4.3.0: truncated FLAC translation/note, PROBABLY LOSSLESS Pass hint, and Forensic Evidence micro-help', async () => {
  const truncEn = 'Could not decode the audio: truncated FLAC stream: unexpected EOF; file ended before completing declared audio frames';
  const truncEs = translateCoreMessage('es', truncEn);
  assert.match(truncEs, /flujo FLAC truncado/i);
  assert.match(truncEs, /unexpected EOF/);
  assert.match(truncEs, /tramas de audio declaradas/i);

  assert.match(t('en', 'verdictTip.probablyLossless'), /^Pass \(not a warning\)/);
  assert.match(t('es', 'verdictTip.probablyLossless'), /^Aprobado \(no es una alerta\)/);
  assert.match(t('en', 'inspector.truncatedNote'), /flac -t/);
  assert.match(t('es', 'inspector.truncatedNote'), /foobar2000/);
  assert.match(t('en', 'inspector.evidenceHelp'), /STREAMINFO MD5/);
  assert.match(t('es', 'inspector.evidenceHelp'), /STREAMINFO MD5/);

  const html = readWebText('index.html');
  const { document, Option } = createMinimalDomFromHtml(html);
  const storage = createMemoryStorage();
  const prevGlobals = {
    document: globalThis.document,
    window: globalThis.window,
    localStorage: globalThis.localStorage,
    Option: globalThis.Option,
    location: globalThis.location,
  };
  globalThis.document = document;
  globalThis.window = { open() {} };
  globalThis.localStorage = storage;
  globalThis.Option = Option;
  globalThis.location = { hostname: '', pathname: '/', search: '' };

  try {
    const app = await import(`../app.js?t=${Date.now()}_ux`);
    const { state, applyLanguage, renderInspector, renderTable } = app;

    state.rows = new Map([
      ['Album/01_warm.flac', {
        album: 'Album',
        relPath: 'Album/01_warm.flac',
        result: {
          archivo: '01_warm.flac',
          veredicto: 'PROBABLY LOSSLESS',
          score: 0.78,
          md5: { estado: 'match' },
          meta: { bits_per_sample: 16, sample_rate: 44100, canales: 2 },
          esp: { techo_hz: 17500, techo_rel_nyquist: 0.79, corte_detectado: false },
          problemas: [],
          notes: [],
        },
        url: null, spec: null, coherenceFailed: false,
      }],
      ['Album/02_trunc.flac', {
        album: 'Album',
        relPath: 'Album/02_trunc.flac',
        result: {
          archivo: '02_trunc.flac',
          error: truncEn,
        },
        url: null, spec: null, coherenceFailed: false,
      }],
    ]);

    state.selected = 'Album/01_warm.flac';
    applyLanguage('en', { persist: false });
    renderTable();
    renderInspector();
    const inspWarmEn = document.getElementById('inspector').textContent;
    assert.match(inspWarmEn, /Pass \(not a warning\)/);
    assert.match(inspWarmEn, /Combines STREAMINFO MD5 integrity/);

    state.selected = 'Album/02_trunc.flac';
    applyLanguage('es', { persist: false });
    renderInspector();
    const inspTruncEs = document.getElementById('inspector').textContent;
    assert.match(inspTruncEs, /flujo FLAC truncado/i);
    assert.match(inspTruncEs, /foobar2000/);
    assert.match(inspTruncEs, /Combina integridad STREAMINFO MD5/);
  } finally {
    globalThis.document = prevGlobals.document;
    globalThis.window = prevGlobals.window;
    globalThis.localStorage = prevGlobals.localStorage;
    globalThis.Option = prevGlobals.Option;
    globalThis.location = prevGlobals.location;
  }
});

test('Desktop ui_v3 v4.3.1 i18n keys exist in EN and ES with full parity', async () => {
  const desktopI18n = await import('../../crates/flac-verifier-desktop/ui_v3/i18n.js');
  const enKeys = Object.keys(desktopI18n.DICTIONARIES.en).sort();
  const esKeys = Object.keys(desktopI18n.DICTIONARIES.es).sort();
  assert.deepEqual(esKeys, enKeys);
  for (const key of ['subbar.sortIssuePct', 'albums.colIssuePct', 'albums.issueSummaryTitle']) {
    assert.ok(desktopI18n.DICTIONARIES.en[key], `Missing EN key: ${key}`);
    assert.ok(desktopI18n.DICTIONARIES.es[key], `Missing ES key: ${key}`);
  }
});

test('Web Stage 2 (ALAC + WavPack) EN/ES translations and CORE_REGEX_ES rules', () => {
  assert.equal(
    translateCoreMessage('es', 'Not supported by container (ALAC)'),
    'No soportado por el contenedor (ALAC)',
  );
  assert.equal(
    translateCoreMessage('es', 'WavPack MD5 verified (match)'),
    'MD5 de WavPack verificado (coincide)',
  );
  assert.equal(
    translateCoreMessage('es', 'WavPack stream has no MD5 checksum sub-block recorded'),
    'El flujo WavPack no tiene sub-bloque de suma MD5 registrado',
  );
  assert.equal(
    translateCoreMessage('es', 'WavPack MD5 does not match the decoded audio - file corrupt or modified'),
    'El MD5 de WavPack no coincide con el audio decodificado - archivo corrupto o modificado',
  );
  assert.equal(
    translateCoreMessage('es', 'Lossy AAC inside .m4a container (not ALAC lossless)'),
    'AAC con pérdida dentro de contenedor .m4a (no es ALAC lossless)',
  );
  assert.equal(
    translateCoreMessage('es', 'WavPack hybrid lossy stream (missing .wvc correction file)'),
    'Flujo híbrido lossy de WavPack (falta archivo de corrección .wvc)',
  );
  assert.equal(
    translateCoreMessage('es', 'Not a valid FLAC, WAV, AIFF, ALAC, or WavPack signature'),
    'No es una firma válida de FLAC, WAV, AIFF, ALAC o WavPack',
  );
  assert.equal(
    translateCoreMessage('es', 'WavPack DSD streams are not supported (PCM only)'),
    'Los flujos WavPack DSD no son compatibles (solo PCM)',
  );
  assert.equal(
    translateCoreMessage('es', 'Could not read ALAC metadata: truncated box'),
    'No se pudieron leer los metadatos ALAC: truncated box',
  );
  assert.equal(
    translateCoreMessage('es', 'Could not read WavPack metadata: bad block'),
    'No se pudieron leer los metadatos WavPack: bad block',
  );
  assert.equal(
    translateCoreMessage(
      'es',
      'Could not decode the audio: truncated ALAC stream: unexpected EOF; file ended before completing declared audio frames',
    ),
    'No se pudo decodificar el audio: flujo ALAC truncado (unexpected EOF); el archivo terminó antes de completar las tramas de audio declaradas',
  );
  assert.equal(
    translateCoreMessage('es', 'Could not decode the audio: truncated WavPack stream: short block'),
    'No se pudo decodificar el audio: flujo WavPack truncado (short block)',
  );
  assert.equal(
    translateCoreMessage('es', 'ALAC decode error: invalid frame'),
    'Error de decodificación ALAC: invalid frame',
  );
  assert.equal(
    translateCoreMessage('es', 'Could not decode the audio: ALAC decode error: invalid frame'),
    'Error de decodificación ALAC: invalid frame',
  );
  assert.equal(
    translateCoreMessage('es', 'WavPack decode error: WavPack block CRC mismatch'),
    'Error de decodificación WavPack: WavPack block CRC mismatch',
  );
  assert.equal(
    translateCoreMessage('es', 'Could not decode the audio: WavPack decode error: WavPack block CRC mismatch'),
    'Error de decodificación WavPack: WavPack block CRC mismatch',
  );
  assert.equal(
    translateCoreMessage('es', 'Unsupported non-ALAC codec inside .m4a container (Opus)'),
    'Códec no ALAC no compatible dentro del contenedor .m4a (Opus)',
  );
  assert.match(t('en', 'error.noFlacFiles'), /\.m4a, or \.wv/);
  assert.match(t('es', 'error.noFlacFiles'), /\.m4a o \.wv/);
});
