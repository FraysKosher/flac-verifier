// SPDX-License-Identifier: AGPL-3.0-or-later
// Browser UI: intake, scheduling and display only. No analysis logic here.
import { buildAlbums, entriesFromInput, entriesFromDrop } from './intake.js';
import { createScheduler } from './scheduler.js';
import { openCache } from './cache.js';
import { supportsWasmSimd128, SIMD_UNSUPPORTED_MESSAGE } from './flac_verifier_wasm.js';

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
}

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
    const img = ctx.createImageData(w, h);
    const dst = img.data;
    // Grid row 0 is DC (bottom), row h-1 is Nyquist (top) -> flip vertically for standard spectrogram view.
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
    ctx.putImageData(img, 0, 0);
  }
  return canvas;
}

const SIMD_SUPPORTED = supportsWasmSimd128();

// Display tables transcribed from gui.py.
const VERDICT_TONES = {
  'GENUINE LOSSLESS': 'ok', 'PROBABLY LOSSLESS': 'warn', SUSPICIOUS: 'warn',
  'PROBABLE UPSCALE': 'bad', indeterminate: 'unknown',
};
const FILTERS = [['all', 'All', 'accent'], ['flagged', 'Flagged', 'bad'],
  ['suspicious', 'Suspicious', 'warn'], ['errors', 'Errors', 'danger']];
const CUTOFF_LABELS = { no_cutoff: 'no cut-off', near_nyquist_cutoff: 'near Nyquist', far_cutoff: 'far cut-off' };
const MD5_LABELS = { match: 'verified', mismatch: 'mismatch', absent: 'absent', unverifiable: 'unverifiable' };
const LSBS = ['active', 'partial', 'empty', 'indeterminate'];

const isFailed = (e) => Boolean(e.error) || !e.veredicto || (e.md5 && e.md5.estado === 'mismatch');
function matchesFilter(e, mode) {
  if (mode === 'all') return true;
  if (mode === 'errors') return isFailed(e);
  if (isFailed(e)) return false;
  if (mode === 'flagged') return e.veredicto === 'PROBABLE UPSCALE';
  return e.veredicto === 'SUSPICIOUS';
}
const fmtDepth = (b) => (typeof b === 'number' && b ? `${b} bit` : '—');
const fmtRate = (r) => (typeof r !== 'number' || r <= 0 ? '—'
  : r % 1000 === 0 ? `${r / 1000} kHz` : `${(r / 1000).toFixed(1)} kHz`);
function cutoffText(e) {
  const s = e.esp;
  if (!s || !Object.keys(s).length) return '—';
  if (s.error) return 'not analyzed';
  if (!s.corte_detectado) return 'no cut-off';
  const cat = CUTOFF_LABELS[s.clase_corte] || 'cut-off';
  return s.frecuencia_corte ? `${cat} · ${(s.frecuencia_corte / 1000).toFixed(1)} kHz` : cat;
}
function lsbText(e) {
  const b = e.bdi;
  if (!b || !Object.keys(b).length) return '—';
  if (!b.aplica) return 'not applicable';
  return LSBS.includes(b.lsbs) ? b.lsbs : '—';
}
function clippingText(e) {
  const c = e.clip;
  if (!c || !Object.keys(c).length) return '—';
  const runs = c.runs_clip || 0;
  return c.hay_clipping || runs ? `${runs} run(s) at full scale` : 'no clipping';
}
function md5Detail(e) {
  const m = e.md5;
  if (!m || !Object.keys(m).length) return '—';
  const state = MD5_LABELS[m.estado] || '—';
  return m.calculado ? `${state} · ${String(m.calculado).slice(0, 8)}…` : state;
}

const state = {
  albums: [], dropName: 'Files', rows: new Map(), warnings: new Map(),
  filter: 'all', selected: null, status: 'Idle', done: 0, total: 0, running: false,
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

function loadEntries(entries, dropName) {
  const albums = buildAlbums(entries, dropName);
  if (!albums.length) { showError('No FLAC files found. Choose a folder or .flac files.'); return; }
  showError('');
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
  sel.value = hw <= 2 ? '1' : '2';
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
  $('start').hidden = true; $('results').hidden = false; $('inspector').hidden = true;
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
  renderTable();
  scheduler.run(state.albums, { mode, seconds, ignoreCache: $('ignore-cache').checked });
}

function handleEvent(ev) {
  if (ev.type === 'start') { state.total = ev.total; setStatus('Loading engine…'); }
  else if (ev.type === 'track') {
    if (state.status === 'Loading engine…') setStatus('Analyzing');
    state.done += 1;
    const old = state.rows.get(ev.relPath);
    if (old?.url) URL.revokeObjectURL(old.url);
    state.rows.set(ev.relPath, {
      album: ev.album, relPath: ev.relPath, result: ev.result,
      url: ev.png ? URL.createObjectURL(new Blob([ev.png], { type: 'image/png' })) : null,
      spec: ev.spec || null,
      coherenceFailed: Boolean(ev.coherence_failed),
    });
    renderTable(); renderControls();
    if (state.selected === ev.relPath) renderInspector();
  } else if (ev.type === 'album-warning') {
    state.warnings.set(ev.album, ev.message); renderWarnings();
  } else if (ev.type === 'done') { setStatus('Idle'); }
  else if (ev.type === 'fatal') { scheduler.stop(); setStatus('Idle'); showFatal(ev.message); }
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

const rowFile = (r) => r.result.archivo || r.relPath.slice(r.relPath.lastIndexOf('/') + 1);
const naturalCmp = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' }).compare;
const multiAlbum = () => new Set([...state.rows.values()].map((r) => r.album)).size > 1
  || state.albums.length > 1;

function chip(tone, text) {
  const s = document.createElement('span');
  s.className = `chip tone-${tone}`; s.textContent = text; return s;
}
function rowTone(e) {
  return e.error || !e.veredicto ? 'danger' : (VERDICT_TONES[e.veredicto] || 'unknown');
}

function renderFilters() {
  const bar = $('filters'); bar.replaceChildren();
  const all = [...state.rows.values()].map((r) => r.result);
  for (const [key, title, tone] of FILTERS) {
    const b = document.createElement('button');
    b.textContent = `${title} (${all.filter((e) => matchesFilter(e, key)).length})`;
    if (key === state.filter) { b.classList.add('active', tone === 'accent' ? 'primary' : `tone-${tone}`); }
    b.onclick = () => { state.filter = key; renderTable(); };
    bar.append(b);
  }
}

function renderTable() {
  renderFilters();
  const multi = multiAlbum();
  const head = $('head'); head.replaceChildren();
  const cols = [...(multi ? ['Album'] : []), 'Track', 'Verdict', 'Score', 'Issues'];
  for (const c of cols) {
    const th = document.createElement('th'); th.textContent = c;
    if (c === 'Score' || c === 'Issues') th.className = 'num';
    head.append(th);
  }
  const body = $('rows'); body.replaceChildren();
  let shown = 0;
  const ordered = [...state.rows.values()].sort(
    (a, b) => naturalCmp(a.album, b.album) || naturalCmp(rowFile(a), rowFile(b)) || naturalCmp(a.relPath, b.relPath),
  );
  for (const r of ordered) {
    const e = r.result;
    if (!matchesFilter(e, state.filter)) continue;
    shown += 1;
    const tr = document.createElement('tr');
    if (r.relPath === state.selected) tr.className = 'selected';
    const cell = (content, cls) => {
      const td = document.createElement('td'); if (cls) td.className = cls;
      td.append(content); tr.append(td);
    };
    if (multi) cell(r.album.split('/').pop());
    cell(rowFile(r));
    cell(chip(rowTone(e), e.error || !e.veredicto ? 'ERROR' : e.veredicto.toUpperCase()));
    cell(typeof e.score === 'number' ? String(Math.round(e.score * 100)) : '—', 'num');
    cell(String(e.error ? 1 : (e.problemas || []).length), 'num');
    tr.onclick = () => { state.selected = r.relPath; renderTable(); renderInspector(); };
    body.append(tr);
  }
  $('empty').hidden = shown > 0;
}

function renderInspector() {
  const panel = $('inspector');
  const r = state.rows.get(state.selected);
  if (!r) { panel.hidden = true; return; }
  const e = r.result;
  panel.hidden = false; panel.replaceChildren();
  const tone = rowTone(e);
  const failed = e.error || !e.veredicto;
  const head = document.createElement('div'); head.className = 'head';
  head.append(chip(tone, failed ? 'ERROR' : e.veredicto.toUpperCase()));
  const score = document.createElement('span'); score.className = 'score';
  score.textContent = typeof e.score === 'number' ? String(Math.round(e.score * 100)) : '—';
  head.append(score);
  const title = document.createElement('h2'); title.textContent = rowFile(r);
  const meta = e.meta || {};
  const dl = document.createElement('dl');
  const add = (k, v) => {
    const dt = document.createElement('dt'); dt.textContent = k;
    const dd = document.createElement('dd'); dd.textContent = v; dl.append(dt, dd);
  };
  add('Depth', fmtDepth(meta.bits_per_sample)); add('Rate', fmtRate(meta.sample_rate));
  add('DR', typeof e.dr === 'number' ? String(e.dr) : '—');
  add('MD5', MD5_LABELS[(e.md5 || {}).estado] || '—');
  add('Cut-off', cutoffText(e)); add('LSB', lsbText(e));
  add('Clipping', clippingText(e)); add('MD5 detail', md5Detail(e));
  const list = document.createElement('ul'); list.className = 'problems';
  const items = e.error ? [[String(e.error), 'danger']] : [
    ...(e.problemas || []).map((p) => [String(p), tone === 'bad' ? 'bad' : 'warn']),
    ...(e.notes || []).map((n) => [String(n), 'accent']),
  ];
  if (!items.length) { const li = document.createElement('li'); li.textContent = 'No anomalies detected'; li.style.setProperty('--dot', 'var(--ok)'); list.append(li); }
  for (const [text, t] of items) {
    const li = document.createElement('li'); li.textContent = text;
    li.style.setProperty('--dot', `var(--${t})`); list.append(li);
  }
  panel.append(head, title, dl, list);
  if (r.spec && r.spec.gridBytes) {
    panel.append(renderSpectrogramCanvas(r.spec));
    const cap = document.createElement('div');
    cap.className = 'spec-caption';
    const nyq = (r.spec.nyquistHz / 1000).toFixed(1);
    const dur = Number.isFinite(r.spec.durationS) ? `${r.spec.durationS.toFixed(1)} s` : '';
    cap.innerHTML = `<span>0–${nyq} kHz · ${r.spec.minDb} to ${r.spec.maxDb} dBFS</span><span>${dur}</span>`;
    panel.append(cap);
  } else if (r.url) {
    const img = document.createElement('img'); img.src = r.url; img.alt = 'Spectrogram'; panel.append(img);
  } else {
    const n = document.createElement('div'); n.className = 'none'; n.textContent = 'No spectrogram'; panel.append(n);
  }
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
  $('stop').onclick = () => { scheduler?.stop(); setStatus('Stopped'); };
  $('browse-folder').onclick = () => $('folder-input').click();
  $('browse-files').onclick = () => $('files-input').click();
  $('dropzone').addEventListener('click', (ev) => {
    const pick = ev.target.closest('[data-pick]')?.dataset.pick;
    if (pick === 'files') { $('files-input').click(); return; }
    $('folder-input').click();
  });
  $('dropzone').addEventListener('keydown', (ev) => {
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
  setupWorkers(); renderControls(); renderTable();
  if (!SIMD_SUPPORTED) {
    showError(SIMD_UNSUPPORTED_MESSAGE);
  }
}
wire();
