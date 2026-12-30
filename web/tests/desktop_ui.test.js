// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Black-box acceptance tests for Desktop ui_v3 Shift+Click selection (R1) and EN/ES i18n (R3).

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
  translateVerdict,
  translateMd5Status,
  translateAxis,
  translatePrimaryFinding,
  translateCoherenceSummary,
  translateCoreEvidence,
  translateSpecMarkerLabel,
} from '../../crates/flac-verifier-desktop/ui_v3/i18n.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..', '..');
const uiDir = path.join(repoRoot, 'crates', 'flac-verifier-desktop', 'ui_v3');

function readUiText(rel) {
  return fs.readFileSync(path.join(uiDir, rel), 'utf8');
}

function createMemoryStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem(k) { return map.has(k) ? map.get(k) : null; },
    setItem(k, v) { map.set(String(k), String(v)); },
    removeItem(k) { map.delete(k); },
  };
}

function parseCssBlocks(css) {
  const cleaned = css.replace(/\/\*[\s\S]*?\*\//g, '');
  const blocks = [];
  const re = /([^{}]+)\{([^{}]+)\}/g;
  let m;
  while ((m = re.exec(cleaned)) !== null) {
    const selectors = m[1]
      .split(',')
      .map((s) => s.trim().replace(/\s+/g, ' '))
      .filter(Boolean);
    const body = m[2];
    blocks.push({ selectors, body });
  }
  return blocks;
}

function createDesktopDom(html) {
  const VOID_TAGS = new Set(['area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param', 'source', 'track', 'wbr', 'path', 'circle', 'rect', 'line', 'polyline', 'polygon']);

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
    toggle(name, force) {
      const want = force === undefined ? !this._set.has(name) : Boolean(force);
      if (want) this._set.add(name);
      else this._set.delete(name);
      this._el._className = [...this._set].join(' ');
      return want;
    }
    contains(name) { return this._set.has(name); }
    _syncFromString(str) {
      this._set = new Set(String(str || '').split(/\s+/).filter(Boolean));
    }
  }

  const HTML_ENTITIES = {
    amp: '&',
    lt: '<',
    gt: '>',
    quot: '"',
    '#39': "'",
  };
  function decodeEntities(s) {
    return String(s).replace(/&(amp|lt|gt|quot|#39);/g, (_, k) => HTML_ENTITIES[k]);
  }

  function matchesSimple(el, part) {
    if (!el || typeof el === 'string' || !el.tagName) return false;
    let rest = part.trim();
    if (!rest) return false;
    let negHidden = false;
    if (rest.includes(':not([hidden])')) {
      negHidden = true;
      rest = rest.replace(':not([hidden])', '');
    }
    if (negHidden && el.hidden) return false;

    const tagM = rest.match(/^([a-z0-9*_-]+)/i);
    if (tagM) {
      if (tagM[1] !== '*' && el.tagName.toLowerCase() !== tagM[1].toLowerCase()) return false;
      rest = rest.slice(tagM[0].length);
    }

    while (rest.length > 0) {
      if (rest[0] === '#') {
        const m = rest.slice(1).match(/^([a-z0-9_-]+)/i);
        if (!m || el.id !== m[1]) return false;
        rest = rest.slice(1 + m[1].length);
      } else if (rest[0] === '.') {
        const m = rest.slice(1).match(/^([a-z0-9_-]+)/i);
        if (!m || !el.classList.contains(m[1])) return false;
        rest = rest.slice(1 + m[1].length);
      } else if (rest[0] === '[') {
        const close = rest.indexOf(']');
        if (close === -1) return false;
        const inner = rest.slice(1, close);
        const eq = inner.indexOf('=');
        if (eq === -1) {
          if (!el.hasAttribute(inner)) return false;
        } else {
          const k = inner.slice(0, eq).trim();
          const v = inner.slice(eq + 1).trim().replace(/^["']|["']$/g, '');
          if (el.getAttribute(k) !== v) return false;
        }
        rest = rest.slice(close + 1);
      } else {
        return false;
      }
    }
    return true;
  }

  function matchesSelector(el, selector) {
    const branches = String(selector).split(',').map((s) => s.trim()).filter(Boolean);
    for (const branch of branches) {
      const parts = branch.trim().split(/\s+/);
      let cur = el;
      if (!matchesSimple(cur, parts[parts.length - 1])) continue;
      let ok = true;
      for (let i = parts.length - 2; i >= 0; i--) {
        let p = cur.parentNode;
        while (p && !matchesSimple(p, parts[i])) p = p.parentNode;
        if (!p) { ok = false; break; }
        cur = p;
      }
      if (ok) return true;
    }
    return false;
  }

  class MockElement {
    constructor(tagName) {
      this.tagName = String(tagName || 'div').toUpperCase();
      this.children = [];
      this.childNodes = [];
      this.parentNode = null;
      this._className = '';
      this.classList = new MockClassList(this);
      this.dataset = {};
      this.attributes = new Map();
      this.id = '';
      this.hidden = false;
      this.disabled = false;
      this.checked = false;
      this.value = '';
      this.title = '';
      this.placeholder = '';
      this.scrollTop = 0;
      this.scrollHeight = 1000;
      this.clientHeight = 680;
      this.offsetHeight = 0;
      this._listeners = new Map();
      this.style = {
        _props: new Map(),
        setProperty(k, v) { this._props.set(k, v); },
        getPropertyValue(k) { return this._props.get(k) || ''; },
      };
      if (this.tagName === 'CANVAS') {
        this.width = 712;
        this.height = 352;
      }
    }

    get className() { return this._className; }
    set className(v) {
      this._className = String(v || '');
      this.classList._syncFromString(this._className);
      this.attributes.set('class', this._className);
    }

    get options() {
      if (this.tagName !== 'SELECT') return [];
      return this.querySelectorAll('option');
    }

    get textContent() {
      return this.childNodes.map((n) => (typeof n === 'string' ? n : n.textContent)).join('');
    }
    set textContent(v) {
      this.children = [];
      this.childNodes = v == null || v === '' ? [] : [String(v)];
    }

    get innerHTML() {
      return this.childNodes.map((n) => (typeof n === 'string' ? n : n.outerHTML)).join('');
    }
    set innerHTML(v) {
      this.children = [];
      this.childNodes = [];
      const parsed = parseHtmlFragment(String(v ?? ''));
      for (const node of parsed) {
        if (typeof node === 'string') {
          this.childNodes.push(node);
        } else {
          node.parentNode = this;
          this.children.push(node);
          this.childNodes.push(node);
        }
      }
      if (this.tagName === 'SELECT') {
        const opts = this.options;
        if (opts.length && !opts.some((o) => o.value === this.value)) {
          const sel = opts.find((o) => o.hasAttribute('selected')) || opts[0];
          this.value = sel ? sel.value : '';
        }
      }
    }

    get outerHTML() {
      return `<${this.tagName.toLowerCase()}>${this.innerHTML}</${this.tagName.toLowerCase()}>`;
    }

    hasAttribute(k) {
      if (k === 'hidden') return this.hidden;
      if (k === 'disabled') return this.disabled;
      if (k === 'checked') return this.checked;
      return this.attributes.has(k);
    }
    getAttribute(k) {
      if (k === 'id') return this.id || null;
      if (k === 'class') return this._className || null;
      if (k === 'title') return this.title || null;
      return this.attributes.has(k) ? this.attributes.get(k) : null;
    }
    setAttribute(k, v) {
      const val = String(v ?? '');
      this.attributes.set(k, val);
      if (k === 'id') this.id = val;
      else if (k === 'class') this.className = val;
      else if (k === 'title') this.title = val;
      else if (k === 'placeholder') this.placeholder = val;
      else if (k === 'value') this.value = val;
      else if (k === 'hidden') this.hidden = true;
      else if (k === 'disabled') this.disabled = true;
      else if (k === 'checked') this.checked = true;
      else if (k.startsWith('data-')) {
        const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
        this.dataset[camel] = val;
      }
    }
    removeAttribute(k) {
      this.attributes.delete(k);
      if (k === 'hidden') this.hidden = false;
      if (k === 'disabled') this.disabled = false;
      if (k === 'checked') this.checked = false;
    }

    appendChild(node) {
      if (typeof node === 'string') {
        this.childNodes.push(node);
      } else if (node) {
        node.parentNode = this;
        this.children.push(node);
        this.childNodes.push(node);
      }
      return node;
    }
    removeChild(node) {
      this.children = this.children.filter((c) => c !== node);
      this.childNodes = this.childNodes.filter((c) => c !== node);
      return node;
    }
    append(...nodes) {
      for (const n of nodes) this.appendChild(n);
    }
    replaceChildren(...nodes) {
      this.children = [];
      this.childNodes = [];
      this.append(...nodes);
    }

    querySelectorAll(selector) {
      const out = [];
      const walk = (node) => {
        for (const c of node.children) {
          if (matchesSelector(c, selector)) out.push(c);
          walk(c);
        }
      };
      walk(this);
      return out;
    }
    querySelector(selector) {
      const walk = (node) => {
        for (const c of node.children) {
          if (matchesSelector(c, selector)) return c;
          const found = walk(c);
          if (found) return found;
        }
        return null;
      };
      return walk(this);
    }
    closest(selector) {
      let cur = this;
      while (cur) {
        if (matchesSelector(cur, selector)) return cur;
        cur = cur.parentNode;
      }
      return null;
    }

    addEventListener(type, fn) {
      if (!this._listeners.has(type)) this._listeners.set(type, []);
      this._listeners.get(type).push(fn);
    }
    removeEventListener(type, fn) {
      const arr = this._listeners.get(type);
      if (arr) this._listeners.set(type, arr.filter((f) => f !== fn));
    }

    getBoundingClientRect() {
      return { width: this.width || 712, height: this.height || 352, left: 0, top: 0 };
    }
    focus() { document.activeElement = this; }
    select() {}
    click() { dispatchMouseEvent(this, 'click', {}); }

    getContext(kind) {
      if (this.tagName === 'CANVAS' && kind === '2d') {
        return {
          imageSmoothingEnabled: true,
          imageSmoothingQuality: 'high',
          fillStyle: '',
          strokeStyle: '',
          lineWidth: 1,
          font: '',
          textAlign: '',
          textBaseline: '',
          createImageData(w, h) {
            return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) };
          },
          putImageData() {},
          fillRect() {},
          strokeRect() {},
          save() {},
          restore() {},
          drawImage() {},
          beginPath() {},
          moveTo() {},
          lineTo() {},
          stroke() {},
          fill() {},
          rect() {},
          roundRect() {},
          fillText() {},
          measureText(txt) { return { width: String(txt || '').length * 7 }; },
          setLineDash() {},
        };
      }
      return null;
    }
  }

  function parseAttributes(rawAttrs, el) {
    const attrRe = /([a-z0-9:-]+)(?:="([^"]*)"|='([^']*)')?/gi;
    let m;
    while ((m = attrRe.exec(rawAttrs)) !== null) {
      const k = m[1];
      if (!k) continue;
      const v = m[2] !== undefined ? m[2] : (m[3] !== undefined ? m[3] : '');
      el.setAttribute(k, decodeEntities(v));
    }
  }

  function parseHtmlFragment(frag) {
    const root = new MockElement('div');
    const stack = [root];
    const tokenRe = /<!--[\s\S]*?-->|<\/([a-z0-9-]+)\s*>|<([a-z0-9-]+)([^>]*?)(\/?)>/gi;
    let lastIdx = 0;
    let m;
    while ((m = tokenRe.exec(frag)) !== null) {
      if (m.index > lastIdx) {
        const text = decodeEntities(frag.slice(lastIdx, m.index));
        if (text) stack[stack.length - 1].appendChild(text);
      }
      lastIdx = tokenRe.lastIndex;
      if (m[0].startsWith('<!--')) continue;
      if (m[1]) {
        const closeTag = m[1].toUpperCase();
        for (let i = stack.length - 1; i >= 1; i--) {
          if (stack[i].tagName === closeTag) {
            stack.length = i;
            break;
          }
        }
      } else if (m[2]) {
        const tag = m[2].toLowerCase();
        const el = new MockElement(tag);
        parseAttributes(m[3] || '', el);
        stack[stack.length - 1].appendChild(el);
        const selfClose = Boolean(m[4]) || VOID_TAGS.has(tag);
        if (!selfClose) stack.push(el);
      }
    }
    if (lastIdx < frag.length) {
      const tail = decodeEntities(frag.slice(lastIdx));
      if (tail) stack[stack.length - 1].appendChild(tail);
    }
    return root.childNodes;
  }

  const documentElement = new MockElement('html');
  documentElement.lang = 'en';
  documentElement.dataset.theme = 'dark';

  const body = new MockElement('body');
  const bodyMatch = html.match(/<body[^>]*>([\s\S]*?)<\/body>/i);
  body.innerHTML = bodyMatch ? bodyMatch[1] : html;

  const docListeners = new Map();
  const winListeners = new Map();

  const document = {
    documentElement,
    body,
    title: 'FLAC Verifier',
    activeElement: body,
    getElementById(id) { return body.querySelector(`#${id}`); },
    querySelector(sel) { return body.querySelector(sel); },
    querySelectorAll(sel) { return body.querySelectorAll(sel); },
    createElement(tag) { return new MockElement(tag); },
    execCommand() { return true; },
    addEventListener(type, fn) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const arr = docListeners.get(type);
      if (arr) docListeners.set(type, arr.filter((f) => f !== fn));
    },
  };

  const selection = {
    ranges: [],
    get rangeCount() { return this.ranges.length; },
    addRange(r) { this.ranges.push(r); },
    removeAllRanges() { this.ranges.length = 0; },
  };

  function dispatchMouseEvent(target, type, init = {}) {
    const ev = {
      type,
      target,
      currentTarget: null,
      button: init.button ?? 0,
      shiftKey: Boolean(init.shiftKey),
      ctrlKey: Boolean(init.ctrlKey),
      metaKey: Boolean(init.metaKey),
      altKey: Boolean(init.altKey),
      clientX: init.clientX ?? 0,
      clientY: init.clientY ?? 0,
      defaultPrevented: false,
      _stopped: false,
      preventDefault() { this.defaultPrevented = true; },
      stopPropagation() { this._stopped = true; },
    };

    const chain = [];
    let cur = target;
    while (cur) {
      chain.push(cur);
      cur = cur.parentNode;
    }

    // Capture phase on window
    for (const fn of (winListeners.get(type) || [])) {
      if (fn._capture) fn(ev);
      if (ev._stopped) return ev;
    }

    // Bubble phase through DOM ancestors
    for (const node of chain) {
      ev.currentTarget = node;
      const inline = node[`on${type}`];
      if (typeof inline === 'function') inline(ev);
      if (ev._stopped) return ev;
      for (const fn of (node._listeners.get(type) || [])) {
        fn(ev);
        if (ev._stopped) return ev;
      }
    }

    // Document listeners
    ev.currentTarget = document;
    for (const fn of (docListeners.get(type) || [])) {
      fn(ev);
      if (ev._stopped) return ev;
    }

    return ev;
  }

  return {
    document,
    selection,
    winListeners,
    dispatchMouseEvent,
  };
}

test('R1 CSS: native app shell & row/list elements forbid accidental text selection; inputs/evidence remain selectable', () => {
  const css = readUiText('styles.css');
  const blocks = parseCssBlocks(css);

  const hasBothDeclarations = (selector, propValue) => blocks.some((b) => (
    b.selectors.includes(selector)
    && new RegExp(`(?:^|;)\\s*user-select\\s*:\\s*${propValue}\\b`, 'i').test(b.body)
    && new RegExp(`(?:^|;)\\s*-webkit-user-select\\s*:\\s*${propValue}\\b`, 'i').test(b.body)
  ));

  const htmlBodyBlocks = blocks.filter((b) => b.selectors.includes('html') && b.selectors.includes('body'));
  assert.ok(htmlBodyBlocks.length >= 1, 'Expected html, body rule block in ui_v3/styles.css');
  assert.equal(
    htmlBodyBlocks.some((b) => (
      /(?:^|;)\s*user-select\s*:\s*none\b/i.test(b.body)
      && /(?:^|;)\s*-webkit-user-select\s*:\s*none\b/i.test(b.body)
    )),
    true,
    'html, body must set both user-select: none and -webkit-user-select: none for native desktop chrome',
  );

  const noneSelectors = [
    '.track-table',
    '.track-row',
    '.track-row td',
    '.albums-grid',
    '.album-card',
    '.albums-list-table',
    '.album-list-row',
    '.album-list-row td',
    '.live-batch-box .recent-row',
    '.recent-list',
    '.recent-row',
    '.confirm-delete-pdf',
  ];
  for (const sel of noneSelectors) {
    assert.equal(
      hasBothDeclarations(sel, 'none'),
      true,
      `Expected ${sel} to declare both user-select: none and -webkit-user-select: none`,
    );
  }

  const textSelectors = [
    'input',
    'textarea',
    '.ev-item',
    '.modal-backdrop .cmd-box .folder-path-pill',
  ];
  for (const sel of textSelectors) {
    assert.equal(
      hasBothDeclarations(sel, 'text'),
      true,
      `Expected ${sel} to declare both user-select: text and -webkit-user-select: text`,
    );
  }

  // Sidebar / inspector chrome must NOT be overridden with user-select: text
  for (const chromeSel of ['.inspector .insp-title', '.inspector .verdict-word', '.inspector .kv-row span:last-child']) {
    assert.equal(
      hasBothDeclarations(chromeSel, 'text'),
      false,
      `Chrome selector ${chromeSel} must stay non-selectable like native desktop apps`,
    );
  }
});

test('R3 i18n dictionary parity, zero U+2014 in new UI/test files, Settings selector, and Spanish forensic helpers', () => {
  assert.deepEqual(SUPPORTED_LANGS, ['en', 'es']);
  assert.equal(DEFAULT_LANG, 'en');

  const enKeys = Object.keys(DICTIONARIES.en).sort();
  const esKeys = Object.keys(DICTIONARIES.es).sort();
  assert.deepEqual(esKeys, enKeys, 'Desktop ui_v3 EN and ES dictionaries must have 100% key parity');
  assert.ok(enKeys.length >= 250, 'Expected full Desktop ui_v3 EN/ES dictionary');

  for (const key of enKeys) {
    assert.equal(typeof DICTIONARIES.en[key], 'string');
    assert.equal(typeof DICTIONARIES.es[key], 'string');
    assert.ok(DICTIONARIES.en[key].trim().length > 0, `Empty EN key: ${key}`);
    assert.ok(DICTIONARIES.es[key].trim().length > 0, `Empty ES key: ${key}`);
  }

  // Zero literal U+2014 em dashes in new/rewritten UI files and this test file
  for (const f of ['i18n.js', 'index.html', 'spectrogram.js']) {
    assert.equal(readUiText(f).includes('\u2014'), false, `ui_v3/${f} must contain zero U+2014 em dashes`);
  }
  assert.equal(
    fs.readFileSync(path.join(__dirname, 'desktop_ui.test.js'), 'utf8').includes('\u2014'),
    false,
    'web/tests/desktop_ui.test.js must contain zero U+2014 em dashes',
  );
  const css = readUiText('styles.css');
  const cssR1Start = css.indexOf('SELECTION RULES');
  assert.notEqual(cssR1Start, -1);
  assert.equal(css.slice(cssR1Start).includes('\u2014'), false, 'ui_v3/styles.css R1/R3 additions must have zero U+2014');

  const appJs = readUiText('app.js');
  const r3Start = appJs.indexOf('I18N STATIC SYNC');
  assert.notEqual(r3Start, -1);
  assert.equal(appJs.slice(r3Start).includes('\u2014'), false, 'ui_v3/app.js R3 section must have zero U+2014');

  // Settings language selector contract in ui_v3/index.html
  const html = readUiText('index.html');
  const settingsStart = html.indexOf('id="settings-modal"');
  const specModalStart = html.indexOf('id="spec-modal"');
  assert.ok(settingsStart !== -1 && specModalStart > settingsStart);
  const settingsHtml = html.slice(settingsStart, specModalStart);
  assert.match(settingsHtml, /<select[^>]*id="sel-settings-language"[^>]*>/);
  assert.match(settingsHtml, /<option value="en">English \(EN\)<\/option>/);
  assert.match(settingsHtml, /<option value="es">Español \(ES\)<\/option>/);

  // Normalization & persistence helpers
  assert.equal(normalizeLang(undefined), 'en');
  assert.equal(normalizeLang('fr'), 'en');
  assert.equal(normalizeLang('ES'), 'es');
  assert.equal(normalizeLang('es-ES'), 'es');

  const store = createMemoryStorage();
  assert.equal(detectInitialLang({ search: '', storage: store }), 'en');
  assert.equal(persistLang('es', store), 'es');
  assert.equal(store.getItem(LANG_STORAGE_KEY), 'es');
  assert.equal(detectInitialLang({ search: '', storage: store }), 'es');
  assert.equal(detectInitialLang({ search: '?lang=en', settingsLanguage: 'es', storage: store }), 'en');
  assert.equal(detectInitialLang({ search: '', settingsLanguage: 'es', storage: createMemoryStorage() }), 'es');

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

  // Spanish audio forensic helpers preserving technical tokens
  assert.equal(translateVerdict('es', 'GENUINE LOSSLESS'), 'LOSSLESS GENUINO');
  assert.equal(translateVerdict('es', 'PROBABLE UPSCALE'), 'PROBABLE REESCALADO');
  assert.equal(translateVerdict('es', 'GENUINE LOSSLESS', true, true), 'Revisado');
  assert.equal(translateMd5Status('es', 'match'), 'Verificado (MD5 coincide)');
  assert.equal(translateMd5Status('en', 'not_supported'), 'Not supported by container');
  assert.equal(translateMd5Status('es', 'not_supported'), 'No soportado por el contenedor');
  assert.equal(
    translateCoreEvidence('es', '32-bit float PCM container: integer bit-depth padding check skipped'),
    'Contenedor PCM flotante de 32 bits: comprobación de relleno entero omitida',
  );
  assert.equal(
    translateCoreEvidence('es', 'Not supported by container (AIFF)'),
    'No soportado por el contenedor (AIFF)',
  );
  assert.equal(translateAxis('es', 'origin', 'PROBABLE UPSCALE'), 'Evidencia lossy o de reescalado detectada');
  assert.equal(translatePrimaryFinding('es', '20 kHz shelf'), 'Escalón en 20 kHz');
  assert.equal(
    translateCoherenceSummary('es', 'Lossy album quorum · 4 of 10 track(s) flagged'),
    'Quórum lossy del álbum · 4 de 10 pista(s) marcada(s)',
  );
  assert.equal(
    translateCoherenceSummary('es', 'CDDA sector-aligned (offline AccurateRip CRC computed)'),
    'CDDA alineado a sector (CRC AccurateRip offline calculado)',
  );
  assert.equal(
    translateCoherenceSummary('es', 'Mixed provenance'),
    'Procedencia mixta',
  );
  assert.equal(
    translateCoreEvidence('es', 'Spectral ceiling 21.7 kHz (98% of Nyquist)'),
    'Techo espectral 21.7 kHz (98% de Nyquist)',
  );
  assert.equal(
    translateCoreEvidence('es', 'STREAMINFO MD5 verified (match)'),
    'STREAMINFO MD5 verificado (coincide)',
  );
  assert.equal(
    translateSpecMarkerLabel('es', 'Source Nyquist cut-off 23.90 kHz'),
    'Corte Nyquist de origen 23.90 kHz',
  );
  assert.equal(
    translateSpecMarkerLabel('es', 'CD Nyquist (22.05 kHz)'),
    'Nyquist CD (22.05 kHz)',
  );

  const pqmfEs = translateCoreEvidence(
    'es',
    'Full-bandwidth lossy transcode signature: phase-locked lapped transform quantization lattice detected (PQMF-576, Z = 5.40 sigma)',
  );
  assert.match(pqmfEs, /PQMF-576/);
  assert.match(pqmfEs, /Z = 5\.40 sigma/);
  assert.match(pqmfEs, /rejilla de cuantización/i);

  const mdctEs = translateCoreEvidence(
    'es',
    'Full-bandwidth lossy transcode signature: phase-locked lapped transform quantization lattice detected (MDCT-1024, Z = 4.20 sigma)',
  );
  assert.match(mdctEs, /MDCT-1024/);

  const celtEs = translateCoreEvidence(
    'es',
    'Opus (libopus) fullband transcode signature: steep 20.00 kHz shelf (19.5 dB drop) corroborated by CELT/codec evidence',
  );
  assert.match(celtEs, /20\.00 kHz/);
  assert.match(celtEs, /CELT/);
  assert.match(celtEs, /Opus \(libopus\)/);

  const streamMd5 = t('es', 'insp.streamIntegrity');
  assert.match(streamMd5, /MD5/);
  assert.match(t('es', 'settings.updatesSub'), /SHA-256/);
  assert.match(
    translateCoreEvidence(
      'es',
      'Lossy codec MDCT spectral holes: zeroed-out high-frequency subbands in 65% of loud frames',
    ),
    /65%/,
  );

  // v4.3.0 UX: truncated FLAC Spanish regex, PROBABLY LOSSLESS Pass tooltip, missing-album keys
  const truncEs = translateCoreEvidence(
    'es',
    'Could not decode the audio: truncated FLAC stream: unexpected EOF; file ended before completing declared audio frames',
  );
  assert.match(truncEs, /flujo FLAC truncado/i);
  assert.match(truncEs, /unexpected EOF/);
  assert.match(truncEs, /tramas de audio declaradas/i);
  assert.match(t('en', 'verdictTip.PROBABLY LOSSLESS'), /^Pass \(not a warning\)/);
  assert.match(t('es', 'verdictTip.PROBABLY LOSSLESS'), /^Aprobado \(no es una alerta\)/);
  assert.equal(t('en', 'albums.badgeMissing'), 'Missing');
  assert.equal(t('es', 'albums.badgeMissing'), 'Desaparecido');
  assert.equal(t('en', 'subbar.pruneMissing', { n: 2 }), 'Prune missing albums (2)');
  assert.equal(t('es', 'subbar.pruneMissing', { n: 2 }), 'Limpiar faltantes (2)');
});

test('R1 Shift+Click range selection & R3 live EN -> ES -> EN re-render in Desktop ui_v3 DOM harness', async () => {
  const html = readUiText('index.html');
  const { document, selection, winListeners, dispatchMouseEvent } = createDesktopDom(html);
  const storage = createMemoryStorage();

  const savedPrefs = [];
  let getSpectrogramCalls = 0;

  const albumsFixture = [
    { id: 1, title: 'Album Alpha', artist: 'Artist One', bit_depth: 16, sample_rate: 44100, year: '2020', track_count: 2, flagged_count: 0, suspicious_count: 0, indeterminate_count: 0, reviewed_count: 0 },
    { id: 2, title: 'Album Beta', artist: 'Artist Two', bit_depth: 24, sample_rate: 96000, year: '2021', track_count: 2, flagged_count: 1, suspicious_count: 0, indeterminate_count: 0, reviewed_count: 0 },
    { id: 3, title: 'Album Gamma', artist: 'Artist Three', bit_depth: 16, sample_rate: 44100, year: '2022', track_count: 2, flagged_count: 0, suspicious_count: 0, indeterminate_count: 0, reviewed_count: 0 },
  ];

  const tracksFixture = [
    {
      id: 101, album_id: 2, track_number: '01', title: 'Lossless Reference', artist: 'Artist Two', album_title: 'Album Beta',
      verdict: 'GENUINE LOSSLESS', verdict_class: 'ok', score: 98, bit_depth: 24, sample_rate: 96000, dr: 12,
      ceiling_hz: 44100, primary_finding: 'Clean', md5_status: 'match', file_path: 'C:\\Music\\01.flac',
      evidence: [], album_coherence: 'All tracks verified lossless', engine_version: '18.0', reviewed: false,
    },
    {
      id: 102, album_id: 2, track_number: '02', title: 'MP3 320 Transcode', artist: 'Artist Two', album_title: 'Album Beta',
      verdict: 'PROBABLE UPSCALE', verdict_class: 'bad', score: 14, bit_depth: 16, sample_rate: 44100, dr: 8,
      ceiling_hz: 20000, primary_finding: '20 kHz shelf', md5_status: 'match', file_path: 'C:\\Music\\02.flac',
      evidence: [{ level: 'bad', text: 'Full-bandwidth lossy transcode signature: phase-locked lapped transform quantization lattice detected (PQMF-576, Z = 5.40 sigma)' }],
      album_coherence: 'Lossy album quorum · 1 of 3 track(s) flagged', engine_version: '18.0', reviewed: false,
    },
    {
      id: 103, album_id: 2, track_number: '03', title: 'Opus Shelf', artist: 'Artist Two', album_title: 'Album Beta',
      verdict: 'SUSPICIOUS', verdict_class: 'warn', score: 52, bit_depth: 16, sample_rate: 44100, dr: 9,
      ceiling_hz: 20000, primary_finding: 'Cut-off 20.0 kHz', md5_status: 'match', file_path: 'C:\\Music\\03.flac',
      evidence: [], album_coherence: '', engine_version: '18.0', reviewed: false,
    },
  ];

  const prevGlobals = {
    document: globalThis.document,
    window: globalThis.window,
    localStorage: globalThis.localStorage,
    location: globalThis.location,
    requestAnimationFrame: globalThis.requestAnimationFrame,
  };

  const mockWindow = {
    location: { search: '' },
    devicePixelRatio: 1,
    getSelection: () => selection,
    addEventListener(type, fn, capture) {
      if (!winListeners.has(type)) winListeners.set(type, []);
      fn._capture = Boolean(capture);
      winListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const arr = winListeners.get(type);
      if (arr) winListeners.set(type, arr.filter((f) => f !== fn));
    },
    pywebview: {
      api: {
        async bootstrap() {
          return {
            ok: true,
            app_version: '4.3.0',
            engine_version: '18.0',
            portable: false,
            cpu_count: 8,
            theme: 'dark',
            settings: {
              theme: 'dark',
              language: 'en',
              startup_view: 'albums',
              workers: 0,
              pdf_dest_mode: 'album',
              custom_pdf_dir: '',
              quick_drop_pdf: false,
              offline_mode: false,
              albums_view: 'grid',
              albums_sort: 'artist',
              albums_sort_desc: false,
              library_pdf: false,
              library_no_cache: false,
              report_include_drive_path: false,
              report_include_folder_names: true,
            },
            counts: { albums: 3, tracks: 3, genuine: 1, suspicious: 1, flagged: 1, needs_review: 2, reviewed: 0, corrupt_md5: 0, lossy: 1, hires_upscaled: 0, fake_24bit: 0, ai_neural: 0 },
            roots: [],
            outdated: { total_outdated: 0, flagged_outdated: 0, versions: [] },
            library_status: { state: 'idle', paused: false, queued_albums: 0, total_albums: 0, done_albums: 0, tracks_done: 0, tracks_total: 0, progress_pct: 0, current_album: '', current_album_path: '', current_track_file: '', current_track_index: 0, current_track_total: 0, active_workers: 0, up_next: [] },
            recent_quick_drops: [],
            update_info: null,
          };
        },
        async save_preferences(prefs) {
          savedPrefs.push(prefs);
          return { ok: true };
        },
        async get_albums() {
          return { ok: true, albums: albumsFixture, counts: { albums: 3, tracks: 3, genuine: 1, suspicious: 1, flagged: 1, needs_review: 2, reviewed: 0, corrupt_md5: 0, lossy: 1, hires_upscaled: 0, fake_24bit: 0, ai_neural: 0 } };
        },
        async get_tracks() {
          return { ok: true, tracks: tracksFixture, pill_counts: { all: 3, ok: 1, warn: 1, bad: 1 } };
        },
        async get_track_detail(id) {
          const track = tracksFixture.find((tr) => tr.id === Number(id));
          return track ? { ok: true, track } : { ok: false };
        },
        async get_spectrogram() {
          getSpectrogramCalls += 1;
          return {
            ok: true,
            width: 4,
            height: 2,
            sample_rate: 44100,
            nyquist_hz: 22050,
            duration_s: 12,
            min_db: -130,
            max_db: 0,
            grid_b64: Buffer.from([10, 20, 30, 40, 50, 60, 70, 80]).toString('base64'),
            markers: [],
          };
        },
        async get_roots() {
          return { ok: true, roots: [] };
        },
        async check_updates() {
          return { ok: true, available: false };
        },
        async prefetch_spectrogram() {},
      },
    },
  };

  globalThis.document = document;
  globalThis.window = mockWindow;
  globalThis.localStorage = storage;
  globalThis.location = mockWindow.location;
  globalThis.requestAnimationFrame = (cb) => {
    const id = setTimeout(cb, 0);
    id.unref?.();
    return id;
  };

  try {
    const appUrl = new URL('../../crates/flac-verifier-desktop/ui_v3/app.js', import.meta.url);
    const app = await import(`${appUrl.href}?t=${Date.now()}`);
    await new Promise((r) => setTimeout(r, 30));

    const {
      state,
      applyLanguage,
      renderAlbumsGrid,
      renderAlbumsList,
      renderVirtualizedTrackTable,
      renderInspector,
      openSettings,
    } = app;

    // 1) R1: Track table Shift+Click suppresses native selection and updates range
    state.view = 'tracks';
    state.tracks = tracksFixture.slice();
    state.selectedTrackIds = new Set([101]);
    state.lastClickedTrackId = 101;
    renderVirtualizedTrackTable(state.tracks, true);

    const row3Td = document.querySelector('tr.track-row[data-track-id="103"] td');
    assert.ok(row3Td, 'Expected track row 103 td');
    selection.addRange({ id: 'stray-range' });
    const trackMouseDown = dispatchMouseEvent(row3Td, 'mousedown', { button: 0, shiftKey: true });
    assert.equal(trackMouseDown.defaultPrevented, true, 'Track Shift+mousedown must call preventDefault()');
    dispatchMouseEvent(row3Td, 'click', { button: 0, shiftKey: true });
    assert.deepEqual([...state.selectedTrackIds].sort((a, b) => a - b), [101, 102, 103]);
    assert.equal(selection.rangeCount, 0, 'Track Shift+click must leave 0 active selection ranges');

    // 2) R1: Albums Grid Shift+Click suppresses native selection and updates range
    state.albums = albumsFixture.slice();
    state.albumSelectMode = true;
    state.selectedAlbumIds = new Set([1]);
    state.lastSelectedAlbumIdx = 0;
    renderAlbumsGrid();

    const gridCardTitle = document.querySelector('.album-card[data-open-album="3"] .album-title');
    assert.ok(gridCardTitle, 'Expected album card 3 title');
    selection.addRange({ id: 'grid-range' });
    const gridMouseDown = dispatchMouseEvent(gridCardTitle, 'mousedown', { button: 0, shiftKey: true });
    assert.equal(gridMouseDown.defaultPrevented, true, 'Album grid Shift+mousedown must call preventDefault()');
    dispatchMouseEvent(gridCardTitle, 'click', { button: 0, shiftKey: true });
    assert.deepEqual([...state.selectedAlbumIds].sort((a, b) => a - b), [1, 2, 3]);
    assert.equal(selection.rangeCount, 0, 'Album grid Shift+click must leave 0 active selection ranges');

    // 3) R1: Albums List Shift+Click suppresses native selection and updates range
    state.selectedAlbumIds = new Set([1]);
    state.lastSelectedAlbumIdx = 0;
    renderAlbumsList();

    const listRowTitle = document.querySelector('tr.album-list-row[data-open-album="3"] .track-name');
    assert.ok(listRowTitle, 'Expected album list row 3 title');
    selection.addRange({ id: 'list-range' });
    const listMouseDown = dispatchMouseEvent(listRowTitle, 'mousedown', { button: 0, shiftKey: true });
    assert.equal(listMouseDown.defaultPrevented, true, 'Album list Shift+mousedown must call preventDefault()');
    dispatchMouseEvent(listRowTitle, 'click', { button: 0, shiftKey: true });
    assert.deepEqual([...state.selectedAlbumIds].sort((a, b) => a - b), [1, 2, 3]);
    assert.equal(selection.rangeCount, 0, 'Album list Shift+click must leave 0 active selection ranges');

    // 4) R1: Inputs, textareas, modals, and copyable inspector fields retain normal selection
    state.view = 'tracks';
    state.tracks = tracksFixture.slice();
    state.selectedTrack = tracksFixture[1];
    state.specCache.set(tracksFixture[1].file_path, {
      ok: true,
      width: 4,
      height: 2,
      sample_rate: 44100,
      nyquist_hz: 22050,
      duration_s: 12,
      min_db: -130,
      max_db: 0,
      grid_b64: Buffer.from([10, 20, 30, 40, 50, 60, 70, 80]).toString('base64'),
      markers: [],
    });
    renderVirtualizedTrackTable(state.tracks, true);
    renderInspector(state.selectedTrack);

    const ta = document.createElement('textarea');
    ta.textContent = 'Copyable notes';
    document.getElementById('viewport').appendChild(ta);

    const selectableTargets = [
      document.getElementById('search-input'),
      ta,
      document.querySelector('#remove-album-modal .confirm-copy'),
      document.querySelector('#inspector .ev-item'),
      document.querySelector('#inspector .insp-title'),
    ];
    for (const target of selectableTargets) {
      assert.ok(target, 'Expected selectable target element');
      selection.ranges = [{ id: 'user-text-selection' }];
      const md = dispatchMouseEvent(target, 'mousedown', { button: 0, shiftKey: true });
      assert.equal(md.defaultPrevented, false, `mousedown must NOT preventDefault on ${target.tagName}.${target.className}`);
      assert.equal(selection.rangeCount, 1, `Text selection must remain intact on ${target.tagName}.${target.className}`);
    }

    // 5) R3: Live EN -> ES -> EN switch preserving active scan, Quick Drop, selection & specCache
    state.libraryStatus = {
      state: 'scanning',
      paused: false,
      queued_albums: 2,
      total_albums: 4,
      done_albums: 1,
      tracks_done: 5,
      tracks_total: 20,
      progress_pct: 25,
      current_album: 'Album Beta',
      current_album_path: 'C:\\Music\\Album Beta',
      current_track_file: '02.flac',
      current_track_index: 2,
      current_track_total: 3,
      active_workers: 4,
      up_next: [],
    };
    state.dropRunning = true;
    state.dropResults = [tracksFixture[1]];
    state.selectedTrackIds = new Set([101, 102]);

    openSettings();
    assert.equal(document.getElementById('settings-modal').classList.contains('open'), true);
    assert.equal(document.documentElement.lang, 'en');

    const specCallsBefore = getSpectrogramCalls;
    const langSel = document.getElementById('sel-settings-language');
    assert.ok(langSel, 'Expected #sel-settings-language');
    langSel.value = 'es';
    langSel.onchange({ target: langSel });

    assert.equal(state.lang, 'es');
    assert.equal(document.documentElement.lang, 'es');
    assert.equal(storage.getItem(LANG_STORAGE_KEY), 'es');
    assert.deepEqual(savedPrefs[savedPrefs.length - 1], { language: 'es' });

    assert.equal(document.getElementById('view-title').textContent, 'Todas las pistas');
    assert.equal(document.getElementById('idx-album').textContent, 'Album Beta');
    assert.equal(document.getElementById('idx-track').textContent, 'Pista 2/3 · 02.flac');
    assert.equal(document.getElementById('idx-btn').textContent, 'Pausar');
    assert.equal(document.getElementById('idx-cancel').textContent, 'Detener');
    assert.match(document.getElementById('viewport').textContent, /Pista \/ Álbum/);
    assert.match(document.getElementById('viewport').textContent, /Reescalado/);
    assert.match(document.getElementById('viewport').textContent, /Genuino/);

    const inspEs = document.getElementById('inspector').textContent;
    assert.match(inspEs, /Análisis de origen/);
    assert.match(inspEs, /Integridad del flujo \(MD5\)/);
    assert.match(inspEs, /Evidencia forense/);
    assert.match(inspEs, /Telemetría/);
    assert.match(inspEs, /PQMF-576/);
    assert.match(inspEs, /rejilla de cuantización/i);

    const settingsModalEs = document.getElementById('settings-modal').textContent;
    assert.match(settingsModalEs, /Ajustes y actualizaciones/);
    assert.match(settingsModalEs, /Idioma/);
    assert.equal(document.getElementById('settings-modal').classList.contains('open'), true);

    assert.equal(getSpectrogramCalls, specCallsBefore, 'Switching to ES must reuse specCache without re-decoding');
    assert.equal(state.libraryStatus.state, 'scanning');
    assert.equal(state.dropRunning, true);
    assert.equal(state.dropResults.length, 1);
    assert.equal(state.albums.length, 3);
    assert.equal(state.tracks.length, 3);
    assert.deepEqual([...state.selectedTrackIds].sort((a, b) => a - b), [101, 102]);
    assert.equal(state.selectedTrack.id, 102);

    // Switch back to EN
    applyLanguage('en');
    assert.equal(state.lang, 'en');
    assert.equal(document.documentElement.lang, 'en');
    assert.equal(storage.getItem(LANG_STORAGE_KEY), 'en');
    assert.deepEqual(savedPrefs[savedPrefs.length - 1], { language: 'en' });
    assert.equal(document.getElementById('view-title').textContent, 'All Tracks');
    assert.equal(document.getElementById('idx-album').textContent, 'Album Beta');
    assert.equal(document.getElementById('idx-track').textContent, 'Track 2/3 · 02.flac');
    assert.equal(document.getElementById('idx-btn').textContent, 'Pause');
    assert.equal(document.getElementById('idx-cancel').textContent, 'Stop');
    assert.match(document.getElementById('viewport').textContent, /Track \/ Album/);
    assert.match(document.getElementById('inspector').textContent, /Forensic Evidence/);
    assert.match(document.getElementById('settings-modal').textContent, /Settings & Updates/);
    assert.equal(getSpectrogramCalls, specCallsBefore, 'Switching back to EN must reuse specCache');

    // State still intact
    assert.equal(state.libraryStatus.state, 'scanning');
    assert.equal(state.dropRunning, true);
    assert.equal(state.dropResults.length, 1);
    assert.deepEqual([...state.selectedTrackIds].sort((a, b) => a - b), [101, 102]);
    assert.equal(state.selectedTrack.id, 102);
  } finally {
    await new Promise((r) => setTimeout(r, 220));
    globalThis.document = prevGlobals.document;
    globalThis.window = prevGlobals.window;
    globalThis.localStorage = prevGlobals.localStorage;
    globalThis.location = prevGlobals.location;
    globalThis.requestAnimationFrame = prevGlobals.requestAnimationFrame;
  }
});

test('Desktop v4.3.0 UX: missing albums badge, up_to_date reconciliation, prune_missing_albums, Prob. Lossless pass hint & truncated FLAC note', async () => {
  const html = readUiText('index.html');
  const { document, selection, winListeners } = createDesktopDom(html);
  const storage = createMemoryStorage();

  let overviewCalls = 0;
  let pruneCalls = [];
  let currentAlbums = [
    { id: 1, title: 'Album Present', artist: 'Artist One', bit_depth: 16, sample_rate: 44100, year: '2020', track_count: 2, flagged_count: 0, suspicious_count: 0, indeterminate_count: 0, reviewed_count: 0, is_missing: false, missing_since: null },
    { id: 2, title: 'Album Missing', artist: 'Artist Two', bit_depth: 24, sample_rate: 96000, year: '2021', track_count: 2, flagged_count: 0, suspicious_count: 0, indeterminate_count: 0, reviewed_count: 0, is_missing: true, missing_since: '2026-12-18T00:00:00Z' },
  ];
  let currentCounts = {
    albums: 2, missing_albums: 1, tracks: 4, genuine: 4, suspicious: 0, flagged: 0,
    needs_review: 0, reviewed: 0, corrupt_md5: 0, lossy: 0, hires_upscaled: 0, fake_24bit: 0, ai_neural: 0,
  };

  const prevGlobals = {
    document: globalThis.document,
    window: globalThis.window,
    localStorage: globalThis.localStorage,
    location: globalThis.location,
    requestAnimationFrame: globalThis.requestAnimationFrame,
  };

  const mockWindow = {
    location: { search: '' },
    devicePixelRatio: 1,
    getSelection: () => selection,
    addEventListener(type, fn, capture) {
      if (!winListeners.has(type)) winListeners.set(type, []);
      fn._capture = Boolean(capture);
      winListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const arr = winListeners.get(type);
      if (arr) winListeners.set(type, arr.filter((f) => f !== fn));
    },
    pywebview: {
      api: {
        async bootstrap() {
          return {
            ok: true, app_version: '4.3.0', engine_version: '18.0', portable: false, cpu_count: 8, theme: 'dark',
            settings: { theme: 'dark', language: 'en', startup_view: 'albums', workers: 0, pdf_dest_mode: 'album', custom_pdf_dir: '', quick_drop_pdf: false, offline_mode: false, albums_view: 'grid', albums_sort: 'artist', albums_sort_desc: false, library_pdf: false, library_no_cache: false, report_include_drive_path: false, report_include_folder_names: true },
            counts: currentCounts,
            roots: [],
            outdated: { total_outdated: 0, flagged_outdated: 0, versions: [] },
            library_status: { state: 'idle', paused: false, queued_albums: 0, total_albums: 0, done_albums: 0, tracks_done: 0, tracks_total: 0, progress_pct: 0, current_album: '', current_album_path: '', current_track_file: '', current_track_index: 0, current_track_total: 0, active_workers: 0, up_next: [] },
            recent_quick_drops: [],
            update_info: null,
          };
        },
        async get_overview() {
          overviewCalls += 1;
          return {
            ok: true,
            counts: currentCounts,
            roots: [],
            outdated: { total_outdated: 0, flagged_outdated: 0, versions: [] },
            library_status: { state: 'idle', paused: false, queued_albums: 0, total_albums: 0, done_albums: 0, tracks_done: 0, tracks_total: 0, progress_pct: 0, current_album: '', current_album_path: '', current_track_file: '', current_track_index: 0, current_track_total: 0, active_workers: 0, up_next: [] },
          };
        },
        async get_albums() {
          return { ok: true, albums: currentAlbums, pill_counts: { all: currentAlbums.length, ok: currentAlbums.length, warn: 0, bad: 0 } };
        },
        async prune_missing_albums(rootId = null) {
          pruneCalls.push(rootId);
          const removedIds = currentAlbums.filter((a) => a.is_missing).map((a) => a.id);
          currentAlbums = currentAlbums.filter((a) => !a.is_missing);
          currentCounts = { ...currentCounts, albums: currentAlbums.length, missing_albums: 0 };
          return {
            ok: true,
            removed_count: removedIds.length,
            removed_ids: removedIds,
            roots: [],
            counts: currentCounts,
            outdated: { total_outdated: 0, flagged_outdated: 0, versions: [] },
          };
        },
        async save_preferences() { return { ok: true }; },
        async check_updates() { return { ok: true, available: false }; },
        async prefetch_spectrogram() {},
      },
    },
  };

  globalThis.document = document;
  globalThis.window = mockWindow;
  globalThis.localStorage = storage;
  globalThis.location = mockWindow.location;
  globalThis.requestAnimationFrame = (cb) => {
    const id = setTimeout(cb, 0);
    id.unref?.();
    return id;
  };

  try {
    const appUrl = new URL('../../crates/flac-verifier-desktop/ui_v3/app.js', import.meta.url);
    const app = await import(`${appUrl.href}?t=${Date.now()}_v430ux`);
    await new Promise((r) => setTimeout(r, 35));

    const { state, applyLanguage, renderAlbumsGrid, renderAlbumsList, renderVirtualizedTrackTable, renderInspector, onBackendEvent, pruneMissingAlbums } = app;

    // 1) Missing album badge & dimmed class in Grid + List, plus visible Prune missing button
    const pruneBtn = document.getElementById('btn-prune-missing');
    assert.ok(pruneBtn, 'Expected #btn-prune-missing button');
    assert.equal(pruneBtn.hidden, false);
    assert.equal(pruneBtn.textContent, 'Prune missing albums (1)');

    state.albums = currentAlbums.slice();
    renderAlbumsGrid();
    const missingCard = document.querySelector('.album-card[data-open-album="2"]');
    assert.ok(missingCard && missingCard.classList.contains('album-missing'));
    assert.equal(missingCard.querySelector('.album-missing-badge')?.textContent, 'Missing');

    renderAlbumsList();
    const missingRow = document.querySelector('tr.album-list-row[data-open-album="2"]');
    assert.ok(missingRow && missingRow.classList.contains('album-missing'));
    assert.equal(missingRow.querySelector('.missing-chip')?.textContent, 'Missing');

    // 2) up_to_date event with missing_marked > 0 triggers library refresh & toast
    const ovBefore = overviewCalls;
    await onBackendEvent({ lane: 'library', event: 'up_to_date', root_id: 1, discovered: 1, skipped: 1, missing_marked: 1, restored: 0 });
    await new Promise((r) => setTimeout(r, 35));
    assert.ok(overviewCalls > ovBefore, 'up_to_date with missing_marked > 0 must schedule library refresh');
    assert.match(document.getElementById('toast').textContent, /1 album marked as missing/);

    // 3) Prune missing albums calls IPC, hides button, and refreshes view
    await pruneMissingAlbums();
    assert.deepEqual(pruneCalls, [null]);
    assert.equal(pruneBtn.hidden, true);
    assert.equal(state.albums.length, 1);
    assert.match(document.getElementById('toast').textContent, /Pruned 1 missing album/);

    // 4) Prob. Lossless tooltip + Pass hint + Forensic Evidence micro-help + Truncated FLAC note (EN & ES)
    const probTrack = {
      id: 501, album_id: 1, track_number: '01', title: 'Warm Acoustic', artist: 'Artist One', album_title: 'Album Present',
      verdict: 'PROBABLY LOSSLESS', verdict_class: 'ok', score: 78, bit_depth: 16, sample_rate: 44100, dr: 12,
      ceiling_hz: 17500, primary_finding: 'Acoustic / archival', md5_status: 'match', file_path: 'C:\\Music\\01.flac',
      evidence: [], album_coherence: 'Album verified', engine_version: '18.0', reviewed: false,
    };
    const truncTrack = {
      id: 502, album_id: 1, track_number: '02', title: 'Truncated Track', artist: 'Artist One', album_title: 'Album Present',
      verdict: 'ERROR', verdict_class: 'bad', score: null, bit_depth: 16, sample_rate: 44100, dr: null,
      ceiling_hz: null, primary_finding: 'Decode error', md5_status: '', file_path: 'C:\\Music\\02.flac',
      evidence: [{ level: 'bad', text: 'Could not decode the audio: truncated FLAC stream: unexpected EOF; file ended before completing declared audio frames' }],
      album_coherence: '', engine_version: '18.0', reviewed: false,
    };

    state.view = 'tracks';
    state.tracks = [probTrack, truncTrack];
    renderVirtualizedTrackTable(state.tracks, true);
    const probChip = document.querySelector('tr.track-row[data-track-id="501"] .chip');
    assert.match(probChip.getAttribute('title') || '', /Pass \(not a warning\)/);

    renderInspector(probTrack, { skipSpectrogram: true });
    assert.match(document.getElementById('inspector').textContent, /Pass \(not a warning\)/);
    assert.match(document.getElementById('inspector').textContent, /Combines STREAMINFO MD5 integrity/);

    renderInspector(truncTrack, { skipSpectrogram: true });
    assert.match(document.getElementById('inspector').textContent, /flac -t/);

    applyLanguage('es', { persist: false });
    renderInspector(truncTrack, { skipSpectrogram: true });
    const inspEs = document.getElementById('inspector').textContent;
    assert.match(inspEs, /flujo FLAC truncado/i);
    assert.match(inspEs, /foobar2000/);
    assert.match(inspEs, /Combina integridad STREAMINFO MD5/);
  } finally {
    await new Promise((r) => setTimeout(r, 120));
    globalThis.document = prevGlobals.document;
    globalThis.window = prevGlobals.window;
    globalThis.localStorage = prevGlobals.localStorage;
    globalThis.location = prevGlobals.location;
    globalThis.requestAnimationFrame = prevGlobals.requestAnimationFrame;
  }
});

test('Desktop v4.3.1 UX: scrollbar ergonomics CSS, album issue percentage formatting/sort, scroll preservation & last-opened highlight', async () => {
  // 1) CSS scrollbar visibility & ergonomics contract
  const css = readUiText('styles.css');
  for (const token of ['--scrollbar-track', '--scrollbar-thumb', '--scrollbar-thumb-hover', '--scrollbar-thumb-active']) {
    const matches = css.match(new RegExp(`${token}\\s*:`, 'g')) || [];
    assert.ok(matches.length >= 2, `Expected ${token} in both dark and light themes`);
  }
  assert.match(css, /::-webkit-scrollbar\s*\{[^}]*width:\s*11px/);
  assert.match(css, /#viewport::-webkit-scrollbar\s*\{[^}]*width:\s*12px/);
  assert.match(css, /::-webkit-scrollbar-thumb\s*\{[^}]*min-height:\s*44px/);
  assert.match(css, /::-webkit-scrollbar-thumb\s*\{[^}]*min-width:\s*44px/);
  assert.equal(/scrollbar-width\s*:\s*thin/i.test(css), false, 'Must not set scrollbar-width: thin');
  assert.match(css, /\.viewport\s*\{[^}]*overflow-x:\s*hidden/);
  assert.match(css, /\.album-card\.is-last-opened\b/);
  assert.match(css, /\.album-list-row\.is-last-opened\b/);

  // 2) EN/ES i18n keys for v4.3.1
  assert.equal(t('en', 'subbar.sortIssuePct'), 'Issue %');
  assert.equal(t('es', 'subbar.sortIssuePct'), '% de problemas');
  assert.equal(t('en', 'albums.colIssuePct'), 'Issue %');
  assert.equal(t('es', 'albums.colIssuePct'), '% Problemas');
  assert.equal(
    t('en', 'albums.issueSummaryTitle', { issues: 5, tracks: 12, pct: '42%' }),
    '5 of 12 tracks with issues (42%)',
  );
  assert.equal(
    t('es', 'albums.issueSummaryTitle', { issues: 5, tracks: 12, pct: '42%' }),
    '5 de 12 pistas con problemas (42%)',
  );

  // 3) DOM harness verification of formatting, sorting, scroll preservation & last-opened highlight
  const html = readUiText('index.html');
  const { document, selection, winListeners, dispatchMouseEvent } = createDesktopDom(html);
  const storage = createMemoryStorage();

  const sortCalls = [];
  const savedPrefs = [];
  let albumDetailMissing = false;

  const albumsFixture = [
    { id: 1, title: 'Clean Album', artist: 'Artist One', bit_depth: 16, sample_rate: 44100, year: '2020', track_count: 10, flagged_count: 0, suspicious_count: 0, issue_count: 0, issue_pct: 0.0, indeterminate_count: 0, reviewed_count: 0 },
    { id: 2, title: 'Flagged Album', artist: 'Artist Two', bit_depth: 24, sample_rate: 96000, year: '2021', track_count: 12, flagged_count: 3, suspicious_count: 2, issue_count: 5, issue_pct: 41.6667, indeterminate_count: 0, reviewed_count: 0 },
    { id: 3, title: 'Giant Boxset', artist: 'Artist Three', bit_depth: 16, sample_rate: 44100, year: '2022', track_count: 250, flagged_count: 0, suspicious_count: 1, issue_count: 1, issue_pct: 0.4, indeterminate_count: 0, reviewed_count: 0 },
  ];

  const prevGlobals = {
    document: globalThis.document,
    window: globalThis.window,
    localStorage: globalThis.localStorage,
    location: globalThis.location,
    requestAnimationFrame: globalThis.requestAnimationFrame,
  };

  const mockWindow = {
    location: { search: '' },
    devicePixelRatio: 1,
    getSelection: () => selection,
    addEventListener(type, fn, capture) {
      if (!winListeners.has(type)) winListeners.set(type, []);
      fn._capture = Boolean(capture);
      winListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const arr = winListeners.get(type);
      if (arr) winListeners.set(type, arr.filter((f) => f !== fn));
    },
    pywebview: {
      api: {
        async bootstrap() {
          return {
            ok: true, app_version: '4.3.1', engine_version: '18.0', portable: false, cpu_count: 8, theme: 'dark',
            settings: { theme: 'dark', language: 'en', startup_view: 'albums', workers: 0, pdf_dest_mode: 'album', custom_pdf_dir: '', quick_drop_pdf: false, offline_mode: false, albums_view: 'grid', albums_sort: 'artist', albums_sort_desc: false, library_pdf: false, library_no_cache: false, report_include_drive_path: false, report_include_folder_names: true },
            counts: { albums: 3, missing_albums: 0, tracks: 272, genuine: 266, suspicious: 3, flagged: 3, needs_review: 6, reviewed: 0, corrupt_md5: 0, lossy: 3, hires_upscaled: 0, fake_24bit: 0, ai_neural: 0 },
            roots: [{ id: 7, label: 'NAS', path: 'Z:\\Music', online: true, album_count: 3 }],
            outdated: { total_outdated: 0, flagged_outdated: 0, versions: [] },
            library_status: { state: 'idle', paused: false, queued_albums: 0, total_albums: 0, done_albums: 0, tracks_done: 0, tracks_total: 0, progress_pct: 0, current_album: '', current_album_path: '', current_track_file: '', current_track_index: 0, current_track_total: 0, active_workers: 0, up_next: [] },
            recent_quick_drops: [],
            update_info: null,
          };
        },
        async save_preferences(p) {
          savedPrefs.push(p);
          return { ok: true };
        },
        async get_albums(rootId, pill, search, sortBy, sortDesc) {
          sortCalls.push({ rootId, pill, search, sortBy, sortDesc });
          return {
            ok: true,
            albums: albumsFixture.slice(),
            pill_counts: { all: 3, ok: 1, warn: 1, bad: 1 },
          };
        },
        async get_album_detail(albumId) {
          if (albumDetailMissing) return { ok: false, error: 'not found' };
          const album = albumsFixture.find((a) => a.id === Number(albumId));
          return {
            ok: Boolean(album),
            album,
            tracks: [],
            pill_counts: { all: 0, ok: 0, warn: 0, bad: 0 },
          };
        },
        async get_tracks() {
          return { ok: true, tracks: [], pill_counts: { all: 0, ok: 0, warn: 0, bad: 0 } };
        },
        async check_updates() { return { ok: true, available: false }; },
        async prefetch_spectrogram() {},
      },
    },
  };

  globalThis.document = document;
  globalThis.window = mockWindow;
  globalThis.localStorage = storage;
  globalThis.location = mockWindow.location;
  globalThis.requestAnimationFrame = (cb) => {
    const id = setTimeout(cb, 0);
    id.unref?.();
    return id;
  };

  try {
    const appUrl = new URL('../../crates/flac-verifier-desktop/ui_v3/app.js', import.meta.url);
    const app = await import(`${appUrl.href}?t=${Date.now()}_v431ux`);
    await new Promise((r) => setTimeout(r, 35));

    const {
      state,
      formatAlbumIssuePct,
      renderAlbumsGrid,
      renderAlbumsList,
      openAlbumById,
      navGoBack,
      setAlbumsSort,
      navigateView,
      enterAlbumSelectMode,
      refreshCurrentView,
      getTrackContainerLabel,
    } = app;

    // 3a) Percentage formatting helper edge cases
    assert.equal(formatAlbumIssuePct(0, 12), '');
    assert.equal(formatAlbumIssuePct(0, 0), '');
    assert.equal(formatAlbumIssuePct(1, 250, 0.4), '<1%');
    assert.equal(formatAlbumIssuePct(1, 250), '<1%');
    assert.equal(formatAlbumIssuePct(1, 200), '1%');
    assert.equal(formatAlbumIssuePct(5, 12, 41.6667), '42%');
    assert.equal(formatAlbumIssuePct(2, 12), '17%');
    assert.equal(formatAlbumIssuePct(12, 12, 100), '100%');

    // 3b) #sel-albums-sort includes issue_pct and defaults to descending
    const sortSel = document.getElementById('sel-albums-sort');
    assert.ok(sortSel.options.some((o) => o.value === 'issue_pct'), '#sel-albums-sort must include issue_pct');
    await setAlbumsSort('issue_pct');
    assert.equal(state.albumsSort, 'issue_pct');
    assert.equal(state.albumsSortDesc, true);
    assert.equal(sortSel.value, 'issue_pct');
    assert.deepEqual(savedPrefs[savedPrefs.length - 1], { albums_sort: 'issue_pct', albums_sort_desc: true });

    // Flipping direction via setAlbumsSort('issue_pct') switches to ascending
    await setAlbumsSort('issue_pct');
    assert.equal(state.albumsSortDesc, false);

    // 3c) Grid & List badges show percentage when issue_count > 0, and stay clean when 0
    state.albums = albumsFixture.slice();
    renderAlbumsGrid();
    const cleanBadge = document.querySelector('.album-card[data-open-album="1"] .album-badge');
    assert.equal(cleanBadge.textContent, 'Genuine');
    const flaggedBadge = document.querySelector('.album-card[data-open-album="2"] .album-badge');
    assert.equal(flaggedBadge.textContent, '3 Flagged · 42%');
    assert.equal(flaggedBadge.getAttribute('title'), '5 of 12 tracks with issues (42%)');
    const subOneBadge = document.querySelector('.album-card[data-open-album="3"] .album-badge');
    assert.equal(subOneBadge.textContent, '1 Check · <1%');
    assert.equal(subOneBadge.getAttribute('title'), '1 of 250 tracks with issues (<1%)');

    renderAlbumsList();
    const listCleanRow = document.querySelector('tr.album-list-row[data-open-album="1"]');
    assert.equal(listCleanRow.querySelector('.album-issue-meta'), null);
    const listFlaggedRow = document.querySelector('tr.album-list-row[data-open-album="2"]');
    assert.equal(listFlaggedRow.querySelector('.album-issue-meta')?.textContent, '42% (5/12)');
    const listSubOneRow = document.querySelector('tr.album-list-row[data-open-album="3"]');
    assert.equal(listSubOneRow.querySelector('.album-issue-meta')?.textContent, '<1% (1/250)');
    assert.ok(document.querySelector('.albums-list-table thead [data-album-sort="issue_pct"]'));

    // 3d) Scroll preservation & .is-last-opened on Grid -> album_detail -> #btn-back
    const vp = document.getElementById('viewport');
    vp.scrollHeight = 3200;
    vp.clientHeight = 700;
    state.view = 'albums';
    state.albumsView = 'grid';
    state.rootFilter = 7;
    state.pill = 'bad';
    state.search = 'flagged';
    document.getElementById('search-input').value = 'flagged';
    await refreshCurrentView();
    vp.scrollTop = 1240;

    await openAlbumById(2);
    assert.equal(state.view, 'album_detail');
    assert.equal(state.lastOpenedAlbumId, 2);
    assert.equal(state.albumsReturnState.scrollTop, 1240);
    assert.equal(state.albumsReturnState.pill, 'bad');
    assert.equal(state.albumsReturnState.rootFilter, 7);
    assert.equal(state.albumsReturnState.search, 'flagged');

    dispatchMouseEvent(document.getElementById('btn-back'), 'click');
    await new Promise((r) => setTimeout(r, 30));
    assert.equal(state.view, 'albums');
    assert.equal(state.pill, 'bad', 'Returning from album_detail must preserve pill filter');
    assert.equal(state.rootFilter, 7, 'Returning from album_detail must preserve rootFilter');
    assert.equal(state.search, 'flagged', 'Returning from album_detail must preserve search');
    assert.equal(vp.scrollTop, 1240, 'Returning to Albums Grid must restore exact scrollTop');
    const lastCard = document.querySelector('.album-card[data-open-album="2"]');
    assert.equal(lastCard.classList.contains('is-last-opened'), true);
    assert.equal(lastCard.classList.contains('is-selected'), false);

    // Clicking empty space between album cards clears .is-last-opened immediately without losing scrollTop
    dispatchMouseEvent(vp.querySelector('.albums-grid'), 'click');
    assert.equal(state.lastOpenedAlbumId, null, 'Clicking empty gap between cards must clear lastOpenedAlbumId');
    assert.equal(lastCard.classList.contains('is-last-opened'), false, 'Clicking empty gap must remove .is-last-opened immediately');
    assert.equal(vp.scrollTop, 1240, 'Clearing last-opened highlight on empty click must preserve scrollTop');

    // 3e) List view scroll preservation (must NOT overwrite scrollTop to 0) + .is-last-opened
    state.albumsView = 'list';
    renderAlbumsList();
    vp.scrollTop = 980;
    await openAlbumById(3);
    assert.equal(state.view, 'album_detail');
    await navGoBack();
    assert.equal(state.view, 'albums');
    assert.equal(vp.scrollTop, 980, 'Returning to Albums List must restore scrollTop without zeroing');
    const lastRow = document.querySelector('tr.album-list-row[data-open-album="3"]');
    assert.equal(lastRow.classList.contains('is-last-opened'), true);

    // Clicking empty viewport space in List view also clears .is-last-opened immediately
    dispatchMouseEvent(vp, 'click');
    assert.equal(state.lastOpenedAlbumId, null, 'Clicking empty space in List view must clear lastOpenedAlbumId');
    assert.equal(lastRow.classList.contains('is-last-opened'), false, 'Clicking empty space in List view must remove .is-last-opened');
    assert.equal(vp.scrollTop, 980, 'Clearing highlight in List view must preserve scrollTop');

    // 3e-bis) Grid/List layout-change fallback invokes scrollIntoView({ block: 'center', behavior: 'instant' })
    let scrollIntoViewArgs = null;
    const origQuerySelector = vp.querySelector.bind(vp);
    vp.querySelector = (sel) => {
      const el = origQuerySelector(sel);
      if (el && sel === '[data-open-album="2"]') {
        el.scrollIntoView = (opts) => { scrollIntoViewArgs = opts; };
      }
      return el;
    };
    state.albumsView = 'grid';
    renderAlbumsGrid({ restoreScrollTop: 1500, restoreAlbumId: 2, restoreAlbumsView: 'list' });
    vp.querySelector = origQuerySelector;
    assert.deepEqual(
      scrollIntoViewArgs,
      { block: 'center', behavior: 'instant' },
      'Mode-switch return must fall back to scrollIntoView({ block: "center", behavior: "instant" })',
    );

    // 3f) Deleted album fallback clamps scrollTop safely without jumping to 0
    vp.scrollHeight = 1400;
    vp.clientHeight = 700;
    vp.scrollTop = 650;
    await openAlbumById(2);
    vp.scrollHeight = 1100; // maxScroll is now 400 (< 650)
    albumDetailMissing = true;
    await refreshCurrentView();
    assert.equal(state.view, 'albums');
    assert.equal(vp.scrollTop, 400, 'Clamped scrollTop must equal maxScroll when layout shrinks');
    assert.equal(state.lastOpenedAlbumId, null, 'Deleted album must not stay highlighted');
    albumDetailMissing = false;

    // 3g) Changing sort / pill / sidebar resets scrollTop to 0 and clears last-opened on sidebar/multi-select
    vp.scrollHeight = 2500;
    vp.clientHeight = 700;
    state.lastOpenedAlbumId = 2;
    renderAlbumsGrid();
    vp.scrollTop = 800;
    await setAlbumsSort('artist');
    assert.equal(vp.scrollTop, 0, 'Changing sort must reset scrollTop to 0');

    vp.scrollTop = 600;
    enterAlbumSelectMode(1);
    assert.equal(state.lastOpenedAlbumId, null, 'Multi-selecting albums must clear last-opened highlight');

    state.lastOpenedAlbumId = 2;
    vp.scrollTop = 500;
    await navigateView('tracks');
    assert.equal(state.lastOpenedAlbumId, null, 'Changing sidebar section must clear last-opened highlight');
    assert.equal(vp.scrollTop, 0, 'Changing sidebar section must reset scrollTop to 0');

    // Stage 2: ALAC & WavPack EN/ES core evidence, primary findings, and truncated stream note
    assert.equal(
      translateCoreEvidence('es', 'Not supported by container (ALAC)'),
      'No soportado por el contenedor (ALAC)',
    );
    assert.equal(
      translateCoreEvidence('es', 'WavPack MD5 verified (match)'),
      'MD5 de WavPack verificado (coincide)',
    );
    assert.equal(
      translateCoreEvidence('es', 'WavPack stream has no MD5 checksum sub-block recorded'),
      'El flujo WavPack no tiene sub-bloque de suma MD5 registrado',
    );
    assert.equal(
      translateCoreEvidence('es', 'WavPack MD5 does not match the decoded audio - file corrupt or modified'),
      'El MD5 de WavPack no coincide con el audio decodificado - archivo corrupto o modificado',
    );
    assert.equal(
      translateCoreEvidence('es', 'Lossy AAC inside .m4a container (not ALAC lossless)'),
      'AAC con pérdida dentro de contenedor .m4a (no es ALAC lossless)',
    );
    assert.equal(
      translateCoreEvidence('es', 'WavPack hybrid lossy stream (missing .wvc correction file)'),
      'Flujo híbrido lossy de WavPack (falta archivo de corrección .wvc)',
    );
    assert.equal(
      translateCoreEvidence('es', 'Unsupported non-ALAC codec inside .m4a container (Opus)'),
      'Códec no ALAC no compatible dentro del contenedor .m4a (Opus)',
    );
    assert.equal(
      translateCoreEvidence('es', 'ALAC decode error: bad packet'),
      'Error de decodificación ALAC: bad packet',
    );
    assert.equal(
      translateCoreEvidence('es', 'Could not decode the audio: ALAC decode error: bad packet'),
      'Error de decodificación ALAC: bad packet',
    );
    assert.equal(
      translateCoreEvidence('es', 'WavPack decode error: CRC mismatch'),
      'Error de decodificación WavPack: CRC mismatch',
    );
    assert.equal(
      translateCoreEvidence('es', 'Could not decode the audio: WavPack decode error: CRC mismatch'),
      'Error de decodificación WavPack: CRC mismatch',
    );
    assert.equal(translatePrimaryFinding('es', 'Lossy AAC (.m4a)'), 'AAC lossy (.m4a)');
    assert.equal(translatePrimaryFinding('es', 'WavPack hybrid (no .wvc)'), 'WavPack híbrido (sin .wvc)');
    assert.equal(getTrackContainerLabel({ format: 'WavPack' }), 'WavPack');
    assert.equal(getTrackContainerLabel({ format: 'WAVPACK' }), 'WavPack');
    assert.equal(getTrackContainerLabel({ raw_result: { meta: { format: 'WavPack' } } }), 'WavPack');
    assert.equal(getTrackContainerLabel({ filename: '01.wv' }), 'WavPack');
    assert.equal(getTrackContainerLabel({ format: 'alac' }), 'ALAC');
    assert.equal(getTrackContainerLabel({ filename: '01.m4a' }), 'ALAC');
    assert.equal(
      getTrackContainerLabel({ file_path: 'C:\\Music\\track.m4a', error: 'Lossy AAC inside .m4a container (not ALAC lossless)' }),
      'M4A (AAC)',
    );
    assert.equal(
      getTrackContainerLabel({
        file_path: 'C:\\Music\\track.m4a',
        raw_result: { error: 'Lossy AAC inside .m4a container (not ALAC lossless)' },
      }),
      'M4A (AAC)',
    );
    assert.equal(
      getTrackContainerLabel({ filename: 'track.m4a', primary_finding: 'Lossy AAC (.m4a)' }),
      'M4A (AAC)',
    );
  } finally {
    await new Promise((r) => setTimeout(r, 120));
    globalThis.document = prevGlobals.document;
    globalThis.window = prevGlobals.window;
    globalThis.localStorage = prevGlobals.localStorage;
    globalThis.location = prevGlobals.location;
    globalThis.requestAnimationFrame = prevGlobals.requestAnimationFrame;
  }
});

test('Desktop v4.4.0 UX: active scan album_done/finished and Quick Drop live events preserve scrollTop across views', async () => {
  const html = readUiText('index.html');
  const { document, selection, winListeners } = createDesktopDom(html);
  const storage = createMemoryStorage();

  const albumsFixture = Array.from({ length: 8 }, (_, idx) => ({
    id: idx + 1,
    title: `Album ${idx + 1}`,
    artist: `Artist ${idx + 1}`,
    bit_depth: 16,
    sample_rate: 44100,
    year: '2024',
    track_count: 10,
    flagged_count: idx % 3 === 0 ? 1 : 0,
    suspicious_count: 0,
    issue_count: idx % 3 === 0 ? 1 : 0,
    issue_pct: idx % 3 === 0 ? 10 : 0,
    indeterminate_count: 0,
    reviewed_count: 0,
  }));

  const tracksFixture = Array.from({ length: 20 }, (_, idx) => ({
    id: 200 + idx,
    album_id: 1,
    track_number: String(idx + 1).padStart(2, '0'),
    title: `Track ${idx + 1}`,
    artist: 'Artist 1',
    album_title: 'Album 1',
    verdict: idx % 2 === 0 ? 'PROBABLE UPSCALE' : 'GENUINE LOSSLESS',
    verdict_class: idx % 2 === 0 ? 'bad' : 'ok',
    score: idx % 2 === 0 ? 15 : 98,
    bit_depth: 16,
    sample_rate: 44100,
    dr: 10,
    ceiling_hz: 20000,
    primary_finding: idx % 2 === 0 ? '20 kHz shelf' : 'Clean',
    md5_status: 'match',
    file_path: `C:\\Music\\${String(idx + 1).padStart(2, '0')}.flac`,
    evidence: [],
    album_coherence: '',
    engine_version: '18.0',
    reviewed: false,
  }));

  const countsFixture = {
    albums: albumsFixture.length,
    missing_albums: 0,
    tracks: tracksFixture.length,
    genuine: 10,
    suspicious: 0,
    flagged: 10,
    needs_review: 10,
    reviewed: 0,
    corrupt_md5: 0,
    lossy: 10,
    hires_upscaled: 0,
    fake_24bit: 0,
    ai_neural: 0,
  };

  let inFlightScrollBump = null;

  const prevGlobals = {
    document: globalThis.document,
    window: globalThis.window,
    localStorage: globalThis.localStorage,
    location: globalThis.location,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
  };

  const mockWindow = {
    location: { search: '' },
    devicePixelRatio: 1,
    getSelection: () => selection,
    addEventListener(type, fn, capture) {
      if (!winListeners.has(type)) winListeners.set(type, []);
      fn._capture = Boolean(capture);
      winListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const arr = winListeners.get(type);
      if (arr) winListeners.set(type, arr.filter((f) => f !== fn));
    },
    pywebview: {
      api: {
        async bootstrap() {
          return {
            ok: true,
            app_version: '4.4.0',
            engine_version: '18.0',
            portable: false,
            cpu_count: 8,
            theme: 'dark',
            settings: {
              theme: 'dark', language: 'en', startup_view: 'albums', workers: 0,
              pdf_dest_mode: 'album', custom_pdf_dir: '', quick_drop_pdf: false, offline_mode: false,
              albums_view: 'grid', albums_sort: 'artist', albums_sort_desc: false,
              library_pdf: false, library_no_cache: false,
              report_include_drive_path: false, report_include_folder_names: true,
            },
            counts: countsFixture,
            roots: [{ id: 1, label: 'Music', path: 'C:\\Music', online: true, album_count: albumsFixture.length }],
            outdated: { total_outdated: 0, flagged_outdated: 0, versions: [] },
            library_status: { state: 'scanning', paused: false, queued_albums: 4, total_albums: 8, done_albums: 4, tracks_done: 10, tracks_total: 20, progress_pct: 50, current_album: 'Album 5', current_album_path: 'C:\\Music\\Album 5', current_track_file: '01.flac', current_track_index: 1, current_track_total: 10, active_workers: 4, up_next: [] },
            recent_quick_drops: [],
            update_info: null,
          };
        },
        async get_overview() {
          return {
            ok: true,
            counts: countsFixture,
            roots: [{ id: 1, label: 'Music', path: 'C:\\Music', online: true, album_count: albumsFixture.length }],
            outdated: { total_outdated: 0, flagged_outdated: 0, versions: [] },
            library_status: { state: 'scanning', paused: false, queued_albums: 3, total_albums: 8, done_albums: 5, tracks_done: 12, tracks_total: 20, progress_pct: 60, current_album: 'Album 6', current_album_path: 'C:\\Music\\Album 6', current_track_file: '02.flac', current_track_index: 2, current_track_total: 10, active_workers: 4, up_next: [] },
          };
        },
        async get_albums() {
          await new Promise((r) => setTimeout(r, 8));
          if (typeof inFlightScrollBump === 'function') {
            const fn = inFlightScrollBump;
            inFlightScrollBump = null;
            fn();
          }
          return { ok: true, albums: albumsFixture.slice(), pill_counts: { all: 8, ok: 5, warn: 0, bad: 3 } };
        },
        async get_tracks() {
          await new Promise((r) => setTimeout(r, 8));
          if (typeof inFlightScrollBump === 'function') {
            const fn = inFlightScrollBump;
            inFlightScrollBump = null;
            fn();
          }
          return { ok: true, tracks: tracksFixture.slice(), pill_counts: { all: 20, ok: 10, warn: 0, bad: 10 } };
        },
        async save_preferences() { return { ok: true }; },
        async check_updates() { return { ok: true, available: false }; },
        async prefetch_spectrogram() {},
      },
    },
  };

  globalThis.document = document;
  globalThis.window = mockWindow;
  globalThis.localStorage = storage;
  globalThis.location = mockWindow.location;
  globalThis.requestAnimationFrame = (cb) => {
    const id = setTimeout(cb, 0);
    id.unref?.();
    return id;
  };
  globalThis.cancelAnimationFrame = (id) => clearTimeout(id);

  try {
    const appUrl = new URL('../../crates/flac-verifier-desktop/ui_v3/app.js', import.meta.url);
    const app = await import(`${appUrl.href}?t=${Date.now()}_v440scroll`);
    await new Promise((r) => setTimeout(r, 40));

    const { state, onBackendEvent, refreshCurrentView, renderQuickDrop } = app;
    const vp = document.getElementById('viewport');
    vp.scrollHeight = 3200;
    vp.clientHeight = 700;

    // 1) Albums Grid: album_done + finished preserve scrollTop (including user scrolling mid-IPC)
    state.view = 'albums';
    state.albumsView = 'grid';
    await refreshCurrentView();
    vp.scrollTop = 920;
    inFlightScrollBump = () => { vp.scrollTop = 1040; };
    await onBackendEvent({ lane: 'library', event: 'album_done', state: 'scanning', done_albums: 5, total_albums: 8 });
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(vp.scrollTop, 1040, 'Albums Grid album_done must preserve live scrollTop including mid-IPC scroll');

    await onBackendEvent({ lane: 'library', event: 'finished', state: 'idle', done_albums: 8, total_albums: 8 });
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(vp.scrollTop, 1040, 'Albums Grid finished must preserve scrollTop');

    // 2) Albums List: album_done + finished preserve scrollTop
    state.view = 'albums';
    state.albumsView = 'list';
    await refreshCurrentView();
    vp.scrollTop = 760;
    await onBackendEvent({ lane: 'library', event: 'album_done', state: 'scanning', done_albums: 6, total_albums: 8 });
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(vp.scrollTop, 760, 'Albums List album_done must preserve scrollTop');

    await onBackendEvent({ lane: 'library', event: 'finished', state: 'idle', done_albums: 8, total_albums: 8 });
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(vp.scrollTop, 760, 'Albums List finished must preserve scrollTop');

    // 3) All Tracks: album_done + finished preserve scrollTop (even when innerHTML resets scroll in real browsers)
    state.view = 'tracks';
    state.smartFilter = null;
    await refreshCurrentView();
    vp.scrollTop = 640;
    inFlightScrollBump = () => { vp.scrollTop = 720; };
    await onBackendEvent({ lane: 'library', event: 'album_done', state: 'scanning', done_albums: 7, total_albums: 8 });
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(vp.scrollTop, 720, 'All Tracks album_done must preserve live scrollTop');

    await onBackendEvent({ lane: 'library', event: 'finished', state: 'idle', done_albums: 8, total_albums: 8 });
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(vp.scrollTop, 720, 'All Tracks finished must preserve scrollTop');

    // 4) Needs Review: album_done + finished preserve scrollTop
    state.view = 'needs_review';
    state.smartFilter = null;
    await refreshCurrentView();
    vp.scrollTop = 510;
    await onBackendEvent({ lane: 'library', event: 'album_done', state: 'scanning', done_albums: 7, total_albums: 8 });
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(vp.scrollTop, 510, 'Needs Review album_done must preserve scrollTop');

    await onBackendEvent({ lane: 'library', event: 'finished', state: 'idle', done_albums: 8, total_albums: 8 });
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(vp.scrollTop, 510, 'Needs Review finished must preserve scrollTop');

    // 5) Quick Drop: live track_result & finished preserve scrollTop
    state.view = 'drop';
    state.dropRunning = true;
    state.dropTarget = 'C:\\Music\\TestAlbum';
    state.dropResults = [];
    renderQuickDrop({ resetScroll: true });
    vp.scrollTop = 420;
    await onBackendEvent({
      lane: 'quick_drop',
      event: 'track_result',
      album_folder: 'TestAlbum',
      album_index: 0,
      result: {
        archivo: '01.flac',
        ruta: 'C:\\Music\\TestAlbum\\01.flac',
        veredicto: 'GENUINE LOSSLESS',
        score: 1.0,
        meta: { format: 'FLAC', bits_per_sample: 16, sample_rate: 44100 },
        md5: { estado: 'match' },
      },
    });
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(vp.scrollTop, 420, 'Quick Drop live track_result must preserve scrollTop');

    await onBackendEvent({ lane: 'quick_drop', event: 'finished', track_count: 1 });
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(vp.scrollTop, 420, 'Quick Drop finished must preserve scrollTop');
  } finally {
    await new Promise((r) => setTimeout(r, 120));
    globalThis.document = prevGlobals.document;
    globalThis.window = prevGlobals.window;
    globalThis.localStorage = prevGlobals.localStorage;
    globalThis.location = prevGlobals.location;
    globalThis.requestAnimationFrame = prevGlobals.requestAnimationFrame;
    globalThis.cancelAnimationFrame = prevGlobals.cancelAnimationFrame;
  }
});

test('Desktop empty-library welcome state renders .welcome-card via refreshCurrentView without ReferenceError', async () => {
  const html = readUiText('index.html');
  const { document, selection, winListeners } = createDesktopDom(html);
  const storage = createMemoryStorage();

  const emptyCounts = {
    albums: 0,
    missing_albums: 0,
    tracks: 0,
    genuine: 0,
    suspicious: 0,
    flagged: 0,
    needs_review: 0,
    reviewed: 0,
    corrupt_md5: 0,
    lossy: 0,
    hires_upscaled: 0,
    fake_24bit: 0,
    ai_neural: 0,
  };

  const prevGlobals = {
    document: globalThis.document,
    window: globalThis.window,
    localStorage: globalThis.localStorage,
    location: globalThis.location,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
  };

  const mockWindow = {
    location: { search: '' },
    devicePixelRatio: 1,
    getSelection: () => selection,
    addEventListener(type, fn, capture) {
      if (!winListeners.has(type)) winListeners.set(type, []);
      fn._capture = Boolean(capture);
      winListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      const arr = winListeners.get(type);
      if (arr) winListeners.set(type, arr.filter((f) => f !== fn));
    },
    pywebview: {
      api: {
        async bootstrap() {
          return {
            ok: true,
            app_version: '4.4.0',
            engine_version: '18.0',
            portable: false,
            cpu_count: 8,
            theme: 'dark',
            settings: {
              theme: 'dark', language: 'en', startup_view: 'albums', workers: 0,
              pdf_dest_mode: 'album', custom_pdf_dir: '', quick_drop_pdf: false, offline_mode: false,
              albums_view: 'grid', albums_sort: 'artist', albums_sort_desc: false,
              library_pdf: false, library_no_cache: false,
              report_include_drive_path: false, report_include_folder_names: true,
            },
            counts: emptyCounts,
            roots: [],
            outdated: { total_outdated: 0, flagged_outdated: 0, versions: [] },
            library_status: { state: 'idle', paused: false, queued_albums: 0, total_albums: 0, done_albums: 0, tracks_done: 0, tracks_total: 0, progress_pct: 0, current_album: '', current_album_path: '', current_track_file: '', current_track_index: 0, current_track_total: 0, active_workers: 0, up_next: [] },
            recent_quick_drops: [],
            update_info: null,
          };
        },
        async get_albums() {
          return { ok: true, albums: [], pill_counts: { all: 0, ok: 0, warn: 0, bad: 0 } };
        },
        async save_preferences() { return { ok: true }; },
        async check_updates() { return { ok: true, available: false }; },
        async prefetch_spectrogram() {},
      },
    },
  };

  globalThis.document = document;
  globalThis.window = mockWindow;
  globalThis.localStorage = storage;
  globalThis.location = mockWindow.location;
  globalThis.requestAnimationFrame = (cb) => {
    const id = setTimeout(cb, 0);
    id.unref?.();
    return id;
  };
  globalThis.cancelAnimationFrame = (id) => clearTimeout(id);

  try {
    const appUrl = new URL('../../crates/flac-verifier-desktop/ui_v3/app.js', import.meta.url);
    const app = await import(`${appUrl.href}?t=${Date.now()}_welcome`);
    await new Promise((r) => setTimeout(r, 40));

    const { state, refreshCurrentView } = app;
    state.counts = { ...emptyCounts };
    state.roots = [];
    state.view = 'albums';
    state.libraryStatus = { ...state.libraryStatus, state: 'idle' };

    await assert.doesNotReject(async () => {
      await refreshCurrentView();
    });

    const welcomeCard = document.querySelector('#viewport .welcome-card');
    assert.ok(welcomeCard, 'Expected renderWelcomeEmptyState() to render .welcome-card inside #viewport');
    assert.ok(document.getElementById('btn-welcome-add'), 'Expected #btn-welcome-add inside welcome card');
    assert.ok(document.getElementById('btn-welcome-drop'), 'Expected #btn-welcome-drop inside welcome card');
  } finally {
    await new Promise((r) => setTimeout(r, 80));
    globalThis.document = prevGlobals.document;
    globalThis.window = prevGlobals.window;
    globalThis.localStorage = prevGlobals.localStorage;
    globalThis.location = prevGlobals.location;
    globalThis.requestAnimationFrame = prevGlobals.requestAnimationFrame;
    globalThis.cancelAnimationFrame = prevGlobals.cancelAnimationFrame;
  }
});

test('v4.4.1 Desktop UI: Corrupt / Decode Errors, ID3 Wrapper view, DR (peak/RMS), and Encoder telemetry', () => {
  const html = readUiText('index.html');
  assert.ok(html.includes('data-smart="corrupt_md5"'));
  assert.ok(html.includes('data-smart="nonstandard_wrapper"'));
  assert.ok(html.includes('id="cnt-wrapper"'));
  assert.ok(html.includes('Corrupt / Decode Errors'));
  assert.ok(html.includes('ID3 Wrapper (FLAC)'));

  const i18nSrc = readUiText('i18n.js');
  assert.ok(i18nSrc.includes('"nav.corruptMd5": "Corrupt / Decode Errors"'));
  assert.ok(i18nSrc.includes('"nav.corruptMd5": "Corruptos / Errores"'));
  assert.ok(i18nSrc.includes('"nav.nonstandardWrapper": "ID3 Wrapper (FLAC)"'));
  assert.ok(i18nSrc.includes('"nav.nonstandardWrapper": "Etiquetas ID3 (FLAC)"'));
  assert.ok(i18nSrc.includes('"insp.dr": "DR (peak/RMS)"'));
  assert.ok(i18nSrc.includes('"insp.dr": "DR (pico/RMS)"'));
  assert.ok(i18nSrc.includes('"insp.encoder": "Encoder"'));
  assert.ok(i18nSrc.includes('"insp.encoder": "Codificador"'));

  const appSrc = readUiText('app.js');
  assert.ok(appSrc.includes('nonstandard_wrapper: "view.nonstandard_wrapper"'));
  assert.ok(appSrc.includes('insp.encoder'));
});
