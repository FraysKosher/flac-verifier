// SPDX-License-Identifier: AGPL-3.0-or-later
// Browser UI: intake, scheduling and display only. No analysis logic here.
import { buildAlbums, entriesFromInput, entriesFromDrop } from './intake.js';
import { createScheduler } from './scheduler.js';
import { openCache } from './cache.js';
import {
  supportsWasmSimd128, SIMD_UNSUPPORTED_MESSAGE, loadFlacVerifierWasm,
} from './flac_verifier_wasm.js';
import {
  FILTERS, isSilenceError, verdictDisplay, rowTone,
  scoreText, issueCountText, matchesFilter, fmtDepth, fmtRate,
  channelsText, ceilingText, cutoffText, lsbText, clippingText,
  coherenceText, inspectorEmptyState,
  integrityAxisLabel, originAxisLabel, integrityOriginCaveat,
} from './display.js';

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
  canvas.setAttribute('aria-label', 'Spectrogram');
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

const state = {
  albums: [], dropName: 'Files', rows: new Map(), warnings: new Map(),
  filter: 'all', selected: null, status: 'Idle', done: 0, total: 0, running: false,
  isDemoRun: false,
};
let scheduler = null;
let cache = null;

function setStatus(text) {
  state.status = text;
  const el = $('state');
  el.textContent = text;
  el.dataset.busy = (text === 'Loading engine…' || text === 'Analyzing') ? '1' : '0';
  renderControls();
}
function renderControls() {
  const busy = state.status === 'Loading engine…' || state.status === 'Analyzing';
  $('analyze').disabled = !SIMD_SUPPORTED || busy || !state.albums.length;
  $('stop').disabled = !busy;
  $('progress').textContent = state.total ? `${state.done} / ${state.total}` : '';
}

function showError(text) {
  const p = $('start-error'); p.textContent = text; p.hidden = !text || !$('results').hidden;
  if (text && !$('results').hidden) state.warnings.set('!intake', text);
  else state.warnings.delete('!intake');
  renderWarnings();
}

function loadEntries(entries, dropName, opts = {}) {
  const albums = buildAlbums(entries, dropName);
  if (!albums.length) { showError('No FLAC files found. Choose a folder or .flac files.'); return; }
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
  if (!('serviceWorker' in navigator)) return;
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

function setupWorkers() {
  const sel = $('workers');
  const hw = navigator.hardwareConcurrency || 2;
  for (const n of [1, 2, 3, 4, 6, 8]) sel.add(new Option(String(n), String(n)));
  sel.value = hw <= 2 ? '1' : hw <= 3 ? '2' : hw <= 4 ? '3' : '4';
}

async function analyze() {
  if (!state.albums.length) return;
  if (!SIMD_SUPPORTED) {
    showError(SIMD_UNSUPPORTED_MESSAGE);
    return;
  }
  await swControlled;
  if (scheduler) scheduler.stop();
  try { cache ??= openCache(); } catch { cache = null; }
  state.rows = new Map(); state.warnings = new Map(); state.selected = null;
  state.done = 0; state.total = 0;
  rowsDirty = true;
  orderedRows = [];
  $('start').hidden = true; $('results').hidden = false; $('inspector').hidden = true;
  if ($('demo-callout')) $('demo-callout').hidden = true;
  setStatus('Loading engine…');
  const mode = $('mode').value;
  const seconds = Number($('seconds').value) || 15;
  scheduler = createScheduler({
    workerFactory: () => new Worker(new URL('./worker.js', import.meta.url), { type: 'module' }),
    poolSize: Number($('workers').value) || 2,
    cache,
    onEvent: handleEvent,
    base: '.',
  });
  flushRenderTable();
  scheduler.run(state.albums, { mode, seconds, ignoreCache: $('ignore-cache').checked });
}

function handleEvent(ev) {
  if (ev.type === 'start') { state.total = ev.total; setStatus('Loading engine…'); }
  else if (ev.type === 'track') {
    if (state.status === 'Loading engine…') setStatus('Analyzing');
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
    };
    state.rows.set(ev.relPath, row);
    rowsDirty = true;
    scheduleRenderTable();
    scheduleRenderControls();
    if (state.selected === ev.relPath) renderInspector();
  } else if (ev.type === 'album-warning') {
    state.warnings.set(ev.album, ev.message); renderWarnings();
  } else if (ev.type === 'done') {
    flushRenderTable();
    setStatus('Idle');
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
    setStatus('Idle');
    showFatal(ev.message);
  }
}

function showFatal(message) {
  state.warnings.set('', message); renderWarnings();
}

function renderWarnings() {
  const box = $('warnings'); box.replaceChildren();
  for (const [album, message] of state.warnings) {
    const p = document.createElement('p');
    p.className = 'error';
    p.textContent = album && !album.startsWith('!') ? `${album}: ${message}` : message;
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
let lastHeadMulti = null;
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

function chip(tone, text) {
  const s = document.createElement('span');
  s.className = `chip tone-${tone}`; s.textContent = text; return s;
}

function renderFilters() {
  const bar = $('filters');
  const counts = [0, 0, 0, 0];
  for (const r of state.rows.values()) {
    const e = r.result;
    counts[0] += 1;
    if (matchesFilter(e, 'flagged')) counts[1] += 1;
    if (matchesFilter(e, 'suspicious')) counts[2] += 1;
    if (matchesFilter(e, 'errors')) counts[3] += 1;
  }
  if (!filterBtns || bar.children.length !== FILTERS.length) {
    bar.replaceChildren();
    filterBtns = FILTERS.map(([key, title, tone], idx) => {
      const b = document.createElement('button');
      b.onclick = () => { state.filter = key; flushRenderTable(); };
      bar.append(b);
      return { b, key, title, tone, idx };
    });
  }
  for (const item of filterBtns) {
    const { b, key, title, tone, idx } = item;
    b.textContent = `${title} (${counts[idx]})`;
    b.className = key === state.filter
      ? `active ${tone === 'accent' ? 'primary' : `tone-${tone}`}`
      : '';
  }
}

function renderHead(multi) {
  if (lastHeadMulti === multi) return;
  lastHeadMulti = multi;
  const head = $('head');
  head.replaceChildren();
  const cols = [...(multi ? ['Album'] : []), 'Track', 'Verdict', 'Score', 'Issues'];
  for (const c of cols) {
    const th = document.createElement('th'); th.textContent = c;
    if (c === 'Score' || c === 'Issues') th.className = 'num';
    head.append(th);
  }
}

function getRowElement(r, multi) {
  if (r._tr && r._trMulti === multi) {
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
  const vd = verdictDisplay(e);
  cell(chip(vd.tone, vd.label));
  cell(scoreText(e), 'num');
  cell(issueCountText(e), 'num');
  tr.onclick = () => selectRow(r.relPath);
  r._tr = tr;
  r._trMulti = multi;
  return tr;
}

function renderTable() {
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
  $('empty').hidden = shown > 0;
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
    app_version: '4.2.2',
    platform: 'Web (WASM SIMD128)',
    album_title: albumTitle,
    include_folder_names: true,
    track: scope === 'track' && selectedRow ? selectedRow.result : null,
    tracks,
  });
}

function closeWebReportModal() {
  if ($('report-modal')) $('report-modal').hidden = true;
}

async function openWebReportModal(scope, row = null) {
  try {
    const res = await buildWebDiagnostic(scope, row);
    if (!res || res.error) {
      showWebToast((res && res.error) || 'Could not build diagnostic JSON');
      return;
    }
    const isAlbum = scope === 'album';
    $('rep-title').textContent = isAlbum ? 'Report Album Issue' : 'Report Verdict Issue';
    $('rep-sub').textContent = isAlbum
      ? res.suggested_filename
      : (row ? rowFile(row) : res.suggested_filename);

    const statusEl = $('rep-step1-status');
    statusEl.hidden = true;
    statusEl.textContent = '';

    if (isAlbum) {
      $('rep-step1-title').textContent = 'Save Album Diagnostic JSON';
      $('rep-step1-desc').textContent = `Download "${res.suggested_filename}" and drag and drop it directly into the GitHub issue.`;
      $('rep-step1-btn').textContent = 'Save Album Diagnostic JSON';
      $('rep-step1-btn').onclick = () => {
        downloadJsonFile(res.suggested_filename, res.json_pretty);
        statusEl.textContent = `Downloaded ${res.suggested_filename}`;
        statusEl.hidden = false;
        showWebToast(`Downloaded ${res.suggested_filename}`);
      };
    } else {
      $('rep-step1-title').textContent = 'Copy Track Diagnostic JSON';
      $('rep-step1-desc').textContent = res.json_prefilled
        ? 'The GitHub form will auto-fill this track JSON. You can also copy it now as a backup.'
        : 'This track JSON exceeds the URL prefill cap. Copy it now so you can paste it into the GitHub form.';
      $('rep-step1-btn').textContent = 'Copy Diagnostic JSON';
      $('rep-step1-btn').onclick = async () => {
        const ok = await copyWebText(res.json_pretty);
        if (ok) {
          statusEl.textContent = 'Copied to clipboard';
          statusEl.hidden = false;
          showWebToast('Copied sanitized Track Diagnostic JSON');
        }
      };
    }

    $('rep-step3-desc').textContent = isAlbum
      ? `Opens the pre-filled GitHub Issue Form. Drag and drop "${res.suggested_filename}" into the form.`
      : (res.json_prefilled
        ? 'Copies Track Diagnostic JSON to your clipboard as backup and opens the pre-filled GitHub Issue Form.'
        : 'Copies Track Diagnostic JSON to your clipboard and opens the GitHub Issue Form so you can paste it.');

    $('rep-open-github').onclick = async () => {
      if (!isAlbum && res.json_pretty) {
        await copyWebText(res.json_pretty);
      }
      window.open(res.issue_url, '_blank', 'noopener,noreferrer');
      showWebToast(
        isAlbum
          ? 'Opened GitHub Issue Form in a new tab'
          : 'Diagnostic JSON copied and GitHub Issue Form opened',
      );
    };

    $('report-modal').hidden = false;
  } catch (err) {
    showWebToast(`Diagnostic export failed: ${err.message}`);
  }
}

function renderInspector() {
  const panel = $('inspector');
  const r = state.rows.get(state.selected);
  if (!r) { panel.hidden = true; return; }
  const e = r.result;
  panel.hidden = false; panel.replaceChildren();
  const vd = verdictDisplay(e);
  const tone = vd.tone;
  const meta = e.meta || {};
  const md5State = String(e?.md5?.estado || '');

  // 1. Verdict Hero Card
  const hero = document.createElement('div');
  hero.className = 'verdict-card';

  const axisKicker = document.createElement('div');
  axisKicker.className = 'axis-kicker';
  axisKicker.textContent = 'Origin Analysis';

  const head = document.createElement('div');
  head.className = 'head';
  head.append(chip(tone, vd.label));
  const score = document.createElement('span');
  score.className = 'score';
  const rawScore = scoreText(e);
  score.textContent = /^\d+$/.test(rawScore) ? rawScore : '-';
  head.append(score);

  const originSub = document.createElement('div');
  originSub.className = 'origin-sub';
  originSub.dataset.tone = tone;
  originSub.textContent = originAxisLabel(e);

  const title = document.createElement('h2');
  title.className = 'track-filename';
  title.textContent = rowFile(r);

  const specsStrip = document.createElement('div');
  specsStrip.className = 'specs-strip';
  const addSpec = (label, val) => {
    const cell = document.createElement('div');
    cell.className = 'spec-cell';
    const k = document.createElement('span');
    k.className = 'spec-k';
    k.textContent = label;
    const v = document.createElement('span');
    v.className = 'spec-v';
    v.textContent = val;
    cell.append(k, v);
    specsStrip.append(cell);
  };
  addSpec('Depth', typeof meta.bits_per_sample === 'number' && meta.bits_per_sample ? fmtDepth(meta.bits_per_sample) : '-');
  addSpec('Rate', typeof meta.sample_rate === 'number' && meta.sample_rate > 0 ? fmtRate(meta.sample_rate) : '-');
  addSpec('Channels', typeof meta.canales === 'number' && meta.canales > 0 ? channelsText(meta) : '-');
  addSpec('DR', typeof e.dr === 'number' ? String(e.dr) : '-');

  const integrityRow = document.createElement('div');
  integrityRow.className = 'integrity-row';
  const integrityK = document.createElement('span');
  integrityK.className = 'spec-k';
  integrityK.textContent = 'Stream Integrity (MD5)';
  const integrityVal = document.createElement('div');
  integrityVal.className = 'integrity-val';
  const integrityStatus = document.createElement('span');
  integrityStatus.className = 'integrity-status';
  integrityStatus.dataset.md5 = md5State;
  integrityStatus.textContent = integrityAxisLabel(e);
  integrityVal.append(integrityStatus);
  if (e?.md5?.calculado) {
    const hashSpan = document.createElement('span');
    hashSpan.className = 'md5-hash';
    hashSpan.textContent = String(e.md5.calculado).slice(0, 8);
    integrityVal.append(hashSpan);
  }
  integrityRow.append(integrityK, integrityVal);

  hero.append(axisKicker, head, originSub, title, specsStrip, integrityRow);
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
    cap.innerHTML = `<span>0-${nyq} kHz · ${r.spec.minDb} to ${r.spec.maxDb} dBFS</span><span>${dur}</span>`;
    specSection.append(cap);
  } else if (r.url) {
    const img = document.createElement('img'); img.src = r.url; img.alt = 'Spectrogram'; specSection.append(img);
  } else {
    const n = document.createElement('div'); n.className = 'none'; n.textContent = 'No spectrogram'; specSection.append(n);
  }
  panel.append(specSection);

  // 3. Forensic Evidence bullet list
  const evHead = document.createElement('div');
  evHead.className = 'insp-section-head';
  const evTitle = document.createElement('span');
  evTitle.className = 'insp-section-title';
  evTitle.textContent = 'Forensic Evidence';
  evHead.append(evTitle);

  const list = document.createElement('ul'); list.className = 'problems';
  const items = e.error ? [[String(e.error), isSilenceError(e) ? 'unknown' : 'danger']] : [
    ...(e.problemas || []).map((p) => [String(p), tone === 'bad' || tone === 'danger' ? 'bad' : 'warn']),
    ...(e.notes || []).map((n) => [String(n), 'accent']),
  ];
  if (!items.length) {
    const [emptyMsg, emptyDot] = inspectorEmptyState(e);
    const li = document.createElement('li'); li.textContent = emptyMsg;
    li.style.setProperty('--dot', `var(--${emptyDot})`); list.append(li);
  }
  for (const [text, t] of items) {
    const li = document.createElement('li'); li.textContent = text;
    li.style.setProperty('--dot', `var(--${t})`); list.append(li);
  }
  panel.append(evHead, list);

  // 4. Clean Telemetry section
  const telHead = document.createElement('div');
  telHead.className = 'insp-section-head';
  const telTitle = document.createElement('span');
  telTitle.className = 'insp-section-title';
  telTitle.textContent = 'Telemetry';
  telHead.append(telTitle);

  const dl = document.createElement('dl');
  dl.className = 'telemetry-dl';
  const add = (k, v) => {
    const dt = document.createElement('dt'); dt.textContent = k;
    const dd = document.createElement('dd'); dd.textContent = v; dl.append(dt, dd);
  };
  add('Ceiling', ceilingText(e));
  add('Cut-off', cutoffText(e));
  add('LSB', lsbText(e));
  add('Clipping', clippingText(e));
  add('Coherence', coherenceText(e));
  panel.append(telHead, dl);

  // 5. Concise 2-axis caveat note at the bottom
  const caveat = document.createElement('div');
  caveat.className = 'axis-callout';
  if (md5State === 'match' && (tone === 'bad' || tone === 'warn')) {
    caveat.classList.add('is-contrast');
  }
  caveat.textContent = integrityOriginCaveat(e);
  panel.append(caveat);

  // 6. Action buttons
  const actions = document.createElement('div');
  actions.className = 'diag-actions';
  const btnCopy = document.createElement('button');
  btnCopy.type = 'button';
  btnCopy.textContent = 'Copy Diagnostic JSON';
  btnCopy.onclick = async () => {
    try {
      const res = await buildWebDiagnostic('track', r);
      const ok = await copyWebText(res.json_pretty);
      showWebToast(ok ? 'Copied sanitized Track Diagnostic JSON' : 'Could not copy Diagnostic JSON');
    } catch (err) {
      showWebToast(`Diagnostic JSON failed: ${err.message}`);
    }
  };
  const btnReport = document.createElement('button');
  btnReport.type = 'button';
  btnReport.textContent = 'Report Verdict Issue...';
  btnReport.onclick = () => openWebReportModal('track', r);
  actions.append(btnCopy, btnReport);
  panel.append(actions);
}

let demoLoading = false;
async function runDemoComparison() {
  if (!SIMD_SUPPORTED) {
    showError(SIMD_UNSUPPORTED_MESSAGE);
    return;
  }
  const busy = state.status === 'Loading engine…' || state.status === 'Analyzing';
  if (busy || demoLoading) return;
  demoLoading = true;
  const demoBtn = $('try-demo');
  const prevBtnText = demoBtn ? demoBtn.textContent : 'Try an example';
  if (demoBtn) {
    demoBtn.disabled = true;
    demoBtn.textContent = 'Loading demo tracks...';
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
    showError(`Could not load the demo tracks (${err.message}). If you are offline, choose your own local FLAC files.`);
  } finally {
    demoLoading = false;
    if (demoBtn) {
      demoBtn.disabled = false;
      demoBtn.textContent = prevBtnText;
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
  $('results').hidden = true;
  $('inspector').hidden = true;
  $('start').hidden = false;
  showError('');
  setStatus('Idle');
}

function setTheme(theme) {
  document.documentElement.dataset.theme = theme;
  $('theme-icon').style.setProperty('--src', `url(icons/${theme === 'dark' ? 'sun' : 'moon'}.png)`);
  try { localStorage.setItem('theme', theme); } catch { /* storage unavailable */ }
}

function wire() {
  const host = location.hostname;
  const repo = location.pathname.split('/').filter(Boolean)[0];
  if (host.endsWith('.github.io') && repo) {
    $('source').href = `https://github.com/${host.slice(0, -10)}/${repo}`;
  }
  let saved = 'dark';
  try { saved = localStorage.getItem('theme') || 'dark'; } catch { /* storage unavailable */ }
  setTheme(saved);
  $('theme').onclick = () => setTheme(document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark');
  $('mode').onchange = () => { $('seconds-row').hidden = $('mode').value !== 'seconds'; };
  $('analyze').onclick = analyze;
  $('stop').onclick = () => { scheduler?.stop(); flushRenderTable(); setStatus('Stopped'); };
  $('browse-folder').onclick = () => $('folder-input').click();
  $('browse-files').onclick = () => $('files-input').click();
  if ($('save-album-diag')) {
    $('save-album-diag').onclick = async () => {
      try {
        const res = await buildWebDiagnostic('album');
        downloadJsonFile(res.suggested_filename, res.json_pretty);
        showWebToast(`Downloaded ${res.suggested_filename}`);
      } catch (err) {
        showWebToast(`Album Diagnostic export failed: ${err.message}`);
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
      showWebToast(ok ? 'Copied flac-verifier@pm.me' : 'Could not copy email');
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
  $('dropzone').addEventListener('click', (ev) => {
    const pick = ev.target.closest('[data-pick]')?.dataset.pick;
    if (pick === 'files') { $('files-input').click(); return; }
    if (pick === 'folder') { $('folder-input').click(); return; }
    if (ev.target.closest('button, a, #try-demo, .drop-demo')) return;
    $('folder-input').click();
  });
  $('dropzone').addEventListener('keydown', (ev) => {
    if (ev.target.closest('button, a, #try-demo, .drop-demo')) return;
    if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); $('folder-input').click(); }
  });
  const fromInput = (ev) => {
    const entries = entriesFromInput(ev.target.files);
    if (entries.length) loadEntries(entries, rootName(entries));
    ev.target.value = '';
  };
  $('folder-input').onchange = fromInput; $('files-input').onchange = fromInput;
  const zone = document.body;
  zone.addEventListener('dragover', (ev) => { ev.preventDefault(); $('dropzone').classList.add('over'); });
  zone.addEventListener('dragleave', () => $('dropzone').classList.remove('over'));
  zone.addEventListener('drop', async (ev) => {
    ev.preventDefault(); $('dropzone').classList.remove('over');
    try {
      const entries = await entriesFromDrop(ev.dataTransfer.items);
      loadEntries(entries, rootName(entries));
    } catch (err) {
      showError(`Could not read the dropped items: ${err.message}. Try Browse folder.`);
    }
  });
  setupWorkers(); renderControls(); flushRenderTable();
  if (!SIMD_SUPPORTED) {
    showError(SIMD_UNSUPPORTED_MESSAGE);
  }
}
wire();
