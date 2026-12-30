// SPDX-License-Identifier: AGPL-3.0-or-later
// Browser UI: intake, scheduling and display only. No analysis logic here.
import { buildAlbums, entriesFromInput, entriesFromDrop } from './intake.js';
import { createScheduler } from './scheduler.js';
import { openCache } from './cache.js';
import {
  supportsWasmSimd128, SIMD_UNSUPPORTED_MESSAGE, loadFlacVerifierWasm,
} from './flac_verifier_wasm.js';
import {
  FILTERS, getFilters, isSilenceError, verdictDisplay, rowTone,
  scoreText, issueCountText, matchesFilter, fmtDepth, fmtDepthMeta, fmtRate,
  containerLabel, channelsText, ceilingText, cutoffText, lsbText, clippingText,
  coherenceText, inspectorEmptyState,
  integrityAxisLabel, originAxisLabel, integrityOriginCaveat,
} from './display.js';
import {
  detectInitialLang, normalizeLang, persistLang, t, translateStatus, translateCoreMessage,
} from './i18n.js';

const $ = (id) => document.getElementById(id);

const MAGMA_STOPS = [
  [0.00, [8, 8, 14]],
  [0.22, [34, 17, 68]],
  [0.45, [108, 30, 108]],
  [0.68, [196, 62, 86]],
  [0.86, [244, 144, 72]],
  [1.00, [252, 238, 176]],
];
const MAGMA_LUT = new Uint8Array(256 * 3);
const IS_LITTLE_ENDIAN = new Uint8Array(new Uint32Array([0x01020304]).buffer)[0] === 0x04;
const MAGMA_LUT_U32 = new Uint32Array(256);
for (let i = 0; i < 256; i++) {
  const v = i / 255;
  let rgb = [252, 238, 176];
  for (let s = 1; s < MAGMA_STOPS.length; s++) {
    if (v <= MAGMA_STOPS[s][0]) {
      const t = (v - MAGMA_STOPS[s - 1][0]) / (MAGMA_STOPS[s][0] - MAGMA_STOPS[s - 1][0]);
      const a = MAGMA_STOPS[s - 1][1];
      const b = MAGMA_STOPS[s][1];
      rgb = [
        Math.round(a[0] + (b[0] - a[0]) * t),
        Math.round(a[1] + (b[1] - a[1]) * t),
        Math.round(a[2] + (b[2] - a[2]) * t),
      ];
      break;
    }
  }
  MAGMA_LUT[i * 3] = rgb[0];
  MAGMA_LUT[i * 3 + 1] = rgb[1];
  MAGMA_LUT[i * 3 + 2] = rgb[2];
  MAGMA_LUT_U32[i] = (0xff << 24) | (rgb[2] << 16) | (rgb[1] << 8) | rgb[0];
}

let cachedSpecImg = null;
function renderSpectrogramCanvas(spec) {
  const w = spec.width;
  const h = spec.height;
  const bytes = spec.gridBytes instanceof Uint8Array ? spec.gridBytes : new Uint8Array(spec.gridBytes);
  const canvas = document.createElement('canvas');
  canvas.className = 'spec-canvas';
  canvas.width = w;
  canvas.height = h;
  canvas.setAttribute('aria-label', t(state.lang, 'inspector.spectrogramAria'));
  const ctx = canvas.getContext('2d');
  if (ctx && bytes.length >= w * h) {
    if (!cachedSpecImg || cachedSpecImg.width !== w || cachedSpecImg.height !== h) {
      cachedSpecImg = ctx.createImageData(w, h);
    }
    const dst = cachedSpecImg.data;
    // Grid row 0 is DC (bottom), row h-1 is Nyquist (top) -> flip vertically for standard spectrogram view.
    if (IS_LITTLE_ENDIAN && (dst.byteOffset & 3) === 0) {
      const dst32 = new Uint32Array(dst.buffer, dst.byteOffset, w * h);
      for (let y = 0; y < h; y++) {
        const srcRow = (h - 1 - y) * w;
        const dstRow = y * w;
        for (let x = 0; x < w; x++) {
          dst32[dstRow + x] = MAGMA_LUT_U32[bytes[srcRow + x]];
        }
      }
    } else {
      for (let y = 0; y < h; y++) {
        const srcRow = (h - 1 - y) * w;
        const dstRow = y * w * 4;
        for (let x = 0; x < w; x++) {
          const lut = bytes[srcRow + x] * 3;
          const p = dstRow + x * 4;
          dst[p] = MAGMA_LUT[lut];
          dst[p + 1] = MAGMA_LUT[lut + 1];
          dst[p + 2] = MAGMA_LUT[lut + 2];
          dst[p + 3] = 255;
        }
      }
    }
    ctx.putImageData(cachedSpecImg, 0, 0);
  }
  return canvas;
}

const SIMD_SUPPORTED = supportsWasmSimd128();

const DEMO_SAMPLES = [
  { url: 'samples/demo_lossless_reference.flac', name: 'demo_lossless_reference.flac' },
  { url: 'samples/demo_mp3_320_transcode.flac', name: 'demo_mp3_320_transcode.flac' },
];

export const state = {
  albums: [], dropName: 'Files', rows: new Map(), warnings: new Map(),
  filter: 'all', selected: null, statusKey: 'idle', status: 'Idle', done: 0, total: 0, running: false,
  isDemoRun: false, lang: detectInitialLang(),
};
let scheduler = null;
let cache = null;
let startError = null;
let activeReport = null;

function normalizeStatusKey(raw) {
  if (raw === 'loading' || raw === 'Loading engine…') return 'loading';
  if (raw === 'analyzing' || raw === 'Analyzing') return 'analyzing';
  if (raw === 'stopped' || raw === 'Stopped') return 'stopped';
  return 'idle';
}

function isBusy() {
  return state.statusKey === 'loading' || state.statusKey === 'analyzing';
}

export function setStatus(statusKey) {
  const key = normalizeStatusKey(statusKey);
  state.statusKey = key;
  state.status = translateStatus(state.lang, key);
  const el = $('state');
  if (el) {
    el.textContent = state.status;
    el.dataset.busy = (key === 'loading' || key === 'analyzing') ? '1' : '0';
  }
  renderControls();
}
function renderControls() {
  const busy = isBusy();
  if ($('analyze')) $('analyze').disabled = !SIMD_SUPPORTED || busy || !state.albums.length;
  if ($('stop')) $('stop').disabled = !busy;
  if ($('progress')) $('progress').textContent = state.total ? `${state.done} / ${state.total}` : '';
}

function renderStartError() {
  const p = $('start-error');
  if (!p) return;
  const text = startError
    ? (startError.key ? t(state.lang, startError.key, startError.vars) : translateCoreMessage(state.lang, startError.raw))
    : '';
  p.textContent = text;
  p.hidden = !text || ($('results') && !$('results').hidden);
}

function showError(text, key = null, vars = null) {
  startError = text || key ? (key ? { key, vars } : { raw: text }) : null;
  renderStartError();
  const hasErr = Boolean(startError);
  if (hasErr && $('results') && !$('results').hidden) state.warnings.set('!intake', startError);
  else state.warnings.delete('!intake');
  renderWarnings();
}

function showErrorKey(key, vars = null) {
  showError(t(state.lang, key, vars), key, vars);
}

function loadEntries(entries, dropName, opts = {}) {
  const albums = buildAlbums(entries, dropName);
  if (!albums.length) { showErrorKey('error.noFlacFiles'); return; }
  showError('');
  state.isDemoRun = Boolean(opts.isDemo);
  if (!state.isDemoRun && $('demo-callout')) $('demo-callout').hidden = true;
  state.albums = albums;
  state.dropName = dropName;
  analyze();
}

function rootName(entries) {
  const first = entries[0]?.relPath || '';
  return first.includes('/') ? first.split('/')[0] : 'Files';
}

// Register the cache worker; resolves once it controls the page (or gives up),
// so engine workers start behind it.
const swControlled = (async () => {
  if (typeof navigator === 'undefined' || !('serviceWorker' in navigator)) return;
  const control = (async () => {
    await navigator.serviceWorker.register('./sw.js', { type: 'module' });
    await navigator.serviceWorker.ready;
    if (!navigator.serviceWorker.controller) {
      await new Promise((resolve) => {
        navigator.serviceWorker.addEventListener('controllerchange', resolve, { once: true });
      });
    }
  })();
  control.catch(() => {});
  await Promise.race([control, new Promise((resolve) => setTimeout(resolve, 3000))])
    .catch(() => {}); // caching is optional
})();

function updateWorkersLabels(lang = state.lang) {
  const sel = $('workers');
  if (!sel || !sel.options) return;
  for (const opt of sel.options) {
    const n = Number(opt.value);
    if (n > 0) {
      opt.textContent = t(lang, n === 1 ? 'rail.workerOne' : 'rail.workerMany', { n });
    }
  }
}

function setupWorkers() {
  const sel = $('workers');
  if (!sel) return;
  const hw = (typeof navigator !== 'undefined' ? navigator.hardwareConcurrency : 2) || 2;
  for (const n of [1, 2, 3, 4, 6, 8]) {
    sel.add(new Option(t(state.lang, n === 1 ? 'rail.workerOne' : 'rail.workerMany', { n }), String(n)));
  }
  sel.value = hw <= 2 ? '1' : hw <= 3 ? '2' : hw <= 4 ? '3' : '4';
}

async function analyze() {
  if (!state.albums.length) return;
  if (!SIMD_SUPPORTED) {
    showErrorKey('error.simdUnsupported');
    return;
  }
  await swControlled;
  if (scheduler) scheduler.stop();
  try { cache ??= openCache(); } catch { cache = null; }
  state.rows = new Map(); state.warnings = new Map(); state.selected = null;
  state.done = 0; state.total = 0;
  rowsDirty = true;
  orderedRows = [];
  if ($('start')) $('start').hidden = true;
  if ($('results')) $('results').hidden = false;
  if ($('inspector')) $('inspector').hidden = true;
  if ($('demo-callout')) $('demo-callout').hidden = true;
  setStatus('loading');
  const mode = 'full';
  const seconds = 0;
  scheduler = createScheduler({
    workerFactory: () => new Worker(new URL('./worker.js', import.meta.url), { type: 'module' }),
    poolSize: Number($('workers')?.value) || 2,
    cache,
    onEvent: handleEvent,
    base: '.',
  });
  flushRenderTable();
  scheduler.run(state.albums, { mode, seconds, ignoreCache: Boolean($('ignore-cache')?.checked) });
}

function handleEvent(ev) {
  if (ev.type === 'start') { state.total = ev.total; setStatus('loading'); }
  else if (ev.type === 'track') {
    if (state.statusKey === 'loading') setStatus('analyzing');
    state.done += 1;
    const old = state.rows.get(ev.relPath);
    if (old?.url) URL.revokeObjectURL(old.url);
    const row = {
      album: ev.album, relPath: ev.relPath, result: ev.result,
      url: ev.png ? URL.createObjectURL(new Blob([ev.png], { type: 'image/png' })) : null,
      spec: ev.spec || null,
      coherenceFailed: Boolean(ev.coherence_failed),
      _sortName: ev.result.archivo || ev.relPath.slice(ev.relPath.lastIndexOf('/') + 1),
      _tr: null,
      _trMulti: null,
      _trLang: null,
    };
    state.rows.set(ev.relPath, row);
    rowsDirty = true;
    scheduleRenderTable();
    scheduleRenderControls();
    if (state.selected === ev.relPath) renderInspector();
  } else if (ev.type === 'album-warning') {
    state.warnings.set(ev.album, { raw: ev.message }); renderWarnings();
  } else if (ev.type === 'done') {
    flushRenderTable();
    setStatus('idle');
    if (state.isDemoRun) {
      if ($('demo-callout')) $('demo-callout').hidden = false;
      if (!state.selected) {
        const target = [...state.rows.values()].find(
          (r) => r.result?.veredicto === 'PROBABLE UPSCALE' || r._sortName === 'demo_mp3_320_transcode.flac',
        ) || [...state.rows.values()].find((r) => r.relPath.endsWith('demo_mp3_320_transcode.flac'));
        if (target) selectRow(target.relPath);
      }
    }
  } else if (ev.type === 'fatal') {
    scheduler.stop();
    flushRenderTable();
    setStatus('idle');
    showFatal(ev.message);
  }
}

function showFatal(message) {
  state.warnings.set('', { raw: message }); renderWarnings();
}

export function renderWarnings() {
  const box = $('warnings');
  if (!box) return;
  box.replaceChildren();
  for (const [album, entry] of state.warnings) {
    const p = document.createElement('p');
    p.className = 'error';
    const text = entry && typeof entry === 'object'
      ? (entry.key ? t(state.lang, entry.key, entry.vars) : translateCoreMessage(state.lang, entry.raw))
      : translateCoreMessage(state.lang, String(entry ?? ''));
    p.textContent = album && !album.startsWith('!') ? `${album}: ${text}` : text;
    box.append(p);
  }
}

const rowFile = (r) => r._sortName || r.result.archivo || r.relPath.slice(r.relPath.lastIndexOf('/') + 1);
const naturalCmp = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' }).compare;
const multiAlbum = () => {
  if (state.albums.length > 1) return true;
  let first = null;
  for (const r of state.rows.values()) {
    if (first === null) first = r.album;
    else if (r.album !== first) return true;
  }
  return false;
};

const hasRaf = typeof globalThis.requestAnimationFrame === 'function';
const scheduleFrame = hasRaf ? (cb) => globalThis.requestAnimationFrame(cb) : (cb) => setTimeout(cb, 16);
const cancelFrame = hasRaf ? (id) => globalThis.cancelAnimationFrame(id) : (id) => clearTimeout(id);

let tableFrameId = null;
let controlsFrameId = null;
let rowsDirty = true;
let orderedRows = [];
let lastHeadKey = null;
let filterBtns = null;

function scheduleRenderControls() {
  if (controlsFrameId !== null) return;
  controlsFrameId = scheduleFrame(() => {
    controlsFrameId = null;
    renderControls();
  });
}

function scheduleRenderTable() {
  if (tableFrameId !== null) return;
  tableFrameId = scheduleFrame(() => {
    tableFrameId = null;
    renderTable();
  });
}

function flushRenderTable() {
  if (tableFrameId !== null) {
    cancelFrame(tableFrameId);
    tableFrameId = null;
  }
  if (controlsFrameId !== null) {
    cancelFrame(controlsFrameId);
    controlsFrameId = null;
  }
  renderTable();
}

function selectRow(relPath) {
  const prev = state.selected ? state.rows.get(state.selected) : null;
  if (prev?._tr) prev._tr.className = '';
  state.selected = relPath;
  const next = state.rows.get(relPath);
  if (next?._tr) next._tr.className = 'selected';
  renderInspector();
}

function chip(tone, text, title = '') {
  const s = document.createElement('span');
  s.className = `chip tone-${tone}`; s.textContent = text;
  if (title) s.setAttribute('title', title);
  return s;
}

function isProbablyLosslessPass(e) {
  return !e?.error
    && e?.md5?.estado !== 'mismatch'
    && String(e?.veredicto || '').toUpperCase() === 'PROBABLY LOSSLESS';
}

export function renderFilters() {
  const bar = $('filters');
  if (!bar) return;
  const counts = [0, 0, 0, 0];
  for (const r of state.rows.values()) {
    const e = r.result;
    counts[0] += 1;
    if (matchesFilter(e, 'flagged')) counts[1] += 1;
    if (matchesFilter(e, 'suspicious')) counts[2] += 1;
    if (matchesFilter(e, 'errors')) counts[3] += 1;
  }
  const localizedFilters = getFilters(state.lang);
  if (!filterBtns || bar.children.length !== localizedFilters.length) {
    bar.replaceChildren();
    filterBtns = localizedFilters.map(([key, , tone], idx) => {
      const b = document.createElement('button');
      b.onclick = () => { state.filter = key; flushRenderTable(); };
      bar.append(b);
      return { b, key, tone, idx };
    });
  }
  for (const item of filterBtns) {
    const { b, key, tone, idx } = item;
    const title = localizedFilters[idx][1];
    b.textContent = `${title} (${counts[idx]})`;
    b.className = key === state.filter
      ? `active ${tone === 'accent' ? 'primary' : `tone-${tone}`}`
      : '';
  }
}

export function renderHead(multi) {
  const lang = state.lang;
  const headKey = `${multi ? 1 : 0}:${lang}`;
  if (lastHeadKey === headKey) return;
  lastHeadKey = headKey;
  const head = $('head');
  if (!head) return;
  head.replaceChildren();
  const cols = [
    ...(multi ? [{ label: t(lang, 'table.album'), num: false }] : []),
    { label: t(lang, 'table.track'), num: false },
    { label: t(lang, 'table.verdict'), num: false },
    { label: t(lang, 'table.score'), num: true },
    { label: t(lang, 'table.issues'), num: true },
  ];
  for (const c of cols) {
    const th = document.createElement('th'); th.textContent = c.label;
    if (c.num) th.className = 'num';
    head.append(th);
  }
}

function getRowElement(r, multi) {
  const lang = state.lang;
  if (r._tr && r._trMulti === multi && r._trLang === lang) {
    const wantCls = r.relPath === state.selected ? 'selected' : '';
    if (r._tr.className !== wantCls) r._tr.className = wantCls;
    return r._tr;
  }
  const e = r.result;
  const tr = document.createElement('tr');
  if (r.relPath === state.selected) tr.className = 'selected';
  const cell = (content, cls) => {
    const td = document.createElement('td'); if (cls) td.className = cls;
    td.append(content); tr.append(td);
  };
  if (multi) cell(r.album.split('/').pop());
  cell(rowFile(r));
  const vd = verdictDisplay(e, lang);
  const probTip = isProbablyLosslessPass(e) ? t(lang, 'verdictTip.probablyLossless') : '';
  cell(chip(vd.tone, vd.label, probTip));
  cell(scoreText(e, lang), 'num');
  cell(issueCountText(e, lang), 'num');
  tr.onclick = () => selectRow(r.relPath);
  r._tr = tr;
  r._trMulti = multi;
  r._trLang = lang;
  return tr;
}

export function renderTable() {
  renderFilters();
  const multi = multiAlbum();
  renderHead(multi);
  if (rowsDirty) {
    orderedRows = [...state.rows.values()].sort(
      (a, b) => naturalCmp(a.album, b.album) || naturalCmp(rowFile(a), rowFile(b)) || naturalCmp(a.relPath, b.relPath),
    );
    rowsDirty = false;
  }
  const body = $('rows');
  if (body) {
    const hasFrag = typeof document.createDocumentFragment === 'function';
    const frag = hasFrag ? document.createDocumentFragment() : [];
    let shown = 0;
    for (const r of orderedRows) {
      if (!matchesFilter(r.result, state.filter)) continue;
      shown += 1;
      const tr = getRowElement(r, multi);
      if (hasFrag) frag.append(tr);
      else frag.push(tr);
    }
    if (hasFrag) body.replaceChildren(frag);
    else body.replaceChildren(...frag);
    if ($('empty')) $('empty').hidden = shown > 0;
  }
  const hasRows = state.rows.size > 0;
  if ($('save-album-diag')) $('save-album-diag').disabled = !hasRows;
  if ($('report-album-issue')) $('report-album-issue').disabled = !hasRows;
}

let diagEnginePromise = null;
function getDiagnosticEngine() {
  if (!diagEnginePromise) {
    diagEnginePromise = loadFlacVerifierWasm(new URL('./flac_verifier_wasm.wasm', import.meta.url));
  }
  return diagEnginePromise;
}

let toastTimer = null;
function showWebToast(msg) {
  const el = $('web-toast');
  if (!el) return;
  el.textContent = msg;
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.hidden = true; }, 3200);
}

async function copyWebText(text) {
  const value = String(text || '');
  if (!value) return false;
  try {
    if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
      await navigator.clipboard.writeText(value);
      return true;
    }
  } catch { /* fallback */ }
  try {
    const ta = document.createElement('textarea');
    ta.value = value;
    ta.setAttribute('readonly', '');
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand('copy');
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

function downloadJsonFile(filename, text) {
  const blob = new Blob([`${text}\n`], { type: 'application/json;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function getOrderedAlbumTracks(albumKey) {
  const all = [...state.rows.values()].filter((row) => !albumKey || row.album === albumKey);
  all.sort((a, b) => naturalCmp(a.album, b.album) || naturalCmp(rowFile(a), rowFile(b)));
  return all;
}

async function buildWebDiagnostic(scope, row = null) {
  const engine = await getDiagnosticEngine();
  const selectedRow = row || state.rows.get(state.selected) || [...state.rows.values()][0] || null;
  const targetAlbum = selectedRow ? selectedRow.album : '';
  const albumRows = getOrderedAlbumTracks(multiAlbum() ? targetAlbum : '');
  const tracks = albumRows.map((x) => x.result);
  const albumTitle = (targetAlbum ? targetAlbum.split('/').pop() : '') || state.rootName || '';
  return engine.buildDiagnosticJson({
    scope,
    app_version: '4.4.1',
    platform: 'Web (WASM SIMD128)',
    album_title: albumTitle,
    include_folder_names: true,
    track: scope === 'track' && selectedRow ? selectedRow.result : null,
    tracks,
  });
}

export function closeWebReportModal() {
  if ($('report-modal')) $('report-modal').hidden = true;
  activeReport = null;
}

function renderReportModalContent() {
  if (!activeReport) return;
  const lang = state.lang;
  const { scope, row, res, step1State } = activeReport;
  const isAlbum = scope === 'album';
  if ($('rep-title')) $('rep-title').textContent = t(lang, isAlbum ? 'modal.titleAlbum' : 'modal.titleTrack');
  if ($('rep-sub')) {
    $('rep-sub').textContent = isAlbum
      ? res.suggested_filename
      : (row ? rowFile(row) : res.suggested_filename);
  }

  const statusEl = $('rep-step1-status');
  if (statusEl) {
    if (step1State === 'downloaded') {
      statusEl.textContent = t(lang, 'modal.statusDownloaded', { filename: res.suggested_filename });
      statusEl.hidden = false;
    } else if (step1State === 'copied') {
      statusEl.textContent = t(lang, 'modal.statusCopied');
      statusEl.hidden = false;
    } else {
      statusEl.hidden = true;
      statusEl.textContent = '';
    }
  }

  if (isAlbum) {
    if ($('rep-step1-title')) $('rep-step1-title').textContent = t(lang, 'modal.step1TitleAlbum');
    if ($('rep-step1-desc')) $('rep-step1-desc').textContent = t(lang, 'modal.step1DescAlbum', { filename: res.suggested_filename });
    if ($('rep-step1-btn')) {
      $('rep-step1-btn').textContent = t(lang, 'modal.step1BtnAlbum');
      $('rep-step1-btn').onclick = () => {
        downloadJsonFile(res.suggested_filename, res.json_pretty);
        activeReport.step1State = 'downloaded';
        if (statusEl) {
          statusEl.textContent = t(state.lang, 'modal.statusDownloaded', { filename: res.suggested_filename });
          statusEl.hidden = false;
        }
        showWebToast(t(state.lang, 'toast.downloaded', { filename: res.suggested_filename }));
      };
    }
  } else {
    if ($('rep-step1-title')) $('rep-step1-title').textContent = t(lang, 'modal.step1TitleTrack');
    if ($('rep-step1-desc')) {
      $('rep-step1-desc').textContent = t(
        lang,
        res.json_prefilled ? 'modal.step1DescPrefilled' : 'modal.step1DescCap',
      );
    }
    if ($('rep-step1-btn')) {
      $('rep-step1-btn').textContent = t(lang, 'modal.step1BtnTrack');
      $('rep-step1-btn').onclick = async () => {
        const ok = await copyWebText(res.json_pretty);
        if (ok) {
          activeReport.step1State = 'copied';
          if (statusEl) {
            statusEl.textContent = t(state.lang, 'modal.statusCopied');
            statusEl.hidden = false;
          }
          showWebToast(t(state.lang, 'toast.copiedTrackDiag'));
        }
      };
    }
  }

  if ($('rep-step3-desc')) {
    $('rep-step3-desc').textContent = isAlbum
      ? t(lang, 'modal.step3DescAlbum', { filename: res.suggested_filename })
      : t(lang, res.json_prefilled ? 'modal.step3DescPrefilled' : 'modal.step3DescManual');
  }

  if ($('rep-open-github')) {
    $('rep-open-github').onclick = async () => {
      if (!isAlbum && res.json_pretty) {
        await copyWebText(res.json_pretty);
      }
      window.open(res.issue_url, '_blank', 'noopener,noreferrer');
      showWebToast(t(state.lang, isAlbum ? 'toast.openedGithub' : 'toast.copiedAndOpenedGithub'));
    };
  }
}

export async function openWebReportModal(scope, row = null) {
  try {
    const res = await buildWebDiagnostic(scope, row);
    if (!res || res.error) {
      showWebToast((res && res.error) || t(state.lang, 'toast.buildDiagFailed'));
      return;
    }
    activeReport = { scope, row, res, step1State: null };
    renderReportModalContent();
    if ($('report-modal')) $('report-modal').hidden = false;
  } catch (err) {
    showWebToast(t(state.lang, 'toast.diagExportFailed', { msg: err.message }));
  }
}

export function renderInspector() {
  const panel = $('inspector');
  if (!panel) return;
  const r = state.rows.get(state.selected);
  if (!r) { panel.hidden = true; return; }
  const lang = state.lang;
  const e = r.result;
  panel.hidden = false; panel.replaceChildren();
  const vd = verdictDisplay(e, lang);
  const tone = vd.tone;
  const meta = e.meta || {};
  const md5State = String(e?.md5?.estado || '');

  // 1. Verdict Hero Card
  const hero = document.createElement('div');
  hero.className = 'verdict-card';

  const axisKicker = document.createElement('div');
  axisKicker.className = 'axis-kicker';
  axisKicker.textContent = t(lang, 'inspector.originAxis');

  const head = document.createElement('div');
  head.className = 'head';
  const probPassTip = isProbablyLosslessPass(e) ? t(lang, 'verdictTip.probablyLossless') : '';
  head.append(chip(tone, vd.label, probPassTip));
  const score = document.createElement('span');
  score.className = 'score';
  const rawScore = scoreText(e, lang);
  score.textContent = /^\d+$/.test(rawScore) ? rawScore : '-';
  head.append(score);

  const originSub = document.createElement('div');
  originSub.className = 'origin-sub';
  originSub.dataset.tone = tone;
  originSub.textContent = originAxisLabel(e, lang);

  let passHint = null;
  if (probPassTip) {
    passHint = document.createElement('div');
    passHint.className = 'verdict-pass-hint';
    passHint.textContent = probPassTip;
  }

  const title = document.createElement('h2');
  title.className = 'track-filename';
  title.textContent = rowFile(r);

  const specsStrip = document.createElement('div');
  specsStrip.className = 'specs-strip';
  const addSpec = (label, val, tip = '') => {
    const cell = document.createElement('div');
    cell.className = 'spec-cell';
    if (tip) cell.title = tip;
    const k = document.createElement('span');
    k.className = 'spec-k';
    k.textContent = label;
    const v = document.createElement('span');
    v.className = 'spec-v';
    v.textContent = val;
    cell.append(k, v);
    specsStrip.append(cell);
  };
  addSpec(t(lang, 'inspector.depth'), typeof meta.bits_per_sample === 'number' && meta.bits_per_sample ? fmtDepthMeta(meta, lang) : '-');
  addSpec(t(lang, 'inspector.rate'), typeof meta.sample_rate === 'number' && meta.sample_rate > 0 ? fmtRate(meta.sample_rate, lang) : '-');
  addSpec(t(lang, 'inspector.channels'), typeof meta.canales === 'number' && meta.canales > 0 ? channelsText(meta, lang) : '-');
  addSpec(t(lang, 'inspector.dr'), typeof e.dr === 'number' ? String(e.dr) : '-', t(lang, 'inspector.drTitle'));
  const fmtBadge = containerLabel(e);
  if (fmtBadge) {
    addSpec(t(lang, 'inspector.container'), fmtBadge);
  }

  const integrityRow = document.createElement('div');
  integrityRow.className = 'integrity-row';
  const integrityK = document.createElement('span');
  integrityK.className = 'spec-k';
  integrityK.textContent = t(lang, 'inspector.streamIntegrity');
  const integrityVal = document.createElement('div');
  integrityVal.className = 'integrity-val';
  const integrityStatus = document.createElement('span');
  integrityStatus.className = 'integrity-status';
  integrityStatus.dataset.md5 = md5State;
  integrityStatus.textContent = integrityAxisLabel(e, lang);
  integrityVal.append(integrityStatus);
  if (e?.md5?.calculado) {
    const hashSpan = document.createElement('span');
    hashSpan.className = 'md5-hash';
    hashSpan.textContent = String(e.md5.calculado).slice(0, 8);
    integrityVal.append(hashSpan);
  }
  integrityRow.append(integrityK, integrityVal);

  if (passHint) {
    hero.append(axisKicker, head, originSub, passHint, title, specsStrip, integrityRow);
  } else {
    hero.append(axisKicker, head, originSub, title, specsStrip, integrityRow);
  }
  panel.append(hero);

  // 2. Magma Spectrogram directly below the Verdict Hero Card
  const specSection = document.createElement('div');
  specSection.className = 'spec-section';
  if (r.spec && r.spec.gridBytes) {
    specSection.append(renderSpectrogramCanvas(r.spec));
    const cap = document.createElement('div');
    cap.className = 'spec-caption';
    const nyq = (r.spec.nyquistHz / 1000).toFixed(1);
    const dur = Number.isFinite(r.spec.durationS) ? `${r.spec.durationS.toFixed(1)} s` : '';
    cap.innerHTML = `<span>0-${nyq} kHz · ${r.spec.minDb} ${t(lang, 'inspector.dbTo')} ${r.spec.maxDb} dBFS</span><span>${dur}</span>`;
    specSection.append(cap);
  } else if (r.url) {
    const img = document.createElement('img'); img.src = r.url; img.alt = t(lang, 'inspector.spectrogramAria'); specSection.append(img);
  } else {
    const n = document.createElement('div'); n.className = 'none'; n.textContent = t(lang, 'inspector.noSpectrogram'); specSection.append(n);
  }
  panel.append(specSection);

  // 3. Forensic Evidence bullet list
  const evHead = document.createElement('div');
  evHead.className = 'insp-section-head';
  const evTitle = document.createElement('span');
  evTitle.className = 'insp-section-title';
  evTitle.textContent = t(state.lang, 'inspector.evidence');
  evHead.append(evTitle);

  const evHelp = document.createElement('div');
  evHelp.className = 'ev-micro-help';
  evHelp.textContent = t(lang, 'inspector.evidenceHelp');

  const list = document.createElement('ul'); list.className = 'problems';
  const items = e.error ? [[translateCoreMessage(lang, String(e.error)), isSilenceError(e) ? 'unknown' : 'danger']] : [
    ...(e.problemas || []).map((p) => [translateCoreMessage(lang, String(p)), tone === 'bad' || tone === 'danger' ? 'bad' : 'warn']),
    ...(e.notes || []).map((n) => [translateCoreMessage(lang, String(n)), 'accent']),
  ];
  if (!items.length) {
    const [emptyMsg, emptyDot] = inspectorEmptyState(e, lang);
    const li = document.createElement('li'); li.textContent = emptyMsg;
    li.style.setProperty('--dot', `var(--${emptyDot})`); list.append(li);
  }
  for (const [text, dotTone] of items) {
    const li = document.createElement('li'); li.textContent = text;
    li.style.setProperty('--dot', `var(--${dotTone})`); list.append(li);
  }
  panel.append(evHead, evHelp, list);
  if (typeof e.error === 'string' && /truncated (?:flac|wav|aiff|alac|wavpack) stream/i.test(e.error)) {
    const truncNote = document.createElement('div');
    truncNote.className = 'ev-context-note';
    truncNote.textContent = t(lang, 'inspector.truncatedNote');
    panel.append(truncNote);
  }

  // 4. Clean Telemetry section
  const telHead = document.createElement('div');
  telHead.className = 'insp-section-head';
  const telTitle = document.createElement('span');
  telTitle.className = 'insp-section-title';
  telTitle.textContent = t(state.lang, 'inspector.telemetry');
  telHead.append(telTitle);

  const dl = document.createElement('dl');
  dl.className = 'telemetry-dl';
  const add = (k, v) => {
    const dt = document.createElement('dt'); dt.textContent = k;
    const dd = document.createElement('dd'); dd.textContent = v; dl.append(dt, dd);
  };
  add(t(lang, 'telemetry.ceiling'), ceilingText(e, lang));
  add(t(lang, 'telemetry.cutoff'), cutoffText(e, lang));
  add(t(lang, 'telemetry.lsb'), lsbText(e, lang));
  add(t(lang, 'telemetry.clipping'), clippingText(e, lang));
  add(t(lang, 'telemetry.coherence'), coherenceText(e, lang));
  if (typeof meta.vendor === 'string' && meta.vendor.trim()) {
    add(t(lang, 'telemetry.encoder'), meta.vendor.trim());
  }
  panel.append(telHead, dl);

  // 5. Concise 2-axis caveat note at the bottom
  const caveat = document.createElement('div');
  caveat.className = 'axis-callout';
  if (md5State === 'match' && (tone === 'bad' || tone === 'warn')) {
    caveat.classList.add('is-contrast');
  }
  caveat.textContent = integrityOriginCaveat(e, lang);
  panel.append(caveat);

  // 6. Action buttons
  const actions = document.createElement('div');
  actions.className = 'diag-actions';
  const btnCopy = document.createElement('button');
  btnCopy.type = 'button';
  btnCopy.textContent = t(lang, 'inspector.copyDiag');
  btnCopy.onclick = async () => {
    try {
      const res = await buildWebDiagnostic('track', r);
      const ok = await copyWebText(res.json_pretty);
      showWebToast(t(state.lang, ok ? 'toast.copiedTrackDiag' : 'toast.copyDiagFailed'));
    } catch (err) {
      showWebToast(t(state.lang, 'toast.diagFailed', { msg: err.message }));
    }
  };
  const btnReport = document.createElement('button');
  btnReport.type = 'button';
  btnReport.textContent = t(lang, 'inspector.reportIssue');
  btnReport.onclick = () => openWebReportModal('track', r);
  actions.append(btnCopy, btnReport);
  panel.append(actions);
}

let demoLoading = false;
async function runDemoComparison() {
  if (!SIMD_SUPPORTED) {
    showErrorKey('error.simdUnsupported');
    return;
  }
  if (isBusy() || demoLoading) return;
  demoLoading = true;
  const demoBtn = $('try-demo');
  if (demoBtn) {
    demoBtn.disabled = true;
    demoBtn.textContent = t(state.lang, 'drop.loadingDemo');
  }
  try {
    showError('');
    const fetched = await Promise.all(DEMO_SAMPLES.map(async (sample) => {
      const res = await fetch(sample.url);
      if (!res.ok) {
        throw new Error(`HTTP ${res.status} fetching ${sample.name}`);
      }
      const buf = await res.arrayBuffer();
      const file = new File([buf], sample.name, { type: 'audio/flac', lastModified: 0 });
      return { file, relPath: `CC0 Demo Comparison/${sample.name}` };
    }));
    state.filter = 'all';
    loadEntries(fetched, 'CC0 Demo Comparison', { isDemo: true });
  } catch (err) {
    state.isDemoRun = false;
    showErrorKey('error.demoLoadFailed', { msg: err.message });
  } finally {
    demoLoading = false;
    if (demoBtn) {
      demoBtn.disabled = false;
      demoBtn.textContent = t(state.lang, 'drop.tryDemo');
    }
  }
}

function resetToStart() {
  scheduler?.stop();
  for (const r of state.rows.values()) {
    if (r.url) URL.revokeObjectURL(r.url);
  }
  state.albums = [];
  state.rows = new Map();
  state.warnings = new Map();
  state.selected = null;
  state.isDemoRun = false;
  state.done = 0;
  state.total = 0;
  rowsDirty = true;
  orderedRows = [];
  if ($('demo-callout')) $('demo-callout').hidden = true;
  if ($('results')) $('results').hidden = true;
  if ($('inspector')) $('inspector').hidden = true;
  if ($('start')) $('start').hidden = false;
  showError('');
  setStatus('idle');
}

function translateStaticDom(lang) {
  if (typeof document === 'undefined' || typeof document.querySelectorAll !== 'function') return;
  for (const el of document.querySelectorAll('[data-i18n]')) {
    el.textContent = t(lang, el.dataset.i18n);
  }
  for (const el of document.querySelectorAll('[data-i18n-html]')) {
    el.innerHTML = t(lang, el.dataset.i18nHtml);
  }
  for (const el of document.querySelectorAll('[data-i18n-title]')) {
    el.setAttribute('title', t(lang, el.dataset.i18nTitle));
  }
  for (const el of document.querySelectorAll('[data-i18n-aria]')) {
    el.setAttribute('aria-label', t(lang, el.dataset.i18nAria));
  }
  if (demoLoading && $('try-demo')) {
    $('try-demo').textContent = t(lang, 'drop.loadingDemo');
  }
}

export function applyLanguage(lang, { persist = true } = {}) {
  const next = normalizeLang(lang);
  state.lang = next;
  if (persist) persistLang(next);
  if (typeof document !== 'undefined') {
    if (document.documentElement) document.documentElement.lang = next;
    document.title = t(next, 'doc.title');
  }
  const langSel = $('lang');
  if (langSel && langSel.value !== next) langSel.value = next;
  translateStaticDom(next);
  updateWorkersLabels(next);
  setStatus(state.statusKey);
  renderStartError();
  lastHeadKey = null;
  for (const r of state.rows.values()) {
    r._tr = null;
    r._trMulti = null;
    r._trLang = null;
  }
  renderTable();
  renderWarnings();
  if (state.selected && state.rows.has(state.selected)) {
    renderInspector();
  }
  if ($('report-modal') && !$('report-modal').hidden && activeReport) {
    renderReportModalContent();
  }
  return next;
}

function setTheme(theme) {
  if (typeof document !== 'undefined' && document.documentElement) {
    document.documentElement.dataset.theme = theme;
  }
  if ($('theme-icon')) {
    $('theme-icon').style.setProperty('--src', `url(icons/${theme === 'dark' ? 'sun' : 'moon'}.png)`);
  }
  try { localStorage.setItem('theme', theme); } catch { /* storage unavailable */ }
}

function wire() {
  const host = globalThis.location?.hostname || '';
  const pathname = globalThis.location?.pathname || '';
  const repo = pathname.split('/').filter(Boolean)[0];
  if (host.endsWith('.github.io') && repo && $('source')) {
    $('source').href = `https://github.com/${host.slice(0, -10)}/${repo}`;
  }
  let saved = 'dark';
  try { saved = localStorage.getItem('theme') || 'dark'; } catch { /* storage unavailable */ }
  setTheme(saved);
  if ($('theme')) {
    $('theme').onclick = () => setTheme(document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark');
  }
  if ($('lang')) {
    $('lang').onchange = (ev) => applyLanguage(ev.target.value);
  }
  if ($('analyze')) $('analyze').onclick = analyze;
  if ($('stop')) $('stop').onclick = () => { scheduler?.stop(); flushRenderTable(); setStatus('stopped'); };
  if ($('browse-folder')) $('browse-folder').onclick = () => $('folder-input')?.click();
  if ($('browse-files')) $('browse-files').onclick = () => $('files-input')?.click();
  if ($('save-album-diag')) {
    $('save-album-diag').onclick = async () => {
      try {
        const res = await buildWebDiagnostic('album');
        downloadJsonFile(res.suggested_filename, res.json_pretty);
        showWebToast(t(state.lang, 'toast.downloaded', { filename: res.suggested_filename }));
      } catch (err) {
        showWebToast(t(state.lang, 'toast.albumDiagFailed', { msg: err.message }));
      }
    };
  }
  if ($('report-album-issue')) {
    $('report-album-issue').onclick = () => openWebReportModal('album');
  }
  if ($('rep-close')) $('rep-close').onclick = closeWebReportModal;
  if ($('rep-done')) $('rep-done').onclick = closeWebReportModal;
  if ($('report-modal')) {
    $('report-modal').onclick = (ev) => {
      if (ev.target.id === 'report-modal') closeWebReportModal();
    };
  }
  if ($('rep-copy-email')) {
    $('rep-copy-email').onclick = async () => {
      const ok = await copyWebText('flac-verifier@pm.me');
      showWebToast(t(state.lang, ok ? 'toast.copiedEmail' : 'toast.copyEmailFailed'));
    };
  }
  document.addEventListener('keydown', (ev) => {
    if (ev.key === 'Escape' && $('report-modal') && !$('report-modal').hidden) {
      closeWebReportModal();
    }
  });
  if ($('try-demo')) {
    $('try-demo').onclick = runDemoComparison;
  }
  if ($('demo-cta-own')) {
    $('demo-cta-own').onclick = () => {
      resetToStart();
      $('dropzone')?.focus();
      $('files-input')?.click();
    };
  }
  if ($('dropzone')) {
    $('dropzone').addEventListener('click', (ev) => {
      const pick = ev.target.closest('[data-pick]')?.dataset.pick;
      if (pick === 'files') { $('files-input')?.click(); return; }
      if (pick === 'folder') { $('folder-input')?.click(); return; }
      if (ev.target.closest('button, a, #try-demo, .drop-demo')) return;
      $('folder-input')?.click();
    });
    $('dropzone').addEventListener('keydown', (ev) => {
      if (ev.target.closest('button, a, #try-demo, .drop-demo')) return;
      if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); $('folder-input')?.click(); }
    });
  }
  const fromInput = (ev) => {
    const entries = entriesFromInput(ev.target.files);
    if (entries.length) loadEntries(entries, rootName(entries));
    ev.target.value = '';
  };
  if ($('folder-input')) $('folder-input').onchange = fromInput;
  if ($('files-input')) $('files-input').onchange = fromInput;
  const zone = document.body;
  if (zone) {
    zone.addEventListener('dragover', (ev) => { ev.preventDefault(); $('dropzone')?.classList.add('over'); });
    zone.addEventListener('dragleave', () => $('dropzone')?.classList.remove('over'));
    zone.addEventListener('drop', async (ev) => {
      ev.preventDefault(); $('dropzone')?.classList.remove('over');
      try {
        const entries = await entriesFromDrop(ev.dataTransfer.items);
        loadEntries(entries, rootName(entries));
      } catch (err) {
        showErrorKey('error.dropReadFailed', { msg: err.message });
      }
    });
  }
  setupWorkers();
  applyLanguage(detectInitialLang(), { persist: false });
  if (!SIMD_SUPPORTED) {
    showErrorKey('error.simdUnsupported');
  }
}
if (typeof document !== 'undefined') wire();
