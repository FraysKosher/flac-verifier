import { renderCoverHTML, attachCoverFallbacks } from "./covers.js";
import { renderInteractiveSpectrogram } from "./spectrogram.js";
import {
  DEFAULT_LANG,
  detectInitialLang,
  normalizeLang,
  persistLang,
  t,
  translateAxis,
  translateCoherenceSummary,
  translateCoreEvidence,
  translateMd5Status,
  translatePrimaryFinding,
  translateTechGlossaryTerm,
  translateVerdict,
} from "./i18n.js";

const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => Array.from(document.querySelectorAll(sel));

const ROW_HEIGHT = 44;
const OVERSCAN = 14;

const TECH_TERMS = [
  "DR",
  "MDCT-2048",
  "MDCT-1024",
  "MDCT-512",
  "CELT-960",
  "PQMF-576",
  "PQMF-32",
  "SBR",
  "EnCodec",
  "sfb21",
  "AccurateRip",
  "DoP",
  "Nyquist",
  "Brickwall",
  "LSB",
  "DSD",
  "MD5",
  "Spectral folding",
];

const TECH_TERM_RE = new RegExp(
  `\\b(${TECH_TERMS.map((k) => k.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|")})\\b`,
  "g"
);

const VIEW_TITLE_KEYS = {
  albums: "view.albums",
  tracks: "view.tracks",
  needs_review: "view.needs_review",
  drop: "view.drop",
  lossy: "view.lossy",
  hires_upscaled: "view.hires_upscaled",
  fake_24bit: "view.fake_24bit",
  ai_neural: "view.ai_neural",
  corrupt_md5: "view.corrupt_md5",
  nonstandard_wrapper: "view.nonstandard_wrapper",
  reviewed: "view.reviewed",
};

const state = {
  appVersion: "4.4.1",
  engineVersion: "18.0",
  portable: false,
  theme: "dark",
  lang: DEFAULT_LANG,
  cpuCount: 8,
  settings: {
    theme: "dark",
    language: DEFAULT_LANG,
    startup_view: "auto",
    workers: 0,
    pdf_dest_mode: "album",
    custom_pdf_dir: "",
    quick_drop_pdf: false,
    offline_mode: false,
    albums_view: "grid",
    albums_sort: "artist",
    albums_sort_desc: false,
    library_pdf: false,
    library_no_cache: false,
    report_include_drive_path: false,
    report_include_folder_names: true,
  },
  counts: {
    albums: 0, missing_albums: 0, tracks: 0, genuine: 0, suspicious: 0, flagged: 0,
    needs_review: 0, reviewed: 0, corrupt_md5: 0, nonstandard_wrapper: 0,
    lossy: 0, hires_upscaled: 0, fake_24bit: 0, ai_neural: 0,
  },
  roots: [],
  outdated: { total_outdated: 0, flagged_outdated: 0, versions: [] },
  bannerDismissed: false,
  libraryStatus: {
    state: "idle", paused: false, queued_albums: 0,
    total_albums: 0, done_albums: 0,
    tracks_done: 0, tracks_total: 0, progress_pct: 0,
    current_album: "",
    current_album_path: "", current_track_file: "",
    current_track_index: 0, current_track_total: 0,
    active_workers: 0, up_next: [],
  },
  libraryScanStopped: false,
  updateInfo: null,

  // Navigation & filter state
  view: "albums",       // albums | album_detail | tracks | needs_review | drop
  albumsView: "grid",   // grid | list
  albumsSort: "artist", // artist | title | flagged | issue_pct | year | format | tracks | recent
  albumsSortDesc: false,
  albumId: null,
  lastOpenedAlbumId: null,
  albumsReturnState: null,
  smartFilter: null,    // lossy | hires_upscaled | fake_24bit | ai_neural | corrupt_md5 | reviewed
  rootFilter: null,     // root_id
  pill: "all",          // all | ok | warn | bad
  search: "",
  sortKey: "num",
  sortDesc: false,
  userSortedAlbum: false,

  // Add Library Folder modal draft
  addRootDraft: {
    path: "",
    workers: 0,
    pdf: false,
    pdf_dest_mode: "album",
    custom_pdf_dir: "",
    no_cache: false,
  },

  // Active data cache
  albums: [],
  activeAlbum: null,
  albumPdfPaths: new Map(), // album_id -> existing PDF path (or null when invalidated/removed)
  tracks: [],
  pillCounts: { all: 0, ok: 0, warn: 0, bad: 0 },

  // Inspector & Lightbox state
  selectedTrack: null,      // full track object (library or quick-drop)
  specZoom: "full",
  specOverlay: true,
  specCache: new Map(),     // file_path -> spectrogram response
  specRequestSeq: 0,
  lightboxSpecData: null,

  // Quick Drop state
  dropRunning: false,
  dropPdfGenerating: false,
  dropTarget: "",
  dropTotalAlbums: 0,
  dropCurrentAlbumIdx: 0,
  dropResults: [],          // normalized track-like objects from live NDJSON
  dropPdfs: [],
  dropPdf: false,
  dropPdfDest: "album",
  dropCustomPdfDir: "",
  dropIgnoreCache: false,
  dropWorkers: 0,
  recentQuickDrops: [],

  // Command palette
  cmdItems: [],
  cmdActiveIdx: 0,

  // Album context menu, multi-select & removal confirmation
  ctxMenuAlbumId: null,
  pendingRemoveAlbum: null,
  pendingRemoveAlbums: [],
  albumSelectMode: false,
  selectedAlbumIds: new Set(),
  lastSelectedAlbumIdx: -1,

  // Browser-style Back / Forward navigation history (mouse side buttons + Alt+Arrows)
  navHistory: [],
  navIndex: -1,
  navRestoring: false,
  lightboxNavSeq: 0,

  // Track multi-selection & context menu
  trackSelectMode: false,
  selectedTrackIds: new Set(),
  lastClickedTrackId: null,
  ctxMenuTrackIds: [],
  trackSelectionRev: 0,
};

let searchTimer = null;
let cmdSearchTimer = null;
let cmdSearchSeq = 0;
let specPrefetchTimer = null;
let virtualBound = null;
let repaintTrackTable = null;
let dragDepth = 0;
let footerRafId = null;
let libRefreshRafId = null;
let libRefreshInFlight = false;
let libRefreshNeedsFollowup = false;
let libTerminalEvent = null;
let dropRafId = null;
let dropResultsDirty = false;

function api() {
  return window.pywebview && window.pywebview.api ? window.pywebview.api : null;
}

function esc(val) {
  return String(val ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function formatRateCompact(sr) {
  const n = Number(sr);
  if (!n) return "—";
  return n % 1000 ? `${(n / 1000).toFixed(1)}k` : `${Math.round(n / 1000)}k`;
}

function formatRateFull(sr) {
  const n = Number(sr);
  if (!n) return "—";
  return n % 1000 ? `${(n / 1000).toFixed(1)} kHz` : `${Math.round(n / 1000)} kHz`;
}

function formatAlbumFormat(bits, sr) {
  if (!bits && !sr) return "FLAC";
  const b = bits ? `${bits}` : "?";
  const r = sr ? (sr % 1000 ? (sr / 1000).toFixed(1) : `${Math.round(sr / 1000)}`) : "?";
  return `${b} / ${r}`;
}

function shortVerdictLabel(tr) {
  return translateVerdict(state.lang, tr?.verdict, true, Boolean(tr?.reviewed));
}

function integrityAxisLabel(md5Status) {
  return translateMd5Status(state.lang, md5Status);
}

function originAxisLabel(tr) {
  return translateAxis(state.lang, "origin", tr?.verdict);
}

function isMd5OkWithOriginFlag(tr) {
  const md5 = String(tr?.md5_status || "");
  const v = String(tr?.verdict || "").toUpperCase();
  const cls = String(tr?.verdict_class || "neutral");
  return (
    md5 === "match" &&
    (v === "PROBABLE UPSCALE" ||
      v === "SUSPICIOUS" ||
      ((cls === "bad" || cls === "warn") && v !== "ERROR" && v !== "CORRUPT MD5"))
  );
}

function integrityOriginCaveat(tr) {
  return translateAxis(state.lang, "caveat", isMd5OkWithOriginFlag(tr));
}

function showToast(msg, durationOrOpts = 2800) {
  const el = $("#toast");
  const opts = typeof durationOrOpts === "object" && durationOrOpts !== null
    ? durationOrOpts
    : { duration: Number(durationOrOpts) || 2800, actions: [] };
  const duration = Number(opts.duration) || 2800;
  const actions = Array.isArray(opts.actions) ? opts.actions : [];

  el.innerHTML = "";
  const msgSpan = document.createElement("span");
  msgSpan.className = "toast-msg";
  msgSpan.textContent = String(msg ?? "");
  msgSpan.title = String(msg ?? "");
  el.appendChild(msgSpan);

  if (actions.length) {
    const wrap = document.createElement("span");
    wrap.className = "toast-actions";
    actions.forEach((act) => {
      if (!act || !act.label) return;
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = `toast-btn${act.primary ? " primary" : ""}`;
      btn.textContent = act.label;
      btn.onclick = () => {
        el.classList.remove("show");
        clearTimeout(showToast._timer);
        if (typeof act.onClick === "function") act.onClick();
      };
      wrap.appendChild(btn);
    });
    el.appendChild(wrap);
  }

  el.classList.add("show");
  clearTimeout(showToast._timer);
  showToast._timer = setTimeout(() => el.classList.remove("show"), duration);
}

function showPdfSavedToast(pdfPath, extraCount = 0) {
  if (!pdfPath) return;
  const filename = String(pdfPath).split(/[\\/]/).pop() || "PDF report";
  const suffix = extraCount > 0 ? t(state.lang, "toast.pdfMore", { n: extraCount }) : "";
  showToast(t(state.lang, "toast.pdfSaved", { filename, suffix }), {
    duration: 7500,
    actions: [
      {
        label: t(state.lang, "toast.openPdf"),
        primary: true,
        onClick: () => { if (api()) api().open_external_path(pdfPath); },
      },
      {
        label: t(state.lang, "toast.showInFolder"),
        primary: false,
        onClick: () => { if (api()) api().reveal_in_explorer(pdfPath); },
      },
    ],
  });
}

function annotateTechnicalTerms(htmlText) {
  return htmlText.replace(TECH_TERM_RE, (term) => {
    const tip = translateTechGlossaryTerm(state.lang, term);
    if (!tip) return term;
    return `<span class="tech-term" data-tip="${esc(tip)}">${term}</span>`;
  });
}

function formatEvidenceText(raw) {
  const escaped = esc(raw);
  const withCode = escaped.replace(/`([^`]+)`/g, '<code class="ev-code">$1</code>');
  const colonIdx = withCode.indexOf(":");
  let formatted = withCode;
  if (colonIdx > 0 && colonIdx < 48 && !withCode.slice(0, colonIdx).includes("<")) {
    formatted = `<strong>${withCode.slice(0, colonIdx + 1)}</strong>${withCode.slice(colonIdx + 1)}`;
  }
  return annotateTechnicalTerms(formatted);
}

/* ==========================================================================
   THEME & TOOLTIPS
   ========================================================================== */
function applyThemeUI(mode) {
  const clean = mode === "light" ? "light" : "dark";
  state.theme = clean;
  document.documentElement.dataset.theme = clean;
  $("#theme-svg").innerHTML = clean === "dark"
    ? `<circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M4.9 4.9l1.4 1.4m11.4 11.4 1.4 1.4M2 12h2m16 0h2M4.9 19.1l1.4-1.4m11.4-11.4 1.4-1.4"/>`
    : `<path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8Z"/>`;
}

async function toggleTheme() {
  const next = state.theme === "dark" ? "light" : "dark";
  applyThemeUI(next);
  if (api()) {
    await api().set_theme(next);
  }
}

function bindGlobalTooltips() {
  const tipEl = $("#tooltip-float");
  let activeTarget = null;
  document.addEventListener("mouseover", (e) => {
    const target = e.target.closest("[data-tip]");
    if (!target) return;
    activeTarget = target;
    tipEl.textContent = target.dataset.tip || "";
    tipEl.hidden = false;
    positionTooltip(target, tipEl);
  });
  document.addEventListener("mouseout", (e) => {
    if (!activeTarget) return;
    if (!e.relatedTarget || !activeTarget.contains(e.relatedTarget)) {
      tipEl.hidden = true;
      activeTarget = null;
    }
  });
}

function positionTooltip(target, tipEl) {
  const rect = target.getBoundingClientRect();
  const tw = tipEl.offsetWidth || 220;
  const th = tipEl.offsetHeight || 40;
  let left = rect.left + rect.width / 2 - tw / 2;
  left = Math.max(10, Math.min(window.innerWidth - tw - 10, left));
  let top = rect.top - th - 8;
  if (top < 10) top = rect.bottom + 8;
  tipEl.style.left = `${Math.round(left)}px`;
  tipEl.style.top = `${Math.round(top)}px`;
}

/* ==========================================================================
   SIDEBAR, COUNTS, BANNER & INDEXER FOOTER
   ========================================================================== */
function renderSidebarChrome() {
  const c = state.counts;
  $("#cnt-albums").textContent = c.albums;
  $("#cnt-tracks").textContent = c.tracks;
  $("#cnt-flagged").textContent = c.needs_review;
  $("#cnt-flagged").style.display = c.needs_review ? "" : "none";

  $("#cnt-lossy").textContent = c.lossy;
  $("#cnt-hires-up").textContent = c.hires_upscaled;
  $("#cnt-fake24").textContent = c.fake_24bit;
  $("#cnt-ai").textContent = c.ai_neural;
  $("#cnt-corrupt").textContent = c.corrupt_md5;
  const cntWrap = $("#cnt-wrapper");
  if (cntWrap) cntWrap.textContent = c.nonstandard_wrapper ?? 0;
  $("#cnt-reviewed").textContent = c.reviewed;

  $("#st-ok").textContent = c.genuine;
  $("#st-bad").textContent = c.needs_review;
  $("#st-engine").textContent = state.engineVersion;
  $("#engine-ver-footer").textContent = t(state.lang, "footer.engine", { ver: state.engineVersion });
  $("#db-mode-label").textContent = state.portable
    ? t(state.lang, "footer.dbPortable")
    : t(state.lang, "footer.dbLibrary");

  $("#brand-ver").textContent = String(state.appVersion || "4.4.1");

  // Active nav highlighting
  $$(".nav-item").forEach((btn) => {
    const isView = btn.dataset.view && btn.dataset.view === state.view && !state.smartFilter && !state.rootFilter;
    const isSmart = btn.dataset.smart && btn.dataset.smart === state.smartFilter;
    btn.classList.toggle("active", Boolean(isView || isSmart));
  });

  // Library root folders
  const rootsEl = $("#roots-list");
  if (!state.roots.length) {
    rootsEl.innerHTML = `<div class="roots-empty">${esc(t(state.lang, "nav.noFolders"))}</div>`;
  } else {
    rootsEl.innerHTML = state.roots.map((r) => {
      const active = state.rootFilter === r.id ? "active" : "";
      const ledCls = r.online ? "" : "offline";
      const sub = r.online
        ? t(state.lang, r.album_count === 1 ? "nav.folderAlbumOne" : "nav.folderAlbumMany", { n: r.album_count })
        : t(state.lang, "nav.folderOffline");
      return `
        <div class="folder-row ${active}">
          <button class="folder-item" data-root-id="${r.id}" title="${esc(r.path)}">
            <span class="status-led ${ledCls}"></span>
            <span class="folder-meta">
              <span class="folder-name">${esc(r.label)}</span>
              <span class="folder-sub">${esc(sub)}</span>
            </span>
          </button>
          <button class="folder-remove" data-remove-root="${r.id}" title="${esc(t(state.lang, "nav.removeFolderTitle"))}">
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </div>`;
    }).join("");

    rootsEl.querySelectorAll("[data-root-id]").forEach((btn) => {
      btn.onclick = () => {
        const rid = Number(btn.dataset.rootId);
        clearTrackSelection({ repaint: false });
        state.view = "albums";
        state.smartFilter = null;
        state.albumId = null;
        state.lastOpenedAlbumId = null;
        state.albumsReturnState = null;
        state.rootFilter = state.rootFilter === rid ? null : rid;
        state.pill = "all";
        updatePillUI();
        refreshCurrentView({ resetScroll: true });
      };
    });
    rootsEl.querySelectorAll("[data-remove-root]").forEach((btn) => {
      btn.onclick = async (e) => {
        e.stopPropagation();
        const rid = Number(btn.dataset.removeRoot);
        if (!api()) return;
        const res = await api().remove_library_folder(rid, true);
        if (res.ok) {
          if (state.rootFilter === rid) state.rootFilter = null;
          state.roots = res.roots || [];
          state.counts = res.counts || state.counts;
          state.outdated = res.outdated || state.outdated;
          showToast(t(state.lang, "toast.removedFolder"));
          await refreshCurrentView();
        }
      };
    });
  }

  // Engine version upgrade banner
  const banner = $("#engine-banner");
  const outCount = Number(state.outdated?.total_outdated || 0);
  if (outCount > 0 && !state.bannerDismissed) {
    const prevVers = (state.outdated.versions || []).join(", ") || t(state.lang, "banner.previousVersion");
    const albumWord = state.lang === "es"
      ? (outCount === 1 ? "álbum" : "álbumes")
      : (outCount === 1 ? "album" : "albums");
    $("#engine-banner-text").innerHTML = t(state.lang, "banner.engineUpdated", {
      ver: esc(state.engineVersion),
      count: outCount,
      albumWord,
      prev: esc(prevVers),
    });
    $("#btn-reverify-flagged").hidden = Number(state.outdated?.flagged_outdated || 0) === 0;
    banner.hidden = false;
  } else {
    banner.hidden = true;
  }

  // Optional update pill (populated by Phase 4 updater)
  const updBtn = $("#btn-update-pill");
  if (state.updateInfo && state.updateInfo.version) {
    $("#update-pill-text").textContent = t(state.lang, "footer.updateVersionAvailable", { ver: state.updateInfo.version });
    updBtn.hidden = false;
  } else {
    updBtn.hidden = true;
  }

  renderIndexerFooter();
  updatePruneMissingButtonUI();
}

function updatePruneMissingButtonUI() {
  const btn = $("#btn-prune-missing");
  if (!btn) return;
  const missingCount = Number(state.counts?.missing_albums || 0);
  if (missingCount > 0) {
    btn.hidden = false;
    btn.textContent = t(state.lang, "subbar.pruneMissing", { n: missingCount });
    btn.title = t(state.lang, "subbar.pruneMissingTitle");
  } else {
    btn.hidden = true;
    btn.textContent = "";
    btn.title = "";
  }
}

function formatMissingReconcileToast(missingMarked, restored) {
  const m = Number(missingMarked || 0);
  const r = Number(restored || 0);
  if (m > 0 && r > 0) {
    return t(state.lang, "toast.missingReconciledBoth", { marked: m, restored: r });
  }
  if (m > 0) {
    return t(state.lang, m === 1 ? "toast.missingMarkedOne" : "toast.missingMarkedMany", { n: m });
  }
  return t(state.lang, r === 1 ? "toast.missingRestoredOne" : "toast.missingRestoredMany", { n: r });
}

async function pruneMissingAlbums() {
  if (!api() || typeof api().prune_missing_albums !== "function") return;
  const btn = $("#btn-prune-missing");
  if (btn) btn.disabled = true;
  try {
    const res = await api().prune_missing_albums(null);
    if (!res || !res.ok) {
      showToast((res && res.error) || t(state.lang, "toast.couldNotPruneMissing"));
      return;
    }
    const removedIds = Array.isArray(res.removed_ids) ? res.removed_ids.map((x) => Number(x)) : [];
    const removedSet = new Set(removedIds);
    const removedCount = Number(res.removed_count ?? removedIds.length);
    if (res.counts) state.counts = res.counts;
    if (res.roots) state.roots = res.roots;
    if (res.outdated) state.outdated = res.outdated;
    for (const id of removedSet) {
      state.selectedAlbumIds.delete(id);
      state.albumPdfPaths.delete(id);
    }
    if (state.lastOpenedAlbumId != null && removedSet.has(Number(state.lastOpenedAlbumId))) {
      state.lastOpenedAlbumId = null;
    }
    let refreshOpts = state.view === "albums" ? { preserveScroll: true } : {};
    if (state.view === "album_detail" && removedSet.has(Number(state.albumId))) {
      const ret = state.albumsReturnState;
      state.view = "albums";
      state.albumId = null;
      state.activeAlbum = null;
      if (ret) {
        state.rootFilter = ret.rootFilter ?? null;
        state.pill = ret.pill || "all";
        state.search = ret.search ?? "";
        const searchEl = $("#search-input");
        if (searchEl) searchEl.value = state.search;
        updatePillUI();
        refreshOpts = {
          restoreScrollTop: ret.scrollTop,
          restoreAlbumId: null,
          restoreAlbumsView: ret.albumsView,
        };
      } else {
        refreshOpts = { resetScroll: true };
      }
    }
    if (state.selectedTrack && removedSet.has(Number(state.selectedTrack.album_id))) {
      closeInspector();
    }
    if (state.albumSelectMode && state.selectedAlbumIds.size === 0) {
      exitAlbumSelectMode(true);
    }
    renderSidebarChrome();
    await refreshCurrentView(refreshOpts);
    if (removedCount > 0) {
      showToast(t(state.lang, removedCount === 1 ? "toast.prunedMissingOne" : "toast.prunedMissingMany", { n: removedCount }));
    } else {
      showToast(t(state.lang, "toast.noMissingToPrune"));
    }
  } finally {
    if (btn) btn.disabled = false;
  }
}

function computeLibraryProgress(st) {
  const tracksTotal = Number(st.tracks_total || 0);
  const tracksDone = Number(st.tracks_done || 0);
  const albumsTotal = Math.max(1, Number(st.total_albums || 1));
  const albumsDone = Number(st.done_albums || 0);
  const curIdx = Number(st.current_track_index || 0);
  const curTot = Math.max(1, Number(st.current_track_total || 1));

  let rawPct = 0;
  if (tracksTotal > 0) {
    rawPct = (Math.min(tracksDone, tracksTotal) / tracksTotal) * 100;
  } else if (typeof st.progress_pct === "number" && Number.isFinite(st.progress_pct)) {
    rawPct = st.progress_pct;
  } else {
    rawPct = ((albumsDone + Math.min(curIdx, curTot) / curTot) / albumsTotal) * 100;
  }
  const clamped = Math.min(99.9, Math.max(0, rawPct));
  const barPct = clamped > 0 ? Math.max(2, clamped) : 1.5;
  const label = clamped > 0 && clamped < 10
    ? `${clamped.toFixed(1)}%`
    : `${Math.round(clamped)}%`;
  return {
    rawPct: clamped,
    barPct,
    label,
    tracksDone,
    tracksTotal,
    albumsDone,
    albumsTotal,
    curIdx,
    curTot,
  };
}

function renderIndexerFooter() {
  const st = state.libraryStatus || {};
  const dot = $("#idx-dot");
  const albEl = $("#idx-album");
  const pctEl = $("#idx-pct");
  const trkEl = $("#idx-track");
  const detEl = $("#idx-detail");
  const btn = $("#idx-btn");
  const cancelBtn = $("#idx-cancel");
  const track = $("#idx-progress-track");
  const bar = $("#idx-bar");

  dot.classList.remove("scanning", "paused");
  bar.classList.remove("scanning");
  if (st.state === "scanning" || st.state === "pausing") {
    dot.classList.add("scanning");
    bar.classList.add("scanning");
    if (track) track.hidden = false;
    const prog = computeLibraryProgress(st);
    const workers = Number(st.active_workers || state.settings.workers || Math.min(8, state.cpuCount));
    bar.style.width = `${prog.barPct.toFixed(1)}%`;
    albEl.textContent = st.current_album || t(state.lang, "footer.scanningLibrary");
    albEl.title = st.current_album_path || st.current_album || "";
    if (pctEl) {
      pctEl.textContent = prog.label;
      pctEl.hidden = false;
    }
    if (trkEl) {
      const trackFile = st.current_track_file ? ` · ${st.current_track_file}` : "";
      trkEl.textContent = `${t(state.lang, "footer.trackLine", {
        cur: Math.min(prog.curIdx, prog.curTot),
        total: prog.curTot,
      })}${trackFile}`;
      trkEl.title = st.current_track_file || "";
      trkEl.hidden = false;
    }
    const globalPart = prog.tracksTotal > 0
      ? t(state.lang, "footer.tracksAbbr", { done: prog.tracksDone, total: prog.tracksTotal })
      : t(state.lang, "footer.albumsAbbr", {
          cur: Math.min(prog.albumsDone + 1, prog.albumsTotal),
          total: prog.albumsTotal,
        });
    detEl.textContent = st.state === "pausing"
      ? t(state.lang, "footer.pausingDetail", { part: globalPart })
      : `${globalPart} · ${workers}w`;
    detEl.title = t(state.lang, "footer.activeDetailTitle", {
      cur: Math.min(prog.albumsDone + 1, prog.albumsTotal),
      total: prog.albumsTotal,
      workers,
      workerWord: t(state.lang, workers === 1 ? "footer.workerOne" : "footer.workerMany"),
    });
    btn.textContent = st.state === "pausing" ? t(state.lang, "footer.pausing") : t(state.lang, "footer.pause");
    cancelBtn.hidden = false;
  } else if (st.state === "paused") {
    dot.classList.add("paused");
    if (track) track.hidden = false;
    const prog = computeLibraryProgress(st);
    bar.style.width = `${prog.barPct.toFixed(1)}%`;
    albEl.textContent = st.current_album || t(state.lang, "footer.scanPaused");
    albEl.title = st.current_album_path || "";
    if (pctEl) {
      pctEl.textContent = prog.label;
      pctEl.hidden = false;
    }
    if (trkEl) {
      trkEl.hidden = true;
      trkEl.textContent = "";
    }
    detEl.textContent = prog.tracksTotal > 0
      ? t(state.lang, "footer.pausedTracks", { done: prog.tracksDone, total: prog.tracksTotal })
      : t(state.lang, "footer.pausedAlbums", { done: prog.albumsDone, total: prog.albumsTotal });
    detEl.title = "";
    btn.textContent = t(state.lang, "footer.resume");
    cancelBtn.hidden = false;
  } else {
    if (track) track.hidden = true;
    bar.style.width = "0%";
    albEl.textContent = state.libraryScanStopped
      ? t(state.lang, "footer.scanStopped")
      : (state.counts.albums ? t(state.lang, "footer.libraryUpToDate") : t(state.lang, "footer.readyToIndex"));
    albEl.title = "";
    if (pctEl) {
      pctEl.hidden = true;
      pctEl.textContent = "";
    }
    if (trkEl) {
      trkEl.hidden = true;
      trkEl.textContent = "";
    }
    detEl.textContent = state.counts.albums
      ? t(state.lang, "footer.idleSummary", {
          albums: t(state.lang, state.counts.albums === 1 ? "nav.folderAlbumOne" : "nav.folderAlbumMany", {
            n: state.counts.albums,
          }),
          tracks: state.counts.tracks,
        })
      : t(state.lang, "footer.noActiveScan");
    detEl.title = "";
    btn.textContent = state.libraryScanStopped ? t(state.lang, "footer.resume") : t(state.lang, "footer.rescan");
    cancelBtn.hidden = true;
  }

  if ($("#activity-modal").classList.contains("open")) {
    renderScanActivityModal();
  }
}

function updatePillCountsUI() {
  $("#pill-all").textContent = state.pillCounts.all || 0;
  $("#pill-ok").textContent = state.pillCounts.ok || 0;
  $("#pill-warn").textContent = state.pillCounts.warn || 0;
  $("#pill-bad").textContent = state.pillCounts.bad || 0;
}

function updatePillUI() {
  $$("#filter-pills .seg-btn").forEach((b) => b.classList.toggle("active", b.dataset.pill === state.pill));
}

function updateAlbumsViewToggleUI() {
  const isAlbums = state.view === "albums";
  const wrap = $("#albums-view-toggle");
  if (wrap) {
    wrap.hidden = !isAlbums;
    wrap.querySelectorAll("[data-albums-view]").forEach((b) => {
      b.classList.toggle("active", b.dataset.albumsView === state.albumsView);
    });
  }
  const sortWrap = $("#albums-sort-wrap");
  if (sortWrap) {
    sortWrap.hidden = !isAlbums;
    const sel = $("#sel-albums-sort");
    if (sel) {
      sel.value = ["artist", "title", "flagged", "issue_pct", "year", "format", "recent"].includes(state.albumsSort)
        ? state.albumsSort
        : "artist";
    }
    const dirBtn = $("#btn-albums-sort-dir");
    if (dirBtn) {
      dirBtn.textContent = state.albumsSortDesc ? "↓" : "↑";
      dirBtn.title = state.albumsSortDesc
        ? t(state.lang, "subbar.sortDirDesc")
        : t(state.lang, "subbar.sortDirAsc");
    }
  }
}

const DEFAULT_ALBUM_SORT_DESC = {
  artist: false,
  title: false,
  flagged: true,
  issue_pct: true,
  year: true,
  format: true,
  tracks: true,
  recent: true,
};

function setAlbumsSort(sortKey, descOverride = null) {
  const key = String(sortKey || "artist");
  if (descOverride === null) {
    if (state.albumsSort === key) {
      state.albumsSortDesc = !state.albumsSortDesc;
    } else {
      state.albumsSort = key;
      state.albumsSortDesc = Boolean(DEFAULT_ALBUM_SORT_DESC[key]);
    }
  } else {
    state.albumsSort = key;
    state.albumsSortDesc = Boolean(descOverride);
  }
  state.settings.albums_sort = state.albumsSort;
  state.settings.albums_sort_desc = state.albumsSortDesc;
  updateAlbumsViewToggleUI();
  if (api()) {
    api().save_preferences({
      albums_sort: state.albumsSort,
      albums_sort_desc: state.albumsSortDesc,
    });
  }
  return refreshCurrentView({ resetScroll: true });
}

function buildWorkerOptionsHTML(selectedVal) {
  const choices = [0, 1, 2, 4, 6, 8];
  const selNum = Number(selectedVal || 0);
  if (selNum > 0 && !choices.includes(selNum)) choices.push(selNum);
  choices.sort((a, b) => a - b);
  return choices.map((n) => {
    const label = n === 0 ? t(state.lang, "drop.workerAuto", { n: Math.min(8, state.cpuCount) }) : String(n);
    const sel = selNum === n ? "selected" : "";
    return `<option value="${n}" ${sel}>${label}</option>`;
  }).join("");
}

/* ==========================================================================
   DATA LOADING & VIEW RENDERING
   ========================================================================== */
async function refreshOverview() {
  if (!api()) return;
  const ov = await api().get_overview();
  if (ov && ov.ok) {
    state.counts = ov.counts;
    state.roots = ov.roots;
    state.outdated = ov.outdated;
    state.libraryStatus = ov.library_status;
  }
}

function captureViewportScrollTop() {
  const vp = $("#viewport");
  return vp ? Math.max(0, Number(vp.scrollTop || 0)) : 0;
}

function navSnapshotKey(snap) {
  return `${snap.view}|${snap.albumId ?? ""}|${snap.smartFilter ?? ""}|${snap.rootFilter ?? ""}`;
}

function recordCurrentNavSnapshot() {
  if (state.navRestoring) return;
  const snap = {
    view: state.view,
    albumId: state.albumId,
    smartFilter: state.smartFilter,
    rootFilter: state.rootFilter,
    pill: state.pill,
    search: state.search,
    albumsSort: state.albumsSort,
    albumsSortDesc: state.albumsSortDesc,
    albumsView: state.albumsView,
    scrollTop: captureViewportScrollTop(),
    lastOpenedAlbumId: state.lastOpenedAlbumId,
  };
  const key = navSnapshotKey(snap);
  const current = state.navHistory[state.navIndex];
  if (current && navSnapshotKey(current) === key) {
    current.pill = snap.pill;
    current.search = snap.search;
    current.albumsSort = snap.albumsSort;
    current.albumsSortDesc = snap.albumsSortDesc;
    current.albumsView = snap.albumsView;
    current.lastOpenedAlbumId = snap.lastOpenedAlbumId;
    return;
  }
  state.navHistory = state.navHistory.slice(0, state.navIndex + 1);
  state.navHistory.push(snap);
  if (state.navHistory.length > 60) {
    state.navHistory.shift();
  }
  state.navIndex = state.navHistory.length - 1;
}

function captureAlbumsReturnState(albumId) {
  const targetId = Number(albumId);
  const scrollTop = captureViewportScrollTop();
  state.lastOpenedAlbumId = targetId;
  if (state.view === "albums") {
    const ret = {
      scrollTop,
      albumId: targetId,
      rootFilter: state.rootFilter,
      pill: state.pill,
      search: state.search,
      albumsSort: state.albumsSort,
      albumsSortDesc: state.albumsSortDesc,
      albumsView: state.albumsView,
    };
    state.albumsReturnState = ret;
    const current = state.navHistory[state.navIndex];
    if (current && current.view === "albums") {
      current.scrollTop = scrollTop;
      current.rootFilter = state.rootFilter;
      current.pill = state.pill;
      current.search = state.search;
      current.albumsSort = state.albumsSort;
      current.albumsSortDesc = state.albumsSortDesc;
      current.albumsView = state.albumsView;
      current.lastOpenedAlbumId = targetId;
    } else if (state.navHistory.length === 0) {
      state.navHistory.push({
        view: "albums",
        albumId: null,
        smartFilter: null,
        rootFilter: state.rootFilter,
        pill: state.pill,
        search: state.search,
        albumsSort: state.albumsSort,
        albumsSortDesc: state.albumsSortDesc,
        albumsView: state.albumsView,
        scrollTop,
        lastOpenedAlbumId: targetId,
      });
      state.navIndex = 0;
    }
  } else {
    state.albumsReturnState = null;
    const current = state.navHistory[state.navIndex];
    if (current) {
      current.scrollTop = scrollTop;
    }
  }
}

function restoreNavSnapshot(snap) {
  if (!snap) return Promise.resolve();
  state.navRestoring = true;
  clearTrackSelection({ repaint: false });
  state.view = snap.view;
  state.albumId = snap.albumId ?? null;
  state.smartFilter = snap.smartFilter ?? null;
  state.rootFilter = snap.rootFilter ?? null;
  state.pill = snap.pill || "all";
  let opts = {};
  if (state.view === "albums") {
    if (typeof snap.search === "string") {
      state.search = snap.search;
      const searchEl = $("#search-input");
      if (searchEl) searchEl.value = state.search;
    }
    if (snap.albumsSort) state.albumsSort = snap.albumsSort;
    if (typeof snap.albumsSortDesc === "boolean") state.albumsSortDesc = snap.albumsSortDesc;
    opts = {
      restoreScrollTop: snap.scrollTop ?? 0,
      restoreAlbumId: state.lastOpenedAlbumId ?? snap.lastOpenedAlbumId ?? null,
      restoreAlbumsView: snap.albumsView || state.albumsView,
    };
  } else {
    exitAlbumSelectMode(true);
    if (snap.scrollTop != null) {
      opts = { preserveScroll: true, scrollTop: snap.scrollTop };
    }
  }
  updatePillUI();
  return refreshCurrentView(opts).finally(() => {
    state.navRestoring = false;
  });
}

function navGoBack() {
  if ($("#spec-modal").classList.contains("open")) {
    closeSpectrogramLightbox();
    return Promise.resolve();
  }
  if (state.navIndex > 0) {
    const cur = state.navHistory[state.navIndex];
    if (cur) cur.scrollTop = captureViewportScrollTop();
    state.navIndex -= 1;
    return restoreNavSnapshot(state.navHistory[state.navIndex]);
  }
  if (state.view === "album_detail") {
    clearTrackSelection({ repaint: false });
    const ret = state.albumsReturnState;
    state.view = "albums";
    state.albumId = null;
    if (ret) {
      state.rootFilter = ret.rootFilter ?? null;
      state.pill = ret.pill || "all";
      state.search = ret.search ?? "";
      if (ret.albumsSort) state.albumsSort = ret.albumsSort;
      if (typeof ret.albumsSortDesc === "boolean") state.albumsSortDesc = ret.albumsSortDesc;
      const searchEl = $("#search-input");
      if (searchEl) searchEl.value = state.search;
      updatePillUI();
      return refreshCurrentView({
        restoreScrollTop: ret.scrollTop ?? 0,
        restoreAlbumId: state.lastOpenedAlbumId ?? ret.albumId ?? null,
        restoreAlbumsView: ret.albumsView || state.albumsView,
      });
    }
    state.pill = "all";
    updatePillUI();
    return refreshCurrentView({ resetScroll: true });
  }
  return Promise.resolve();
}

function navGoForward() {
  if (state.navIndex >= 0 && state.navIndex + 1 < state.navHistory.length) {
    const cur = state.navHistory[state.navIndex];
    if (cur) cur.scrollTop = captureViewportScrollTop();
    state.navIndex += 1;
    return restoreNavSnapshot(state.navHistory[state.navIndex]);
  }
  return Promise.resolve();
}

function isEmptyWelcomeState() {
  return (
    state.counts.albums === 0 &&
    (state.view === "albums" || state.view === "tracks") &&
    !state.smartFilter &&
    state.libraryStatus.state === "idle"
  );
}

function updateViewHeaderFromState() {
  if (state.view === "drop") {
    $("#view-title").textContent = t(state.lang, "view.drop");
    $("#view-meta").textContent = state.dropRunning
      ? t(state.lang, "view.metaDropAuditing")
      : t(state.lang, "view.metaDrop");
    return;
  }
  if (isEmptyWelcomeState()) {
    $("#view-title").textContent = t(state.lang, "view.welcome");
    $("#view-meta").textContent = t(state.lang, "footer.engine", { ver: state.engineVersion });
    return;
  }
  if (state.view === "albums") {
    const rootObj = state.roots.find((r) => r.id === state.rootFilter);
    $("#view-title").textContent = rootObj ? rootObj.label : t(state.lang, "view.albums");
    $("#view-meta").textContent = t(state.lang, "view.metaIndexed", { n: state.albums.length });
    return;
  }
  if (state.view === "album_detail" && state.activeAlbum) {
    $("#view-title").textContent = state.activeAlbum.title;
    $("#view-meta").textContent = state.activeAlbum.artist;
    return;
  }
  const titleKey = state.smartFilter || state.view;
  $("#view-title").textContent = t(state.lang, VIEW_TITLE_KEYS[titleKey] || "view.tracksFallback");
  $("#view-meta").textContent = t(
    state.lang,
    state.tracks.length === 1 ? "view.metaTrackOne" : "view.metaTrackMany",
    { n: state.tracks.length }
  );
}

async function refreshCurrentView(opts = {}) {
  recordCurrentNavSnapshot();
  if (state.view !== "albums" && state.albumSelectMode) {
    exitAlbumSelectMode(true);
  }
  if (!isTrackTableView()) {
    if (state.trackSelectMode || state.selectedTrackIds.size > 0) {
      clearTrackSelection({ repaint: false });
    } else {
      closeTrackContextMenu();
    }
  }
  renderSidebarChrome();
  const backBtn = $("#btn-back");
  backBtn.hidden = state.view !== "album_detail";
  const subbar = $("#subbar");
  const isEmptyWelcome = isEmptyWelcomeState();
  subbar.style.display = state.view === "drop" || isEmptyWelcome ? "none" : "flex";
  updateAlbumsViewToggleUI();
  updateAlbumSelectBar();
  updateTrackSelectBar();

  if (state.view === "drop") {
    updateViewHeaderFromState();
    renderQuickDrop(opts);
    return;
  }

  if (isEmptyWelcome) {
    updateViewHeaderFromState();
    renderWelcomeEmptyState();
    return;
  }

  if (!api()) return;

  if (state.view === "albums") {
    const res = await api().get_albums(
      state.rootFilter,
      state.pill,
      state.search,
      state.albumsSort,
      state.albumsSortDesc
    );
    state.albums = res.albums || [];
    state.pillCounts = res.pill_counts || { all: 0, ok: 0, warn: 0, bad: 0 };
    updateViewHeaderFromState();
    updatePillCountsUI();
    renderAlbumsView(opts);
  } else if (state.view === "album_detail" && state.albumId != null) {
    const sortKey = state.userSortedAlbum ? state.sortKey : "num";
    const sortDesc = state.userSortedAlbum ? state.sortDesc : false;
    const res = await api().get_album_detail(
      state.albumId, state.pill, state.search, sortKey, sortDesc
    );
    if (!res.ok) {
      clearTrackSelection({ repaint: false });
      const missingId = Number(state.albumId);
      if (state.lastOpenedAlbumId != null && Number(state.lastOpenedAlbumId) === missingId) {
        state.lastOpenedAlbumId = null;
      }
      const ret = state.albumsReturnState;
      state.view = "albums";
      state.albumId = null;
      if (ret) {
        state.rootFilter = ret.rootFilter ?? null;
        state.pill = ret.pill || "all";
        state.search = ret.search ?? "";
        const searchEl = $("#search-input");
        if (searchEl) searchEl.value = state.search;
        updatePillUI();
        return refreshCurrentView({
          restoreScrollTop: ret.scrollTop ?? 0,
          restoreAlbumId: null,
          restoreAlbumsView: ret.albumsView || state.albumsView,
        });
      }
      return refreshCurrentView({ resetScroll: true });
    }
    state.activeAlbum = res.album;
    if (res.album && res.album.id != null) {
      state.albumPdfPaths.set(Number(res.album.id), res.album.pdf_path || null);
    }
    state.tracks = res.tracks || [];
    pruneTrackSelection();
    state.pillCounts = res.pill_counts || { all: 0, ok: 0, warn: 0, bad: 0 };
    updateViewHeaderFromState();
    updatePillCountsUI();
    renderAlbumDetail(opts);
    updateInspectorPdfButton();
  } else {
    const viewKey = state.smartFilter || (state.view === "needs_review" ? "needs_review" : "all");
    const res = await api().get_tracks(
      viewKey, state.rootFilter, state.pill, state.search, state.sortKey, state.sortDesc
    );
    state.tracks = res.tracks || [];
    pruneTrackSelection();
    state.pillCounts = res.pill_counts || { all: 0, ok: 0, warn: 0, bad: 0 };
    updateViewHeaderFromState();
    updatePillCountsUI();
    renderVirtualizedTrackTable(state.tracks, true, "", opts);
  }
}

const FALCON_MARK_SVG = (cls) => `
  <svg class="${cls} falcon-mark" viewBox="0 0 512 512" fill="none" aria-hidden="true">
    <circle class="falcon-ring" cx="256" cy="256" r="234" stroke-width="20"/>
    <g transform="translate(4.53, -18.51) scale(0.490193)">
      <path class="falcon-body" d="m864.6 382.1c17.49 33.28 16.85 70.61 0.8533 96-30.93-25.39-79.36-37.33-132.9-37.33-119 0-223.8 69.97-260.3 131l-57.81-52.05c34.99-49.28 118.6-91.52 164.1-104.7-75.09-30.72-170.9-32.85-245.3-16.21 39.68-22.19 100.3-34.56 152.1-34.56 53.97 0 108.6 14.08 148.5 27.95 30.93 10.88 61.44 19.2 88.53 19.2 49.28 0.8533 94.29-24.11 118-56.75-59.09-94.08-173.7-143.4-297-143.4-105.6 0-200.5 42.45-244.5 82.35 56.75-20.48 125.4-30.08 182.2-21.33-116.1 6.827-217.6 57.17-272.2 108.8 12.59-3.413 25.17-6.4 36.69-7.253-81.49 53.55-138.5 137.2-138.5 228.7 0 146.3 130.3 248.7 226.1 248.7h454.2c-30.72-41.17-67.84-77.87-102-106.5-52.27-44.16-87.47-80.64-87.47-129.5 0-23.89 8.107-43.95 19.2-54.61-1.92 25.6 3.413 47.15 17.28 69.76 18.77 30.72 44.8 64 62.08 83.84h0.64c-22.61-37.76-38.83-77.01-38.83-112.4 0-71.68 66.13-120.7 134.6-120.7 48 0 98.77 20.69 97.07 62.72 15.57-20.05 23.68-42.45 23.68-67.2 0-39.68-23.04-76.37-49.07-94.51z"/>
      <path class="falcon-body" d="m825.6 383.1c-4.053 3.627-0.2133 15.79 8.96 16 6.4 0.2133 11.31 2.56 14.51 5.973-0.4267-17.07-13.87-24.32-23.47-21.97z"/>
      <path class="falcon-accent" d="m730.9 347.1c-4.48 7.253-12.59 12.16-22.19 12.16-16.64 0-27.52-15.15-23.25-31.15l-60.59-21.97 24.11 20.05c-5.76 29.01 22.61 60.16 55.68 60.16 19.41 0 36.69-9.813 44.8-23.25l12.8-1.067-31.36-14.93z"/>
      <g class="falcon-accent">
        <path d="m205.2 549.8c-7.893 0-14.08 5.973-14.08 13.44v48.43c0 7.467 6.4 13.87 14.08 13.87s14.29-5.973 14.29-13.87v-48.43c0-7.467-6.4-13.44-14.29-13.44z"/>
        <path d="m256.6 506.7c-7.893 0-13.87 5.973-13.87 13.44v135.3c0 7.467 6.187 13.87 13.87 13.87 7.893 0 14.51-5.973 14.51-13.87v-135.3c0-7.467-6.613-13.44-14.51-13.44z"/>
        <path d="m308.1 454.8c-7.893 0-13.65 6.187-13.65 13.44v237.4c0 7.68 5.973 14.08 13.65 14.08 7.893 0 14.72-5.973 14.72-14.08v-237.4c0-7.253-6.827-13.44-14.72-13.44z"/>
        <path d="m359.7 506.9c-7.893 0-13.87 5.973-13.87 13.44v134.8c0 7.467 6.187 13.87 13.87 13.87 7.68 0 14.29-5.973 14.29-13.87v-134.8c0-7.467-6.4-13.44-14.29-13.44z"/>
        <path d="m411.3 550c-7.893 0-14.08 5.973-14.08 13.44v48c0 7.253 6.187 13.44 14.08 13.44 7.68 0 13.65-5.76 13.65-13.44v-48c0-7.467-6.187-13.44-13.65-13.44z"/>
      </g>
    </g>
  </svg>`;

function renderWelcomeEmptyState() {
  detachVirtualScroll();
  $("#viewport").innerHTML = `
    <div class="welcome-wrap">
      <div class="welcome-card">
        <div class="welcome-mark-badge">
          ${FALCON_MARK_SVG("welcome-mark")}
        </div>
        <h1 class="welcome-title">${esc(t(state.lang, "welcome.title"))}</h1>
        <p class="welcome-sub">
          ${esc(t(state.lang, "welcome.sub"))}
        </p>
        <div class="welcome-actions">
          <button class="btn-primary" id="btn-welcome-add">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 5v14M5 12h14"/></svg>
            <span>${esc(t(state.lang, "welcome.addBtn"))}</span>
          </button>
          <button class="btn-secondary" id="btn-welcome-drop">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6"><path d="M12 16V4m0 0-4 4m4-4 4 4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>
            <span>${esc(t(state.lang, "welcome.dropBtn"))}</span>
          </button>
        </div>
        <div class="welcome-hint">${esc(t(state.lang, "welcome.hint"))}</div>
      </div>
    </div>`;
  $("#btn-welcome-add").onclick = () => triggerAddLibraryFolder();
  $("#btn-welcome-drop").onclick = () => navigateView("drop");
}

function formatAlbumIssuePct(issueCount, trackCount, rawPct = null) {
  const issues = Math.max(0, Number(issueCount || 0));
  const tracks = Math.max(0, Number(trackCount || 0));
  if (issues <= 0) return "";
  let pct;
  if (typeof rawPct === "number" && Number.isFinite(rawPct) && rawPct >= 0) {
    pct = rawPct;
  } else if (tracks > 0) {
    pct = (100 * issues) / tracks;
  } else {
    pct = 0;
  }
  const rounded = Math.round(pct);
  if (rounded === 0) return "<1%";
  return `${Math.min(100, rounded)}%`;
}

function getAlbumIssueSummary(a) {
  const tracks = Math.max(0, Number(a?.track_count || 0));
  const hasBackendCount = typeof a?.issue_count === "number" && Number.isFinite(a.issue_count);
  const issues = hasBackendCount
    ? Math.max(0, Math.round(a.issue_count))
    : Math.max(0, Number(a?.flagged_count || 0) + Number(a?.suspicious_count || 0));
  const rawPct = typeof a?.issue_pct === "number" && Number.isFinite(a.issue_pct)
    ? a.issue_pct
    : (tracks > 0 ? (100 * issues) / tracks : 0);
  const pctLabel = formatAlbumIssuePct(issues, tracks, rawPct);
  const title = issues > 0
    ? t(state.lang, "albums.issueSummaryTitle", { issues, tracks, pct: pctLabel })
    : "";
  return { issueCount: issues, trackCount: tracks, issuePct: rawPct, pctLabel, title };
}

function albumHealthBadge(a) {
  const bad = Number(a.flagged_count || 0);
  const warn = Number(a.suspicious_count || 0);
  const indet = Number(a.indeterminate_count || 0);
  const rev = Number(a.reviewed_count || 0);
  if (bad > 0) return { dot: "var(--bad)", cls: "bad", label: t(state.lang, "albums.badgeFlagged", { n: bad }) };
  if (warn > 0) return { dot: "var(--warn)", cls: "warn", label: t(state.lang, "albums.badgeCheck", { n: warn }) };
  if (indet > 0) return { dot: "var(--neutral)", cls: "neutral", label: t(state.lang, "albums.badgeIndeterminate", { n: indet }) };
  if (rev > 0) return { dot: "var(--neutral)", cls: "neutral", label: t(state.lang, "albums.badgeReviewed", { n: rev }) };
  return { dot: "var(--ok)", cls: "ok", label: t(state.lang, "albums.badgeGenuine") };
}

function openAlbumById(albumId) {
  captureAlbumsReturnState(albumId);
  clearTrackSelection({ repaint: false });
  state.view = "album_detail";
  state.albumId = Number(albumId);
  state.userSortedAlbum = false;
  state.pill = "all";
  updatePillUI();
  return refreshCurrentView();
}

function applyAlbumsScrollPosition(vp, opts = {}) {
  if (!vp) return;
  const maxScroll = Math.max(0, Number(vp.scrollHeight || 0) - Number(vp.clientHeight || 0));
  if (opts && opts.resetScroll) {
    vp.scrollTop = 0;
    return;
  }
  if (opts && opts.restoreScrollTop != null) {
    const target = Math.max(0, Number(opts.restoreScrollTop || 0));
    const clamped = Math.min(target, maxScroll);
    vp.scrollTop = clamped;
    const viewModeChanged = Boolean(opts.restoreAlbumsView && opts.restoreAlbumsView !== state.albumsView);
    const layoutShrunk = target > maxScroll && maxScroll > 0;
    if ((viewModeChanged || layoutShrunk) && opts.restoreAlbumId != null) {
      const targetEl = vp.querySelector(`[data-open-album="${Number(opts.restoreAlbumId)}"]`);
      if (targetEl && typeof targetEl.scrollIntoView === "function") {
        targetEl.scrollIntoView({ block: "center", behavior: "instant" });
      }
    }
    return;
  }
  if (opts && opts.preserveScroll && opts.prevScrollTop != null) {
    vp.scrollTop = Math.min(Math.max(0, Number(opts.prevScrollTop || 0)), maxScroll);
  }
}

function clearLastOpenedAlbumHighlight() {
  if (state.lastOpenedAlbumId == null) return;
  state.lastOpenedAlbumId = null;
  const vp = $("#viewport");
  if (!vp) return;
  vp.querySelectorAll(".is-last-opened").forEach((el) => {
    el.classList.remove("is-last-opened");
  });
}

function renderAlbumsView(opts = {}) {
  if (state.albumsView === "list") {
    renderAlbumsList(opts);
  } else {
    renderAlbumsGrid(opts);
  }
}

function findAlbumById(albumId) {
  const target = Number(albumId);
  if (state.activeAlbum && Number(state.activeAlbum.id) === target) {
    return state.activeAlbum;
  }
  return state.albums.find((a) => Number(a.id) === target) || null;
}

function closeAlbumContextMenu() {
  const menu = $("#album-ctx-menu");
  if (menu) menu.hidden = true;
  state.ctxMenuAlbumId = null;
  $$(".album-card.menu-open, .album-list-row.menu-open").forEach((el) => {
    el.classList.remove("menu-open");
  });
}

function openAlbumContextMenu(album, pos) {
  if (!album) return;
  closeExportPopover();
  closeTrackContextMenu();
  closeAlbumContextMenu();
  const menu = $("#album-ctx-menu");
  if (!menu) return;

  state.ctxMenuAlbumId = Number(album.id);
  const host = $(`[data-open-album="${album.id}"]`);
  if (host) host.classList.add("menu-open");

  menu.innerHTML = `
    <button type="button" class="ctx-item" role="menuitem" data-ctx-action="open">${esc(t(state.lang, "ctx.openAlbum"))}</button>
    <button type="button" class="ctx-item" role="menuitem" data-ctx-action="reverify">${esc(t(state.lang, "ctx.reverifyAlbum"))}</button>
    <button type="button" class="ctx-item" role="menuitem" data-ctx-action="pdf">${esc(t(state.lang, "ctx.genPdf"))}</button>
    <button type="button" class="ctx-item" role="menuitem" data-ctx-action="select">${esc(t(state.lang, "ctx.selectMultipleAlbums"))}</button>
    <div class="ctx-sep" role="separator"></div>
    <button type="button" class="ctx-item danger" role="menuitem" data-ctx-action="remove">${esc(t(state.lang, "ctx.removeFromLibrary"))}</button>
  `;
  menu.hidden = false;

  // Position and clamp inside viewport bounds.
  const rect = menu.getBoundingClientRect();
  const pad = 8;
  let left = 0;
  let top = 0;
  if (pos && pos.anchorEl) {
    const ar = pos.anchorEl.getBoundingClientRect();
    left = ar.right - rect.width;
    top = ar.bottom + 4;
    if (top + rect.height > window.innerHeight - pad) {
      top = ar.top - rect.height - 4;
    }
  } else {
    left = Number(pos?.x || 0);
    top = Number(pos?.y || 0);
  }
  left = Math.max(pad, Math.min(left, window.innerWidth - rect.width - pad));
  top = Math.max(pad, Math.min(top, window.innerHeight - rect.height - pad));
  menu.style.left = `${Math.round(left)}px`;
  menu.style.top = `${Math.round(top)}px`;

  menu.querySelectorAll("[data-ctx-action]").forEach((btn) => {
    btn.onclick = async (e) => {
      e.stopPropagation();
      const action = btn.dataset.ctxAction;
      closeAlbumContextMenu();
      if (action === "open") {
        await openAlbumById(album.id);
      } else if (action === "reverify") {
        if (!api()) return;
        const res = await api().reverify_album(album.id);
        if (res && res.ok) showToast(t(state.lang, "toast.queuedAlbum", { title: album.title }));
        else showToast((res && res.error) || t(state.lang, "toast.couldNotReverifyAlbum"));
      } else if (action === "pdf") {
        if (!api()) return;
        showToast(t(state.lang, "toast.generatingAlbumPdf"));
        await api().generate_album_pdf(album.id, "album", "");
      } else if (action === "select") {
        enterAlbumSelectMode(Number(album.id));
      } else if (action === "remove") {
        openRemoveAlbumModal(album);
      }
    };
  });
}

function updateAlbumSelectBar() {
  const bar = $("#albums-select-bar");
  if (!bar) return;
  const visible = state.view === "albums" && state.albumSelectMode;
  bar.hidden = !visible;
  if (!visible) return;
  const n = state.selectedAlbumIds.size;
  $("#sel-albums-count").textContent = t(state.lang, "select.count", { n });
  $("#btn-sel-albums-reverify").disabled = n === 0;
  $("#btn-sel-albums-remove").disabled = n === 0;
}

function enterAlbumSelectMode(initialAlbumId = null) {
  state.albumSelectMode = true;
  state.lastOpenedAlbumId = null;
  if (initialAlbumId != null) {
    state.selectedAlbumIds.add(Number(initialAlbumId));
    state.lastSelectedAlbumIdx = state.albums.findIndex((a) => Number(a.id) === Number(initialAlbumId));
  }
  updateAlbumSelectBar();
  if (state.view === "albums") renderAlbumsView({ preserveScroll: true });
}

function exitAlbumSelectMode(silent = false) {
  state.albumSelectMode = false;
  state.selectedAlbumIds.clear();
  state.lastSelectedAlbumIdx = -1;
  updateAlbumSelectBar();
  if (!silent && state.view === "albums") renderAlbumsView({ preserveScroll: true });
}

function toggleAlbumSelection(albumId, shiftKey = false) {
  state.lastOpenedAlbumId = null;
  const id = Number(albumId);
  const idx = state.albums.findIndex((a) => Number(a.id) === id);
  if (shiftKey && state.lastSelectedAlbumIdx >= 0 && idx >= 0) {
    const lo = Math.min(state.lastSelectedAlbumIdx, idx);
    const hi = Math.max(state.lastSelectedAlbumIdx, idx);
    for (let i = lo; i <= hi; i++) {
      state.selectedAlbumIds.add(Number(state.albums[i].id));
    }
  } else {
    if (state.selectedAlbumIds.has(id)) {
      state.selectedAlbumIds.delete(id);
    } else {
      state.selectedAlbumIds.add(id);
    }
  }
  state.lastSelectedAlbumIdx = idx;
  updateAlbumSelectBar();
  if (state.view === "albums") renderAlbumsView({ preserveScroll: true });
}

async function reverifySelectedAlbums() {
  const ids = Array.from(state.selectedAlbumIds);
  if (!ids.length || !api()) return;
  const res = typeof api().reverify_albums === "function"
    ? await api().reverify_albums(ids)
    : null;
  if (res && res.ok) {
    exitAlbumSelectMode();
    showToast(t(state.lang, "toast.queuedAlbums", { n: res.queued || ids.length }));
  } else {
    showToast((res && res.error) || t(state.lang, "toast.couldNotReverifyAlbums"));
  }
}

function refreshRemoveAlbumModalI18n() {
  const list = state.pendingRemoveAlbums.length
    ? state.pendingRemoveAlbums
    : (state.pendingRemoveAlbum ? [state.pendingRemoveAlbum] : []);
  if (!list.length) return;
  if (list.length === 1) {
    const album = list[0];
    $("#rem-album-title").textContent = album.title || t(state.lang, "albums.untitled");
    $("#rem-album-artist").textContent = album.artist || t(state.lang, "albums.unknownArtist");
  } else {
    $("#rem-album-title").textContent = t(state.lang, "removeModal.selectedTitle", { n: list.length });
    const preview = list.slice(0, 3).map((a) => a.title || t(state.lang, "albums.untitledShort")).join(", ");
    const extra = list.length > 3 ? t(state.lang, "removeModal.more", { n: list.length - 3 }) : "";
    $("#rem-album-artist").textContent = `${preview}${extra}`;
  }
  const pdfLbl = $("#rem-album-pdf-label");
  const pdfSub = $("#rem-album-pdf-sub");
  if (list.length === 1) {
    if (pdfLbl) pdfLbl.textContent = t(state.lang, "removeModal.pdfSingle");
  } else {
    if (pdfLbl) pdfLbl.textContent = t(state.lang, "removeModal.pdfMulti");
    if (pdfSub) pdfSub.textContent = t(state.lang, "removeModal.pdfMultiSub");
  }
  const note = $("#rem-album-root-note");
  const hasConnectedRoot = list.some((a) => a.root_id != null);
  if (hasConnectedRoot) {
    const folderLabel = list.length === 1 && list[0].root_label ? ` (${list[0].root_label})` : "";
    note.textContent = list.length === 1
      ? t(state.lang, "removeModal.rootSingle", { label: folderLabel })
      : t(state.lang, "removeModal.rootMulti");
    note.hidden = false;
  } else {
    note.hidden = true;
    note.textContent = "";
  }
  const confirmBtn = $("#btn-confirm-remove-album");
  if (confirmBtn && !confirmBtn.disabled) {
    confirmBtn.textContent = list.length === 1
      ? t(state.lang, "removeModal.confirmSingle")
      : t(state.lang, "removeModal.confirmMulti", { n: list.length });
  }
}

function openRemoveAlbumsModal(albums) {
  const list = (Array.isArray(albums) ? albums : [albums]).filter(Boolean);
  if (!list.length) return;
  closeAlbumContextMenu();
  closeExportPopover();
  state.pendingRemoveAlbums = list;
  state.pendingRemoveAlbum = list[0];

  const pdfWrap = $("#rem-album-pdf-wrap");
  const pdfChk = $("#chk-rem-album-pdf");
  const pdfLbl = $("#rem-album-pdf-label");
  const pdfSub = $("#rem-album-pdf-sub");
  if (pdfChk) pdfChk.checked = false;
  if (pdfWrap) {
    if (list.length === 1) {
      const album = list[0];
      const aid = Number(album.id);
      const showSinglePdfOption = (pdfPath) => {
        if (!pdfPath) {
          pdfWrap.hidden = true;
          if (pdfSub) pdfSub.textContent = "";
          return;
        }
        const baseName = String(pdfPath).split(/[\\/]/).pop() || pdfPath;
        if (pdfLbl) pdfLbl.textContent = t(state.lang, "removeModal.pdfSingle");
        if (pdfSub) pdfSub.textContent = baseName;
        pdfWrap.hidden = false;
      };
      if (state.albumPdfPaths.has(aid) || album.pdf_path) {
        showSinglePdfOption(getKnownAlbumPdfPath(aid, album.pdf_path));
      } else {
        pdfWrap.hidden = true;
        if (pdfSub) pdfSub.textContent = "";
        if (api() && Number.isFinite(aid)) {
          api().get_album_detail(aid, "all", "", "num", false).then((det) => {
            if (!det || !det.ok || !det.album) return;
            const found = det.album.pdf_path || null;
            state.albumPdfPaths.set(aid, found);
            const stillSame = state.pendingRemoveAlbums.length === 1
              && Number(state.pendingRemoveAlbums[0].id) === aid
              && $("#remove-album-modal").classList.contains("open");
            if (stillSame) showSinglePdfOption(found);
          }).catch(() => {});
        }
      }
    } else {
      pdfWrap.hidden = false;
    }
  }

  const confirmBtn = $("#btn-confirm-remove-album");
  if (confirmBtn) confirmBtn.disabled = false;
  refreshRemoveAlbumModalI18n();
  $("#remove-album-modal").classList.add("open");
}

function openRemoveAlbumModal(album) {
  openRemoveAlbumsModal(album ? [album] : []);
}

function closeRemoveAlbumModal() {
  state.pendingRemoveAlbum = null;
  state.pendingRemoveAlbums = [];
  $("#remove-album-modal").classList.remove("open");
}

/* ==========================================================================
   DIAGNOSTIC JSON & GUIDED VERDICT ISSUE REPORTING
   ========================================================================== */
async function copyTextToClipboard(text) {
  const value = String(text || "");
  if (!value) return false;
  try {
    if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
      await navigator.clipboard.writeText(value);
      return true;
    }
  } catch (_) {
    // Fall back to execCommand below.
  }
  try {
    const ta = document.createElement("textarea");
    ta.value = value;
    ta.setAttribute("readonly", "");
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    ta.style.pointerEvents = "none";
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(ta);
    return ok;
  } catch (_) {
    return false;
  }
}

async function copyTrackDiagnosticJson(tr) {
  if (!tr || !api()) return false;
  const isLib = typeof tr.id === "number";
  const rawAlbumTracks = !isLib
    ? state.dropResults.map((x) => x.raw_result).filter(Boolean)
    : null;
  const res = await api().build_diagnostic_report({
    scope: "track",
    trackId: isLib ? tr.id : null,
    albumId: typeof tr.album_id === "number" ? tr.album_id : null,
    rawTrack: !isLib ? (tr.raw_result || null) : null,
    rawAlbumTracks,
    albumTitle: tr.album_title || (state.dropTarget ? state.dropTarget.split(/[\\/]/).pop() : ""),
  });
  if (!res || !res.ok || !res.json_pretty) {
    showToast((res && res.error) || t(state.lang, "toast.couldNotBuildTrackDiag"));
    return false;
  }
  const copied = await copyTextToClipboard(res.json_pretty);
  showToast(
    copied
      ? t(state.lang, "toast.copiedTrackDiagFull")
      : t(state.lang, "toast.couldNotCopyDiag")
  );
  return copied;
}

async function saveAlbumDiagnosticJson(opts = {}) {
  if (!api()) return null;
  const res = await api().save_diagnostic_json({
    scope: "album",
    albumId: opts.albumId == null ? null : Number(opts.albumId),
    rawAlbumTracks: Array.isArray(opts.rawAlbumTracks) ? opts.rawAlbumTracks : null,
    albumTitle: opts.albumTitle || "",
  });
  if (!res || res.cancelled) return res;
  if (res.ok) {
    showToast(t(state.lang, "toast.savedAlbumDiag", { filename: res.filename || "Diagnostic.json" }));
  } else {
    showToast(res.error || t(state.lang, "toast.couldNotSaveAlbumDiag"));
  }
  return res;
}

function closeReportVerdictModal() {
  state.pendingDiagnosticReport = null;
  $("#report-verdict-modal").classList.remove("open");
}

function refreshReportVerdictModalI18n() {
  const pending = state.pendingDiagnosticReport;
  if (!pending || !pending.report) return;
  const res = pending.report;
  const isAlbum = res.scope === "album";
  const offline = Boolean(res.offline_mode || (state.settings && state.settings.offline_mode));

  $("#rep-modal-title").textContent = t(state.lang, isAlbum ? "report.titleAlbum" : "report.titleTrack");
  $("#rep-modal-sub").textContent = pending.label || res.suggested_filename || "";
  $("#rep-private-email").textContent = res.private_email || "flac-verifier@pm.me";

  const step1Title = $("#rep-step1-title");
  const step1Desc = $("#rep-step1-desc");
  const step1Btn = $("#btn-rep-step1-action");
  const step1Status = $("#rep-step1-status");

  if (isAlbum) {
    step1Title.textContent = t(state.lang, "report.step1AlbumTitle");
    step1Desc.textContent = t(state.lang, "report.step1AlbumDesc", { filename: res.suggested_filename });
    step1Btn.textContent = t(state.lang, "report.step1AlbumBtn");
    if (!step1Status.hidden && pending.savedFilename) {
      step1Status.textContent = t(state.lang, "report.statusSaved", { filename: pending.savedFilename });
    }
  } else {
    step1Title.textContent = t(state.lang, "report.step1TrackTitle");
    step1Desc.textContent = t(
      state.lang,
      res.json_prefilled ? "report.step1TrackDescPrefilled" : "report.step1TrackDescCap"
    );
    step1Btn.textContent = t(state.lang, "report.step1TrackBtn");
    if (!step1Status.hidden) {
      step1Status.textContent = t(state.lang, "report.statusCopied");
    }
  }

  const step3Desc = $("#rep-step3-desc");
  if (offline) {
    step3Desc.textContent = t(state.lang, "report.step3DescOffline");
  } else {
    step3Desc.textContent = isAlbum
      ? t(state.lang, "report.step3DescAlbum", { filename: res.suggested_filename })
      : t(state.lang, res.json_prefilled ? "report.step3DescTrackPrefilled" : "report.step3DescTrackManual");
  }
}

async function openReportVerdictModal(opts = {}) {
  if (!api()) return;
  const res = await api().build_diagnostic_report({
    scope: opts.scope || "track",
    trackId: opts.trackId == null ? null : Number(opts.trackId),
    albumId: opts.albumId == null ? null : Number(opts.albumId),
    rawTrack: opts.rawTrack || null,
    rawAlbumTracks: Array.isArray(opts.rawAlbumTracks) ? opts.rawAlbumTracks : null,
    albumTitle: opts.albumTitle || "",
  });
  if (!res || !res.ok) {
    showToast((res && res.error) || t(state.lang, "toast.couldNotPrepareDiag"));
    return;
  }

  state.pendingDiagnosticReport = { ...opts, report: res, savedFilename: "" };
  const isAlbum = res.scope === "album";
  const offline = Boolean(res.offline_mode || (state.settings && state.settings.offline_mode));

  const step1Btn = $("#btn-rep-step1-action");
  const step1Status = $("#rep-step1-status");
  step1Status.hidden = true;
  step1Status.textContent = "";

  if (isAlbum) {
    step1Btn.onclick = async () => {
      const saved = await saveAlbumDiagnosticJson(opts);
      if (saved && saved.ok) {
        if (state.pendingDiagnosticReport) state.pendingDiagnosticReport.savedFilename = saved.filename;
        step1Status.textContent = t(state.lang, "report.statusSaved", { filename: saved.filename });
        step1Status.hidden = false;
      }
    };
  } else {
    step1Btn.onclick = async () => {
      const copied = await copyTextToClipboard(res.json_pretty);
      if (copied) {
        step1Status.textContent = t(state.lang, "report.statusCopied");
        step1Status.hidden = false;
        showToast(t(state.lang, "toast.copiedTrackDiag"));
      } else {
        showToast(t(state.lang, "toast.couldNotCopyDiagShort"));
      }
    };
  }

  const onlineActions = $("#rep-online-actions");
  const offlineBox = $("#rep-offline-box");
  const offlineInput = $("#rep-offline-url");
  const openBtn = $("#btn-rep-open-github");

  if (offline) {
    onlineActions.hidden = true;
    offlineBox.hidden = false;
    offlineInput.value = res.issue_url || "";
  } else {
    onlineActions.hidden = false;
    offlineBox.hidden = true;
    offlineInput.value = res.issue_url || "";
    openBtn.onclick = async () => {
      if (!isAlbum && res.json_pretty) {
        await copyTextToClipboard(res.json_pretty);
      }
      const opened = await api().open_verdict_issue_url(res.issue_url);
      if (opened && opened.offline_mode) {
        onlineActions.hidden = true;
        offlineBox.hidden = false;
        offlineInput.value = opened.url || res.issue_url || "";
        showToast(t(state.lang, "toast.offlineCopyStep3"));
      } else if (opened && opened.ok) {
        showToast(
          t(state.lang, isAlbum ? "toast.openedGithubAlbum" : "toast.copiedAndOpenedGithub")
        );
      } else {
        showToast((opened && opened.error) || t(state.lang, "toast.couldNotOpenGithub"));
      }
    };
  }

  refreshReportVerdictModalI18n();
  $("#report-verdict-modal").classList.add("open");
}

async function confirmRemoveAlbum() {
  const albums = state.pendingRemoveAlbums.length
    ? state.pendingRemoveAlbums
    : (state.pendingRemoveAlbum ? [state.pendingRemoveAlbum] : []);
  if (!albums.length || !api()) return;
  const ids = albums.map((a) => Number(a.id));
  const pdfWrap = $("#rem-album-pdf-wrap");
  const pdfChk = $("#chk-rem-album-pdf");
  const deletePdf = Boolean(pdfWrap && !pdfWrap.hidden && pdfChk && pdfChk.checked);
  const btn = $("#btn-confirm-remove-album");
  btn.disabled = true;
  btn.textContent = t(state.lang, "removeModal.removing");
  try {
    const res = ids.length > 1 && typeof api().remove_albums === "function"
      ? await api().remove_albums(ids, deletePdf)
      : await api().remove_album(ids[0], deletePdf);
    if (res && res.ok) {
      const removedSet = new Set(ids);
      for (const id of ids) state.albumPdfPaths.delete(id);
      const removedLabel = albums.length === 1
        ? `"${albums[0].title || "album"}"`
        : t(state.lang, "removeModal.selectedTitle", { n: albums.length });
      const deletedPdfs = Number(res.deleted_pdfs || 0);
      closeRemoveAlbumModal();
      exitAlbumSelectMode(true);
      state.roots = res.roots || state.roots;
      state.counts = res.counts || state.counts;
      state.outdated = res.outdated || state.outdated;
      renderSidebarChrome();
      if (state.selectedTrack && removedSet.has(Number(state.selectedTrack.album_id))) {
        closeInspector();
      }
      if (state.lastOpenedAlbumId != null && removedSet.has(Number(state.lastOpenedAlbumId))) {
        state.lastOpenedAlbumId = null;
      }
      let refreshOpts = state.view === "albums" ? { preserveScroll: true } : {};
      if (state.view === "album_detail" && removedSet.has(Number(state.albumId))) {
        const ret = state.albumsReturnState;
        state.view = "albums";
        state.albumId = null;
        state.activeAlbum = null;
        if (ret) {
          state.rootFilter = ret.rootFilter ?? null;
          state.pill = ret.pill || "all";
          state.search = ret.search ?? "";
          const searchEl = $("#search-input");
          if (searchEl) searchEl.value = state.search;
          updatePillUI();
          refreshOpts = {
            restoreScrollTop: ret.scrollTop ?? 0,
            restoreAlbumId: null,
            restoreAlbumsView: ret.albumsView || state.albumsView,
          };
        } else {
          refreshOpts = { resetScroll: true };
        }
      }
      await refreshCurrentView(refreshOpts);
      if (deletedPdfs > 0) {
        showToast(t(state.lang, "toast.removedAlbumAndPdfs", {
          label: removedLabel,
          n: deletedPdfs,
          pdfWord: t(state.lang, deletedPdfs === 1 ? "toast.pdfWordOne" : "toast.pdfWordMany"),
        }));
      } else {
        showToast(t(state.lang, "toast.removedAlbum", { label: removedLabel }));
      }
    } else {
      btn.disabled = false;
      btn.textContent = albums.length === 1
        ? t(state.lang, "removeModal.confirmSingle")
        : t(state.lang, "removeModal.confirmMulti", { n: albums.length });
      showToast((res && res.error) || t(state.lang, "toast.couldNotRemoveAlbum"));
    }
  } catch (err) {
    btn.disabled = false;
    btn.textContent = albums.length === 1
      ? t(state.lang, "removeModal.confirmSingle")
      : t(state.lang, "removeModal.confirmMulti", { n: albums.length });
    showToast(String(err || t(state.lang, "toast.couldNotRemoveAlbum")));
  }
}

function closeExportPopover() {
  const pop = $("#export-popover");
  const btn = $("#btn-export");
  if (pop) pop.hidden = true;
  if (btn) btn.setAttribute("aria-expanded", "false");
}

function toggleExportPopover() {
  const pop = $("#export-popover");
  const btn = $("#btn-export");
  if (!pop || !btn) return;
  closeAlbumContextMenu();
  closeTrackContextMenu();
  const willOpen = pop.hidden;
  pop.hidden = !willOpen;
  btn.setAttribute("aria-expanded", willOpen ? "true" : "false");
}

async function runTrackExport(fmt) {
  closeExportPopover();
  if (!api()) return;
  const format = fmt === "json" ? "json" : "csv";
  const viewKey = state.smartFilter || (state.view === "needs_review" ? "needs_review" : "all");
  const res = await api().export_tracks(
    format,
    viewKey,
    state.view === "album_detail" ? state.albumId : null,
    state.rootFilter,
    state.pill,
    state.search,
    null
  );
  if (res && res.ok) {
    showToast(t(state.lang, "toast.exportedRows", { n: res.count, fmt: format.toUpperCase() }));
  } else if (res && !res.cancelled) {
    showToast(res.error || t(state.lang, "toast.exportFailed"));
  }
}

function renderAlbumsGrid(opts = {}) {
  closeAlbumContextMenu();
  detachVirtualScroll();
  const vp = $("#viewport");
  const prevScrollTop = vp ? Number(vp.scrollTop || 0) : 0;
  if (!state.albums.length) {
    vp.innerHTML = `<div style="padding:56px 24px;text-align:center;color:var(--text-tertiary)">${esc(t(state.lang, "albums.empty"))}</div>`;
    applyAlbumsScrollPosition(vp, { ...opts, prevScrollTop });
    return;
  }
  const actionsTitle = t(state.lang, "albums.actionsTitle");
  const missingLabel = t(state.lang, "albums.badgeMissing");
  const missingTitle = t(state.lang, "albums.badgeMissingTitle");
  const cards = state.albums.map((a) => {
    const health = albumHealthBadge(a);
    const issue = getAlbumIssueSummary(a);
    const badgeLabel = issue.issueCount > 0 && issue.pctLabel
      ? `${health.label} · ${issue.pctLabel}`
      : health.label;
    const badgeTitleAttr = issue.title ? ` title="${esc(issue.title)}"` : "";
    const seed = `${a.artist || ""}-${a.title || ""}`;
    const isSel = state.albumSelectMode && state.selectedAlbumIds.has(Number(a.id));
    const isLastOpened = state.lastOpenedAlbumId != null && Number(a.id) === Number(state.lastOpenedAlbumId);
    const isMissing = Boolean(a.is_missing);
    const checkHTML = state.albumSelectMode
      ? `<span class="album-select-check" aria-hidden="true"><svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3"><path d="M20 6 9 17l-5-5"/></svg></span>`
      : "";
    const missingHTML = isMissing
      ? `<span class="album-missing-badge" title="${esc(missingTitle)}">${esc(missingLabel)}</span>`
      : "";
    return `
      <div class="album-card${isSel ? " is-selected" : ""}${isLastOpened ? " is-last-opened" : ""}${isMissing ? " album-missing" : ""}" role="button" tabindex="0" data-open-album="${a.id}"${isMissing ? ` title="${esc(missingTitle)}"` : ""}>
        <div class="album-cover-wrap">
          ${renderCoverHTML(a.cover_hash, seed)}
          ${checkHTML}
          <button type="button" class="album-more-btn" data-album-menu="${a.id}" title="${esc(actionsTitle)}" aria-label="${esc(actionsTitle)}">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor"><circle cx="5" cy="12" r="2"/><circle cx="12" cy="12" r="2"/><circle cx="19" cy="12" r="2"/></svg>
          </button>
          ${missingHTML}
          <span class="album-badge"${badgeTitleAttr}><i class="chip-dot" style="background:${health.dot}"></i>${esc(badgeLabel)}</span>
        </div>
        <div class="album-title" title="${esc(a.title)}">${esc(a.title)}</div>
        <div class="album-artist" title="${esc(a.artist)}">${esc(a.artist)}</div>
        <div class="album-foot">
          <span>${esc(formatAlbumFormat(a.bit_depth, a.sample_rate))}</span>
          <span>${esc(a.year || t(state.lang, "albums.footTracks", { n: a.track_count }))}</span>
        </div>
      </div>`;
  }).join("");

  vp.innerHTML = `<div class="albums-wrap"><div class="albums-grid">${cards}</div></div>`;
  attachCoverFallbacks(vp);
  const grid = vp.querySelector(".albums-grid");
  if (grid) {
    grid.onmousedown = (e) => {
      if (e.shiftKey && e.target.closest("[data-open-album]")) {
        e.preventDefault();
      }
    };
    grid.onclick = (e) => {
      const btn = e.target.closest("[data-album-menu]");
      if (btn) {
        e.stopPropagation();
        const aid = Number(btn.dataset.albumMenu);
        if (state.ctxMenuAlbumId === aid && !$("#album-ctx-menu").hidden) {
          closeAlbumContextMenu();
        } else {
          openAlbumContextMenu(findAlbumById(aid), { anchorEl: btn });
        }
        return;
      }
      const card = e.target.closest("[data-open-album]");
      if (!card) return;
      if (e.shiftKey) {
        window.getSelection()?.removeAllRanges();
      }
      const aid = Number(card.dataset.openAlbum);
      if (state.albumSelectMode || e.ctrlKey || e.metaKey) {
        e.preventDefault();
        if (!state.albumSelectMode) enterAlbumSelectMode(aid);
        else toggleAlbumSelection(aid, e.shiftKey);
        return;
      }
      openAlbumById(aid);
    };
    grid.onkeydown = (e) => {
      if (e.key !== "Enter" && e.key !== " ") return;
      if (e.target.closest("[data-album-menu]")) return;
      const card = e.target.closest("[data-open-album]");
      if (!card) return;
      e.preventDefault();
      const aid = Number(card.dataset.openAlbum);
      if (state.albumSelectMode) toggleAlbumSelection(aid, e.shiftKey);
      else openAlbumById(aid);
    };
    grid.oncontextmenu = (e) => {
      const card = e.target.closest("[data-open-album]");
      if (!card) return;
      e.preventDefault();
      openAlbumContextMenu(findAlbumById(card.dataset.openAlbum), { x: e.clientX, y: e.clientY });
    };
  }
  applyAlbumsScrollPosition(vp, { ...opts, prevScrollTop });
}

function renderAlbumsList(opts = {}) {
  closeAlbumContextMenu();
  detachVirtualScroll();
  const vp = $("#viewport");
  const prevScrollTop = vp ? Number(vp.scrollTop || 0) : 0;
  if (!state.albums.length) {
    vp.innerHTML = `<div style="padding:56px 24px;text-align:center;color:var(--text-tertiary)">${esc(t(state.lang, "albums.empty"))}</div>`;
    applyAlbumsScrollPosition(vp, { ...opts, prevScrollTop });
    return;
  }
  const actionsTitle = t(state.lang, "albums.actionsTitle");
  const missingLabel = t(state.lang, "albums.badgeMissing");
  const missingTitle = t(state.lang, "albums.badgeMissingTitle");
  const rowsHTML = state.albums.map((a) => {
    const health = albumHealthBadge(a);
    const issue = getAlbumIssueSummary(a);
    const seed = `${a.artist || ""}-${a.title || ""}`;
    const trkCount = Number(a.track_count || 0);
    const isSel = state.albumSelectMode && state.selectedAlbumIds.has(Number(a.id));
    const isLastOpened = state.lastOpenedAlbumId != null && Number(a.id) === Number(state.lastOpenedAlbumId);
    const isMissing = Boolean(a.is_missing);
    const checkHTML = state.albumSelectMode
      ? `<span class="album-row-check" aria-hidden="true"><svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3"><path d="M20 6 9 17l-5-5"/></svg></span>`
      : "";
    const missingChipHTML = isMissing
      ? `<span class="chip missing-chip" title="${esc(missingTitle)}">${esc(missingLabel)}</span>`
      : "";
    const issueMetaHTML = issue.issueCount > 0 && issue.pctLabel
      ? `<span class="album-issue-meta mono">${esc(issue.pctLabel)} (${issue.issueCount}/${trkCount})</span>`
      : "";
    const verdictTitleAttr = issue.title ? ` title="${esc(issue.title)}"` : "";
    return `
      <tr class="album-list-row${isSel ? " is-selected" : ""}${isLastOpened ? " is-last-opened" : ""}${isMissing ? " album-missing" : ""}" data-open-album="${a.id}">
        <td>
          <div class="cell-track">
            ${checkHTML}
            <div class="album-list-cover">${renderCoverHTML(a.cover_hash, seed)}</div>
            <div class="track-text">
              <div class="track-name" title="${esc(a.title)}">${esc(a.title)}${missingChipHTML}</div>
              <div class="track-sub" title="${esc(a.artist)}">${esc(a.artist || t(state.lang, "albums.unknownArtist"))}</div>
            </div>
          </div>
        </td>
        <td class="mono" style="color:var(--text-secondary)">${esc(formatAlbumFormat(a.bit_depth, a.sample_rate))}</td>
        <td class="mono" style="color:var(--text-tertiary)">${esc(a.year || "—")}</td>
        <td class="right mono" style="color:var(--text-secondary)">${trkCount}</td>
        <td class="right"${verdictTitleAttr}><div class="album-verdict-cell"><span class="chip ${health.cls}"><i class="chip-dot"></i>${esc(health.label)}</span>${issueMetaHTML}</div></td>
        <td class="right">
          <button type="button" class="album-row-more-btn" data-album-menu="${a.id}" title="${esc(actionsTitle)}" aria-label="${esc(actionsTitle)}">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor"><circle cx="5" cy="12" r="2"/><circle cx="12" cy="12" r="2"/><circle cx="19" cy="12" r="2"/></svg>
          </button>
        </td>
      </tr>`;
  }).join("");

  const sortMark = (k) => (state.albumsSort === k ? (state.albumsSortDesc ? " ↓" : " ↑") : "");
  const sortedCls = (k) => (state.albumsSort === k ? "sorted" : "");
  vp.innerHTML = `
    <table class="albums-list-table">
      <thead>
        <tr>
          <th class="${sortedCls("artist")}" data-album-sort="artist">${esc(t(state.lang, "albums.colAlbumArtist"))}${sortMark("artist")}</th>
          <th class="${sortedCls("format")}" style="width:112px" data-album-sort="format">${esc(t(state.lang, "albums.colFormat"))}${sortMark("format")}</th>
          <th class="${sortedCls("year")}" style="width:74px" data-album-sort="year">${esc(t(state.lang, "albums.colYear"))}${sortMark("year")}</th>
          <th class="right ${sortedCls("tracks")}" style="width:78px" data-album-sort="tracks">${esc(t(state.lang, "albums.colTracks"))}${sortMark("tracks")}</th>
          <th class="right ${sortedCls("flagged") || sortedCls("issue_pct")}" style="width:228px">
            <span class="th-sort-btn ${sortedCls("flagged")}" data-album-sort="flagged" title="${esc(t(state.lang, "subbar.sortFlagged"))}">${esc(t(state.lang, "albums.colVerdict"))}${sortMark("flagged")}</span><span class="th-sort-sep">·</span><span class="th-sort-btn ${sortedCls("issue_pct")}" data-album-sort="issue_pct" title="${esc(t(state.lang, "subbar.sortIssuePct"))}">${esc(t(state.lang, "albums.colIssuePct"))}${sortMark("issue_pct")}</span>
          </th>
          <th style="width:44px"></th>
        </tr>
      </thead>
      <tbody>${rowsHTML}</tbody>
    </table>`;
  attachCoverFallbacks(vp);
  const thead = vp.querySelector(".albums-list-table thead");
  if (thead) {
    thead.onclick = (e) => {
      const target = e.target.closest("[data-album-sort]");
      if (target) setAlbumsSort(target.dataset.albumSort);
    };
  }
  const tbody = vp.querySelector(".albums-list-table tbody");
  if (tbody) {
    tbody.onmousedown = (e) => {
      if (e.shiftKey && e.target.closest("[data-open-album]")) {
        e.preventDefault();
      }
    };
    tbody.onclick = (e) => {
      const btn = e.target.closest("[data-album-menu]");
      if (btn) {
        e.stopPropagation();
        const aid = Number(btn.dataset.albumMenu);
        if (state.ctxMenuAlbumId === aid && !$("#album-ctx-menu").hidden) {
          closeAlbumContextMenu();
        } else {
          openAlbumContextMenu(findAlbumById(aid), { anchorEl: btn });
        }
        return;
      }
      const row = e.target.closest("[data-open-album]");
      if (!row) return;
      if (e.shiftKey) {
        window.getSelection()?.removeAllRanges();
      }
      const aid = Number(row.dataset.openAlbum);
      if (state.albumSelectMode || e.ctrlKey || e.metaKey) {
        e.preventDefault();
        if (!state.albumSelectMode) enterAlbumSelectMode(aid);
        else toggleAlbumSelection(aid, e.shiftKey);
        return;
      }
      openAlbumById(aid);
    };
    tbody.oncontextmenu = (e) => {
      const row = e.target.closest("[data-open-album]");
      if (!row) return;
      e.preventDefault();
      openAlbumContextMenu(findAlbumById(row.dataset.openAlbum), { x: e.clientX, y: e.clientY });
    };
  }
  applyAlbumsScrollPosition(vp, { ...opts, prevScrollTop });
}

function getKnownAlbumPdfPath(albumId, fallbackPath = null) {
  if (albumId != null) {
    const key = Number(albumId);
    if (state.albumPdfPaths.has(key)) {
      return state.albumPdfPaths.get(key) || null;
    }
  }
  return fallbackPath || null;
}

function closeAlbumPdfPopover() {
  const pop = $("#alb-pdf-popover");
  const btn = $("#btn-alb-pdf-caret");
  if (pop) pop.hidden = true;
  if (btn) btn.setAttribute("aria-expanded", "false");
}

function updateInspectorPdfButton() {
  const lbl = $("#lbl-insp-pdf");
  const btn = $("#btn-pdf");
  if (!lbl || !btn) return;
  const tr = state.selectedTrack;
  const hasExisting = tr
    ? (typeof tr.album_id === "number"
      ? Boolean(getKnownAlbumPdfPath(tr.album_id))
      : Boolean(state.dropPdfs && state.dropPdfs[0]))
    : false;
  lbl.textContent = hasExisting ? t(state.lang, "insp.openPdf") : t(state.lang, "insp.pdf");
  btn.title = hasExisting ? t(state.lang, "insp.openPdfTitle") : t(state.lang, "insp.pdfTitle");
}

function clearMissingAlbumPdf(albumId) {
  if (albumId == null) return;
  const key = Number(albumId);
  state.albumPdfPaths.set(key, null);
  if (state.activeAlbum && Number(state.activeAlbum.id) === key) {
    state.activeAlbum.pdf_path = null;
    if (state.view === "album_detail") renderAlbumDetail({ preserveScroll: true });
  }
  updateInspectorPdfButton();
}

function renderAlbumDetail(opts = {}) {
  closeAlbumContextMenu();
  closeTrackContextMenu();
  closeAlbumPdfPopover();
  const alb = state.activeAlbum;
  if (!alb) return;
  const bad = Number(alb.flagged_count || 0);
  const warn = Number(alb.suspicious_count || 0);
  const indet = Number(alb.indeterminate_count || 0);
  const rev = Number(alb.reviewed_count || 0);
  const badgeCls = bad > 0 ? "bad" : (warn > 0 ? "warn" : ((indet > 0 || rev > 0) ? "neutral" : "ok"));
  const badgeTxt = bad > 0
    ? t(state.lang, "albums.badgeFlagged", { n: bad })
    : (warn > 0
      ? t(state.lang, "albums.badgeSuspicious", { n: warn })
      : (indet > 0
        ? t(state.lang, "albums.badgeIndeterminate", { n: indet })
        : (rev > 0 ? t(state.lang, "albums.badgeReviewed", { n: rev }) : t(state.lang, "albums.badgeVerified"))));
  const seed = `${alb.artist || ""}-${alb.title || ""}`;
  const kickerParts = [
    formatAlbumFormat(alb.bit_depth, alb.sample_rate),
    alb.year || null,
    alb.root_label || null,
  ].filter(Boolean);
  const existingPdfPath = getKnownAlbumPdfPath(alb.id, alb.pdf_path);

  const pdfActionsHTML = existingPdfPath
    ? `
        <div class="alb-pdf-split-wrap" id="alb-pdf-menu-wrap">
          <button type="button" class="btn-secondary alb-pdf-split-main" id="btn-alb-pdf-open" title="${esc(t(state.lang, "albumDetail.openPdfTitle"))}">${esc(t(state.lang, "albumDetail.openPdf"))}</button>
          <button type="button" class="btn-secondary alb-pdf-split-caret" id="btn-alb-pdf-caret" aria-haspopup="menu" aria-expanded="false" title="${esc(t(state.lang, "albumDetail.morePdfTitle"))}">
            <svg class="btn-caret" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="m6 9 6 6 6-6"/></svg>
          </button>
          <div class="popover-menu alb-pdf-popover" id="alb-pdf-popover" role="menu" hidden>
            <button type="button" class="ctx-item" role="menuitem" id="btn-alb-pdf-reveal">${esc(t(state.lang, "albumDetail.revealPdf"))}</button>
            <button type="button" class="ctx-item" role="menuitem" id="btn-alb-pdf-regen">${esc(t(state.lang, "albumDetail.regenPdf"))}</button>
            <button type="button" class="ctx-item" role="menuitem" id="btn-alb-pdf-custom">${esc(t(state.lang, "albumDetail.savePdfTo"))}</button>
          </div>
        </div>`
    : `
        <button class="btn-secondary" id="btn-alb-pdf">${esc(t(state.lang, "albumDetail.genPdf"))}</button>
        <button class="btn-ghost" id="btn-alb-pdf-custom">${esc(t(state.lang, "albumDetail.savePdfTo"))}</button>`;

  const coherenceTxt = alb.coherence_summary ? translateCoherenceSummary(state.lang, alb.coherence_summary) : "";
  const heroHTML = `
    <section class="album-hero">
      <div class="album-hero-cover">${renderCoverHTML(alb.cover_hash, seed)}</div>
      <div class="album-hero-info">
        <div class="album-hero-kicker">${esc(kickerParts.join(" · "))}</div>
        <h1 class="album-hero-title">${esc(alb.title)}</h1>
        <div class="album-hero-artist">${esc(alb.artist)}</div>
        <div class="album-hero-facts">
          <span class="chip ${badgeCls}"><i class="chip-dot"></i>${esc(badgeTxt)}</span>
          ${coherenceTxt ? `<span class="fact-pill">${esc(coherenceTxt)}</span>` : ""}
        </div>
      </div>
      <div class="album-hero-actions">
        ${pdfActionsHTML}
        <button class="btn-secondary" id="btn-alb-save-diag" title="${esc(t(state.lang, "albumDetail.saveDiagTitle"))}">${esc(t(state.lang, "albumDetail.saveDiag"))}</button>
        <button class="btn-ghost" id="btn-alb-report-issue" title="${esc(t(state.lang, "albumDetail.reportIssueTitle"))}">${esc(t(state.lang, "albumDetail.reportIssue"))}</button>
        <button class="btn-ghost" id="btn-alb-rescan">${esc(t(state.lang, "albumDetail.reverify"))}</button>
        <button class="btn-ghost btn-ghost-danger" id="btn-alb-remove">${esc(t(state.lang, "albumDetail.remove"))}</button>
      </div>
    </section>`;

  renderVirtualizedTrackTable(state.tracks, false, heroHTML, opts);
  const vp = $("#viewport");
  attachCoverFallbacks(vp);

  const runGenerateDefaultPdf = async () => {
    if (!api()) return;
    closeAlbumPdfPopover();
    showToast(t(state.lang, "toast.generatingAlbumPdf"));
    await api().generate_album_pdf(alb.id, "album", "");
  };
  const runSaveCustomPdf = async () => {
    if (!api()) return;
    closeAlbumPdfPopover();
    const res = await api().generate_album_pdf(alb.id, "custom", "");
    if (res && !res.cancelled) showToast(t(state.lang, "toast.generatingPdfInFolder"));
  };

  if (existingPdfPath) {
    $("#btn-alb-pdf-open").onclick = async () => {
      if (!api()) return;
      closeAlbumPdfPopover();
      const res = await api().open_external_path(existingPdfPath);
      if (res && !res.ok) {
        clearMissingAlbumPdf(alb.id);
        showToast(t(state.lang, "toast.pdfMovedOrDeleted"));
      }
    };
    $("#btn-alb-pdf-caret").onclick = (e) => {
      e.stopPropagation();
      const pop = $("#alb-pdf-popover");
      if (!pop) return;
      const open = pop.hidden;
      closeExportPopover();
      closeAlbumContextMenu();
      closeTrackContextMenu();
      pop.hidden = !open;
      $("#btn-alb-pdf-caret").setAttribute("aria-expanded", open ? "true" : "false");
    };
    $("#btn-alb-pdf-reveal").onclick = async () => {
      if (!api()) return;
      closeAlbumPdfPopover();
      const res = await api().reveal_in_explorer(existingPdfPath);
      if (res && !res.ok) {
        clearMissingAlbumPdf(alb.id);
        showToast(res.error || t(state.lang, "toast.pdfMissingDisk"));
      }
    };
    $("#btn-alb-pdf-regen").onclick = runGenerateDefaultPdf;
    $("#btn-alb-pdf-custom").onclick = runSaveCustomPdf;
  } else {
    $("#btn-alb-pdf").onclick = runGenerateDefaultPdf;
    $("#btn-alb-pdf-custom").onclick = runSaveCustomPdf;
  }

  $("#btn-alb-save-diag").onclick = () => {
    closeAlbumPdfPopover();
    saveAlbumDiagnosticJson({ albumId: alb.id, albumTitle: alb.title || "" });
  };
  $("#btn-alb-report-issue").onclick = () => {
    closeAlbumPdfPopover();
    openReportVerdictModal({
      scope: "album",
      albumId: alb.id,
      albumTitle: alb.title || "",
      label: alb.title || "Album",
    });
  };
  $("#btn-alb-rescan").onclick = async () => {
    if (!api()) return;
    closeAlbumPdfPopover();
    const res = await api().reverify_album(alb.id);
    if (res.ok) {
      clearMissingAlbumPdf(alb.id);
      showToast(t(state.lang, "toast.queuedAlbum", { title: alb.title }));
    } else {
      showToast(res.error || t(state.lang, "toast.couldNotReverifyAlbum"));
    }
  };
  $("#btn-alb-remove").onclick = () => {
    closeAlbumPdfPopover();
    openRemoveAlbumModal(alb);
  };
}

/* ==========================================================================
   TRACK MULTI-SELECTION, CONTEXT MENU & VIRTUALIZED TRACK TABLE
   ========================================================================== */
function isTrackTableView() {
  return (
    state.view === "needs_review" ||
    state.view === "tracks" ||
    state.view === "album_detail"
  );
}

function updateTrackSelectBar() {
  const bar = $("#tracks-select-bar");
  if (!bar) return;
  const visible =
    isTrackTableView() &&
    (state.trackSelectMode || state.selectedTrackIds.size > 1);
  bar.hidden = !visible;
  if (!visible) return;
  const selectedTracks = state.tracks.filter((t) =>
    state.selectedTrackIds.has(Number(t.id))
  );
  const n = selectedTracks.length || state.selectedTrackIds.size;
  $("#sel-tracks-count").textContent = t(state.lang, "select.count", { n });
  const revBtn = $("#btn-sel-tracks-review");
  const unrevBtn = $("#btn-sel-tracks-unreview");
  if (n === 0) {
    if (revBtn) {
      revBtn.hidden = false;
      revBtn.disabled = true;
    }
    if (unrevBtn) {
      unrevBtn.hidden = true;
      unrevBtn.disabled = true;
    }
    return;
  }
  const anyUnreviewed = selectedTracks.some((t) => !t.reviewed);
  const anyReviewed = selectedTracks.some((t) => !!t.reviewed);
  if (revBtn) {
    revBtn.hidden = !anyUnreviewed;
    revBtn.disabled = !anyUnreviewed;
  }
  if (unrevBtn) {
    unrevBtn.hidden = !anyReviewed;
    unrevBtn.disabled = !anyReviewed;
  }
}

function enterTrackSelectMode(initialTrackId = null) {
  state.trackSelectMode = true;
  const id = initialTrackId != null ? Number(initialTrackId) : null;
  if (id != null && Number.isFinite(id)) {
    state.selectedTrackIds.add(id);
    state.lastClickedTrackId = id;
    state.trackSelectionRev++;
  }
  updateTrackSelectBar();
  if (typeof repaintTrackTable === "function") {
    repaintTrackTable();
  }
}

function clearTrackSelection({ repaint = true, keepMode = false } = {}) {
  const hadAny =
    state.selectedTrackIds.size > 0 ||
    state.ctxMenuTrackIds.length > 0 ||
    state.lastClickedTrackId != null ||
    (!keepMode && state.trackSelectMode);
  if (!keepMode) state.trackSelectMode = false;
  state.selectedTrackIds.clear();
  state.lastClickedTrackId = null;
  state.ctxMenuTrackIds = [];
  closeTrackContextMenu();
  if (hadAny) state.trackSelectionRev++;
  updateTrackSelectBar();
  if (repaint && typeof repaintTrackTable === "function") {
    repaintTrackTable();
  }
}

function exitTrackSelectMode({ repaint = true } = {}) {
  clearTrackSelection({ repaint, keepMode: false });
}

function collapseTrackSelectionToActive({ repaint = true } = {}) {
  const activeId =
    state.selectedTrack && typeof state.selectedTrack.id === "number"
      ? Number(state.selectedTrack.id)
      : null;
  const activeVisible =
    activeId != null && state.tracks.some((t) => Number(t.id) === activeId);
  state.selectedTrackIds.clear();
  if (activeVisible) {
    state.selectedTrackIds.add(activeId);
    state.lastClickedTrackId = activeId;
  } else {
    state.lastClickedTrackId = null;
  }
  state.ctxMenuTrackIds = [];
  closeTrackContextMenu();
  state.trackSelectionRev++;
  updateTrackSelectBar();
  if (repaint && typeof repaintTrackTable === "function") {
    repaintTrackTable();
  }
}

function selectAllVisibleTracks() {
  if (!isTrackTableView() || !state.tracks.length) return;
  state.selectedTrackIds = new Set(
    state.tracks.map((t) => Number(t.id)).filter(Number.isFinite)
  );
  state.trackSelectionRev++;
  updateTrackSelectBar();
  if (typeof repaintTrackTable === "function") repaintTrackTable();
}

function pruneTrackSelection() {
  const validIds = new Set(
    state.tracks.map((t) => Number(t.id)).filter(Number.isFinite)
  );
  let changed = false;
  for (const id of Array.from(state.selectedTrackIds)) {
    if (!validIds.has(Number(id))) {
      state.selectedTrackIds.delete(id);
      changed = true;
    }
  }
  const filteredCtx = state.ctxMenuTrackIds.filter((id) =>
    validIds.has(Number(id))
  );
  if (filteredCtx.length !== state.ctxMenuTrackIds.length) {
    state.ctxMenuTrackIds = filteredCtx;
  }
  if (
    state.lastClickedTrackId != null &&
    !validIds.has(Number(state.lastClickedTrackId))
  ) {
    state.lastClickedTrackId = null;
  }
  if (changed) state.trackSelectionRev++;
  updateTrackSelectBar();
}

function closeTrackContextMenu() {
  const menu = $("#track-ctx-menu");
  if (menu) menu.hidden = true;
  state.ctxMenuTrackIds = [];
}

function openTrackContextMenu(trackIds, pos) {
  closeExportPopover();
  closeAlbumPdfPopover();
  closeAlbumContextMenu();
  closeTrackContextMenu();
  const menu = $("#track-ctx-menu");
  if (!menu) return;

  const ids = (Array.isArray(trackIds) ? trackIds : [trackIds])
    .map(Number)
    .filter(Number.isFinite);
  const byId = new Map(state.tracks.map((t) => [Number(t.id), t]));
  const targetTracks = ids.map((id) => byId.get(id)).filter(Boolean);
  if (!targetTracks.length) return;

  state.ctxMenuTrackIds = targetTracks.map((t) => Number(t.id));
  const count = targetTracks.length;
  const anyUnreviewed = targetTracks.some((t) => !t.reviewed);
  const anyReviewed = targetTracks.some((t) => !!t.reviewed);

  let html = "";
  if (count === 1) {
    const tr = targetTracks[0];
    html += `<button type="button" class="ctx-item" role="menuitem" data-tctx-action="inspect">${esc(t(state.lang, "ctx.inspectTrack"))}</button>`;
    if (anyUnreviewed) {
      html += `<button type="button" class="ctx-item" role="menuitem" data-tctx-action="review">${esc(t(state.lang, "ctx.markReviewed"))}</button>`;
    }
    if (anyReviewed) {
      html += `<button type="button" class="ctx-item" role="menuitem" data-tctx-action="unreview">${esc(t(state.lang, "ctx.restoreFlag"))}</button>`;
    }
    html += `<button type="button" class="ctx-item" role="menuitem" data-tctx-action="select">${esc(t(state.lang, "ctx.selectMultipleTracks"))}</button>`;
    html += `<div class="ctx-sep" role="separator"></div>`;
    if (tr.album_id != null && state.view !== "album_detail") {
      html += `<button type="button" class="ctx-item" role="menuitem" data-tctx-action="open-album">${esc(t(state.lang, "ctx.openAlbum"))}</button>`;
    }
    html += `<button type="button" class="ctx-item" role="menuitem" data-tctx-action="reveal">${esc(t(state.lang, "ctx.revealExplorer"))}</button>`;
  } else {
    if (anyUnreviewed) {
      html += `<button type="button" class="ctx-item" role="menuitem" data-tctx-action="review">${esc(t(state.lang, "ctx.markNReviewed", { n: count }))}</button>`;
    }
    if (anyReviewed) {
      html += `<button type="button" class="ctx-item" role="menuitem" data-tctx-action="unreview">${esc(t(state.lang, "ctx.restoreNFlag", { n: count }))}</button>`;
    }
    html += `<div class="ctx-sep" role="separator"></div>`;
    html += `<button type="button" class="ctx-item" role="menuitem" data-tctx-action="select-all">${esc(t(state.lang, "ctx.selectAllN", { n: state.tracks.length }))}</button>`;
    html += `<button type="button" class="ctx-item" role="menuitem" data-tctx-action="clear">${esc(t(state.lang, "ctx.clearSelection"))}</button>`;
  }
  menu.innerHTML = html;
  menu.hidden = false;

  const rect = menu.getBoundingClientRect();
  const pad = 8;
  let left = Number(pos?.x || 0);
  let top = Number(pos?.y || 0);
  left = Math.max(pad, Math.min(left, window.innerWidth - rect.width - pad));
  top = Math.max(pad, Math.min(top, window.innerHeight - rect.height - pad));
  menu.style.left = `${Math.round(left)}px`;
  menu.style.top = `${Math.round(top)}px`;

  menu.querySelectorAll("[data-tctx-action]").forEach((btn) => {
    btn.onclick = async (e) => {
      e.stopPropagation();
      const action = btn.dataset.tctxAction;
      const actionIds = state.ctxMenuTrackIds.slice();
      const firstTrack = targetTracks[0];
      closeTrackContextMenu();
      if (action === "inspect" && firstTrack) {
        await selectLibraryTrack(Number(firstTrack.id));
      } else if (action === "select" && firstTrack) {
        enterTrackSelectMode(Number(firstTrack.id));
      } else if (action === "review") {
        await applyTracksReviewed(actionIds, true, null);
      } else if (action === "unreview") {
        await applyTracksReviewed(actionIds, false, null);
      } else if (action === "open-album" && firstTrack && firstTrack.album_id != null) {
        openAlbumById(firstTrack.album_id);
      } else if (action === "reveal" && firstTrack && firstTrack.file_path && api()) {
        const res = await api().reveal_in_explorer(firstTrack.file_path);
        if (!res.ok) showToast(res.error || t(state.lang, "toast.couldNotOpenExplorer"));
      } else if (action === "select-all") {
        selectAllVisibleTracks();
      } else if (action === "clear") {
        clearTrackSelection();
      }
    };
  });
}

async function applyTracksReviewed(trackIds, reviewed, note = null) {
  if (!api()) return;
  const ids = Array.from(
    new Set(
      (Array.isArray(trackIds) ? trackIds : [trackIds])
        .map((x) => Number(x))
        .filter((x) => Number.isFinite(x) && x > 0)
    )
  );
  if (!ids.length) return;

  const idsSet = new Set(ids);
  const prevTracks = state.tracks.slice();
  const inspectedId =
    state.selectedTrack && typeof state.selectedTrack.id === "number"
      ? Number(state.selectedTrack.id)
      : null;
  const prevIndex =
    inspectedId != null
      ? prevTracks.findIndex((t) => Number(t.id) === inspectedId)
      : -1;
  const inspectedWasAffected = inspectedId != null && idsSet.has(inspectedId);
  const vp = $("#viewport");
  const savedScrollTop = vp ? vp.scrollTop : 0;

  const res = await api().set_tracks_reviewed(ids, reviewed, note);
  if (!res || !res.ok) {
    showToast((res && res.error) || t(state.lang, "toast.couldNotUpdateReview"));
    return;
  }

  state.counts = res.counts || state.counts;
  const updatedTracks = Array.isArray(res.tracks) ? res.tracks : [];
  const updatedById = new Map(updatedTracks.map((tr) => [Number(tr.id), tr]));

  await refreshCurrentView({ preserveScroll: true, scrollTop: savedScrollTop });

  if (state.view === "needs_review" && reviewed) {
    pruneTrackSelection();
    if (state.tracks.length === 0) {
      closeInspector();
      exitTrackSelectMode({ repaint: false });
    } else if (!inspectedWasAffected) {
      if (
        inspectedId != null &&
        !state.tracks.some((t) => Number(t.id) === inspectedId)
      ) {
        closeInspector();
      }
      updateTrackSelectBar();
    } else {
      const nextIdx = Math.max(
        0,
        Math.min(prevIndex >= 0 ? prevIndex : 0, state.tracks.length - 1)
      );
      const nextTrack = state.tracks[nextIdx];
      const nextId = Number(nextTrack.id);
      state.selectedTrackIds = new Set([nextId]);
      state.lastClickedTrackId = nextId;
      state.trackSelectionRev++;
      if (typeof repaintTrackTable === "function") repaintTrackTable();
      updateTrackSelectBar();
      await selectLibraryTrack(nextId);
    }
  } else {
    if (inspectedId != null && updatedById.has(inspectedId)) {
      state.selectedTrack = {
        ...state.selectedTrack,
        ...updatedById.get(inspectedId),
      };
      renderInspector(state.selectedTrack);
    }
    updateTrackSelectBar();
  }

  if (ids.length === 1) {
    const tr =
      updatedById.get(ids[0]) || prevTracks.find((x) => Number(x.id) === ids[0]);
    const title = tr ? tr.title : "track";
    showToast(
      t(state.lang, reviewed ? "toast.markedOneReviewed" : "toast.restoredOneReview", { title })
    );
  } else {
    const count = Number(res.updated || ids.length);
    showToast(
      t(state.lang, reviewed ? "toast.markedManyReviewed" : "toast.restoredManyReview", { n: count })
    );
  }
}

function detachVirtualScroll() {
  repaintTrackTable = null;
  if (virtualBound) {
    $("#viewport").removeEventListener("scroll", virtualBound);
    virtualBound = null;
  }
}

function isLossyAacM4aTrack(tr) {
  const err = String(tr?.error || tr?.raw_result?.error || "");
  const finding = String(tr?.primary_finding || "");
  const evMatch = Array.isArray(tr?.evidence)
    && tr.evidence.some((item) => String(item?.text || item || "").includes("Lossy AAC inside .m4a"));
  return err.includes("Lossy AAC inside .m4a")
    || err.includes("Lossy AAC (.m4a)")
    || finding.includes("Lossy AAC inside .m4a")
    || finding.includes("Lossy AAC (.m4a)")
    || evMatch;
}

function getTrackContainerLabel(tr) {
  const explicit = String(tr?.format || tr?.raw_result?.meta?.format || "").trim();
  if (explicit) {
    const low = explicit.toLowerCase();
    if (low === "wavpack") return "WavPack";
    if (low === "flac" || low === "wav" || low === "aiff" || low === "alac") {
      return low.toUpperCase();
    }
    return explicit;
  }
  if (isLossyAacM4aTrack(tr)) return "M4A (AAC)";
  const p = String(tr?.file_path || tr?.filename || "").toLowerCase();
  if (p.endsWith(".wav")) return "WAV";
  if (p.endsWith(".aiff") || p.endsWith(".aif")) return "AIFF";
  if (p.endsWith(".m4a")) return "ALAC";
  if (p.endsWith(".wv")) return "WavPack";
  if (p.endsWith(".flac")) return "FLAC";
  return "";
}

function isTrackFloatPcm(tr) {
  return Boolean(tr?.is_float_pcm || tr?.raw_result?.meta?.is_float_pcm);
}

function formatTrackRowSpec(tr) {
  if (!tr.bit_depth || !tr.sample_rate) return "-";
  const depth = isTrackFloatPcm(tr) ? `${tr.bit_depth}f` : `${tr.bit_depth}`;
  const base = `${depth}/${formatRateCompact(tr.sample_rate)}`;
  const container = getTrackContainerLabel(tr);
  return container && container !== "FLAC" ? `${base} · ${container}` : base;
}

function renderTrackRowHTML(tr, showAlbum) {
  const sr = Number(tr.sample_rate || 44100);
  const nyq = sr / 2;
  const ceiling = Number(tr.ceiling_hz || 0);
  const pct = nyq > 0 && ceiling > 0 ? Math.min(100, Math.round((ceiling / nyq) * 100)) : 0;
  const cls = tr.verdict_class || "neutral";
  const barColor = cls === "ok" ? "var(--ok)" : (cls === "warn" ? "var(--warn)" : (cls === "bad" ? "var(--bad)" : "var(--neutral)"));
  const chipCls = tr.reviewed ? "neutral" : cls;
  const idNum = Number(tr.id);
  const isInspected = state.selectedTrack && Number(state.selectedTrack.id) === idNum;
  const isMultiSel = state.selectedTrackIds.has(idNum);
  const sel = isInspected ? "selected" : "";
  const multiSel = isMultiSel ? "multi-selected" : "";
  const ariaSel = isInspected || isMultiSel ? ' aria-selected="true"' : "";
  const rev = tr.reviewed ? "reviewed" : "";
  const seed = `${tr.album_artist || tr.artist || ""}-${tr.album_title || ""}`;
  const fmtText = formatTrackRowSpec(tr);
  const scoreTxt = (cls === "neutral" || tr.score == null) ? "—" : Math.round(Number(tr.score));
  const md5 = String(tr.md5_status || "");
  const md5Glyph = md5 === "match" ? "✓" : (md5 === "mismatch" ? "✕" : "—");
  const md5Color = md5 === "match" ? "var(--ok)" : (md5 === "mismatch" ? "var(--bad)" : "var(--text-tertiary)");

  const trackArtist = String(tr.artist || "").trim();
  const displayArtist = trackArtist || String(tr.album_artist || "").trim();
  const activeAlbArtist = state.activeAlbum ? String(state.activeAlbum.artist || "").trim() : "";
  const showDetailArtist = !showAlbum
    && trackArtist.length > 0
    && (
      !activeAlbArtist
      || activeAlbArtist.toLowerCase() === "various artists"
      || trackArtist.toLowerCase() !== activeAlbArtist.toLowerCase()
    );
  const subText = showAlbum
    ? (displayArtist + (tr.album_title ? (displayArtist ? " — " : "") + tr.album_title : ""))
    : (showDetailArtist ? trackArtist : "");
  const findingLabel = tr.primary_finding ? translatePrimaryFinding(state.lang, tr.primary_finding) : "—";
  const isProbLossless = !tr.reviewed && String(tr.verdict || "").toUpperCase() === "PROBABLY LOSSLESS";
  const verdictTipAttr = isProbLossless
    ? ` title="${esc(t(state.lang, "verdictTip.PROBABLY LOSSLESS"))}"`
    : "";

  return `
    <tr class="track-row ${sel} ${multiSel} ${rev}" data-track-id="${tr.id}"${ariaSel}>
      <td class="mono" style="color:var(--text-tertiary)">${esc(tr.track_number || "—")}</td>
      <td>
        <div class="cell-track">
          ${showAlbum ? `<div class="mini-cover">${renderCoverHTML(tr.cover_hash, seed)}</div>` : ""}
          <div class="track-text">
            <div class="track-name" title="${esc(tr.title)}">${esc(tr.title)}</div>
            ${subText ? `<div class="track-sub" title="${esc(subText)}">${esc(subText)}</div>` : ""}
          </div>
        </div>
      </td>
      <td><span class="chip ${chipCls}"${verdictTipAttr}><i class="chip-dot"></i>${esc(shortVerdictLabel(tr))}</span></td>
      <td class="right mono" style="font-weight:550">${scoreTxt}</td>
      <td class="col-format mono" style="color:var(--text-secondary)">${esc(fmtText)}</td>
      <td class="col-ceiling">
        <div class="ceiling-cell">
          <span class="ceiling-bar"><i style="width:${pct}%;background:${barColor}"></i></span>
          <span class="mono" style="font-size:11.5px;color:var(--text-secondary)">${ceiling > 0 ? (ceiling / 1000).toFixed(1) + "k" : "—"}</span>
        </div>
      </td>
      <td class="col-evidence"><span class="finding-tag">${esc(findingLabel)}</span></td>
      <td class="col-md5 right mono" style="color:${md5Color}">${md5Glyph}</td>
    </tr>`;
}

function renderVirtualizedTrackTable(rows, showAlbum, prefixHTML = "", opts = {}) {
  detachVirtualScroll();
  const vp = $("#viewport");
  const preserveScroll = Boolean(opts && (opts.preserveScroll || opts.scrollTop != null));
  const prevScroll = opts && opts.scrollTop != null
    ? Number(opts.scrollTop)
    : (preserveScroll ? vp.scrollTop : 0);
  if (!preserveScroll) {
    vp.scrollTop = 0;
  }

  vp.innerHTML = `${prefixHTML}
    <table class="track-table">
      <thead>
        <tr>
          <th style="width:54px;padding-right:4px" data-sort="num">#</th>
          <th data-sort="title">${esc(t(state.lang, showAlbum ? "tracks.colTitleAlbum" : "tracks.colTitle"))}</th>
          <th style="width:136px" data-sort="verdict">${esc(t(state.lang, "tracks.colVerdict"))}</th>
          <th style="width:62px" class="right" data-sort="score">${esc(t(state.lang, "tracks.colScore"))}</th>
          <th class="col-format" style="width:136px" data-sort="sr">${esc(t(state.lang, "tracks.colFormat"))}</th>
          <th class="col-ceiling" style="width:104px" data-sort="ceiling">${esc(t(state.lang, "tracks.colCeiling"))}</th>
          <th class="col-evidence" style="width:146px" data-sort="finding">${esc(t(state.lang, "tracks.colEvidence"))}</th>
          <th class="col-md5 right" style="width:54px">${esc(t(state.lang, "tracks.colMd5"))}</th>
        </tr>
      </thead>
      <tbody id="track-tbody"></tbody>
    </table>`;

  const tbody = $("#track-tbody");
  vp.querySelectorAll("thead th[data-sort]").forEach((th) => {
    th.onclick = () => {
      const k = th.dataset.sort;
      if (state.view === "album_detail") state.userSortedAlbum = true;
      if (state.sortKey === k) state.sortDesc = !state.sortDesc;
      else {
        state.sortKey = k;
        state.sortDesc = false;
      }
      clearTrackSelection({ repaint: false });
      refreshCurrentView();
    };
  });

  if (!rows.length) {
    tbody.innerHTML = `<tr><td colspan="8" style="padding:48px;text-align:center;color:var(--text-tertiary)">${esc(t(state.lang, "tracks.empty"))}</td></tr>`;
    vp.scrollTop = 0;
    return;
  }

  // Insert fixed-height multi-disc section headers in Album Detail when >1 disc is present.
  let displayRows = rows.map((tr) => ({ _discHeader: false, track: tr }));
  if (!showAlbum && state.view === "album_detail" && state.sortKey === "num" && !state.sortDesc) {
    const parseDisc = (tr) => {
      const n = Number.parseInt(String(tr.disc_number || ""), 10);
      return Number.isFinite(n) && n > 0 ? n : 1;
    };
    const distinctDiscs = new Set(rows.map(parseDisc));
    if (distinctDiscs.size > 1) {
      displayRows = [];
      let curDisc = null;
      for (const tr of rows) {
        const d = parseDisc(tr);
        if (d !== curDisc) {
          curDisc = d;
          displayRows.push({ _discHeader: true, disc: d });
        }
        displayRows.push({ _discHeader: false, track: tr });
      }
    }
  }

  let lastRange = "";
  const paintSlice = (force = false) => {
    const heroEl = vp.querySelector(".album-hero");
    const headerOffset = (heroEl ? heroEl.offsetHeight : 0) + 33;
    const scrollTop = Math.max(0, vp.scrollTop - headerOffset);
    const viewH = vp.clientHeight || 680;
    const startIdx = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
    const endIdx = Math.min(displayRows.length, Math.ceil((scrollTop + viewH) / ROW_HEIGHT) + OVERSCAN);
    const key = `${startIdx}:${endIdx}:${state.selectedTrack ? state.selectedTrack.id : ""}:${state.trackSelectionRev}:${state.lang}`;
    if (!force && key === lastRange) return;
    lastRange = key;

    const topPad = startIdx * ROW_HEIGHT;
    const botPad = (displayRows.length - endIdx) * ROW_HEIGHT;
    let html = "";
    if (topPad > 0) html += `<tr class="spacer-row" style="height:${topPad}px"><td colspan="1"></td></tr>`;
    for (let i = startIdx; i < endIdx; i++) {
      const item = displayRows[i];
      if (item._discHeader) {
        html += `<tr class="disc-header-row"><td colspan="8">${esc(t(state.lang, "tracks.disc", { n: item.disc }))}</td></tr>`;
      } else {
        html += renderTrackRowHTML(item.track, showAlbum);
      }
    }
    if (botPad > 0) html += `<tr class="spacer-row" style="height:${botPad}px"><td colspan="1"></td></tr>`;
    tbody.innerHTML = html;
    attachCoverFallbacks(tbody);
  };

  tbody.onmousedown = (e) => {
    if (e.shiftKey && e.target.closest("tr.track-row[data-track-id]")) {
      e.preventDefault();
    }
  };

  tbody.onclick = (e) => {
    const tr = e.target.closest("tr.track-row[data-track-id]");
    if (!tr) return;
    const id = Number(tr.dataset.trackId);
    if (!Number.isFinite(id)) return;
    closeTrackContextMenu();

    if (e.shiftKey) {
      e.preventDefault();
      window.getSelection()?.removeAllRanges();
      const orderedIds = state.tracks.map((t) => Number(t.id));
      const anchorId =
        state.lastClickedTrackId != null
          ? Number(state.lastClickedTrackId)
          : state.selectedTrack && typeof state.selectedTrack.id === "number"
            ? Number(state.selectedTrack.id)
            : id;
      const idxA = orderedIds.indexOf(anchorId);
      const idxB = orderedIds.indexOf(id);
      if (idxA >= 0 && idxB >= 0) {
        const lo = Math.min(idxA, idxB);
        const hi = Math.max(idxA, idxB);
        state.selectedTrackIds.clear();
        for (let i = lo; i <= hi; i++) {
          state.selectedTrackIds.add(orderedIds[i]);
        }
      } else {
        state.selectedTrackIds = new Set([id]);
      }
      if (state.lastClickedTrackId == null) {
        state.lastClickedTrackId = anchorId;
      }
      state.trackSelectionRev++;
      paintSlice(true);
      updateTrackSelectBar();
      selectLibraryTrack(id);
      return;
    }

    if (state.trackSelectMode || e.ctrlKey || e.metaKey) {
      if (
        !state.trackSelectMode &&
        state.selectedTrackIds.size === 0 &&
        state.selectedTrack &&
        typeof state.selectedTrack.id === "number"
      ) {
        const activeId = Number(state.selectedTrack.id);
        if (state.tracks.some((t) => Number(t.id) === activeId)) {
          state.selectedTrackIds.add(activeId);
        }
      }
      if (state.selectedTrackIds.has(id)) {
        state.selectedTrackIds.delete(id);
      } else {
        state.selectedTrackIds.add(id);
      }
      state.lastClickedTrackId = id;
      state.trackSelectionRev++;
      if (state.selectedTrackIds.has(id)) {
        selectLibraryTrack(id);
      } else if (state.selectedTrackIds.size === 1) {
        const onlyId = Array.from(state.selectedTrackIds)[0];
        selectLibraryTrack(onlyId);
      }
      paintSlice(true);
      updateTrackSelectBar();
      return;
    }

    state.selectedTrackIds.clear();
    state.selectedTrackIds.add(id);
    state.lastClickedTrackId = id;
    state.trackSelectionRev++;
    paintSlice(true);
    updateTrackSelectBar();
    selectLibraryTrack(id);
  };

  tbody.oncontextmenu = (e) => {
    const tr = e.target.closest("tr.track-row[data-track-id]");
    if (!tr) return;
    e.preventDefault();
    e.stopPropagation();
    const id = Number(tr.dataset.trackId);
    if (!Number.isFinite(id)) return;
    let targetIds;
    if (state.selectedTrackIds.has(id) && state.selectedTrackIds.size > 0) {
      targetIds = state.tracks
        .map((t) => Number(t.id))
        .filter((tid) => state.selectedTrackIds.has(tid));
    } else {
      state.selectedTrackIds = new Set([id]);
      state.lastClickedTrackId = id;
      state.trackSelectionRev++;
      paintSlice(true);
      updateTrackSelectBar();
      selectLibraryTrack(id);
      targetIds = [id];
    }
    if (!targetIds.length) targetIds = [id];
    openTrackContextMenu(targetIds, { x: e.clientX, y: e.clientY });
  };

  repaintTrackTable = () => paintSlice(true);
  virtualBound = () => requestAnimationFrame(() => paintSlice(false));
  vp.addEventListener("scroll", virtualBound, { passive: true });
  paintSlice();

  if (preserveScroll && prevScroll > 0) {
    const maxScroll = Math.max(0, vp.scrollHeight - vp.clientHeight);
    vp.scrollTop = Math.min(prevScroll, maxScroll);
    if (vp.scrollTop > 0) {
      lastRange = "";
      paintSlice();
    }
  } else if (!preserveScroll) {
    vp.scrollTop = 0;
  }
}

/* ==========================================================================
   QUICK DROP VIEW (100% parity with v2.13.2)
   ========================================================================== */
function renderQuickDrop(opts = {}) {
  detachVirtualScroll();
  const vp = $("#viewport");
  const preserveScroll = Boolean(opts && (opts.preserveScroll || opts.scrollTop != null));
  const workerOpts = buildWorkerOptionsHTML(state.dropWorkers);

  const hasResults = state.dropResults.length > 0;
  const pdfBtnHTML = !state.dropRunning && hasResults
    ? (state.dropPdfs.length
      ? `<button class="btn-secondary" id="btn-drop-open-pdf">${esc(t(state.lang, "albumDetail.openPdf"))}</button>`
      : `<button class="btn-secondary" id="btn-drop-gen-pdf" ${state.dropPdfGenerating ? "disabled" : ""}>${esc(t(state.lang, state.dropPdfGenerating ? "drop.generatingPdf" : "drop.genPdfShort"))}</button>`)
    : "";
  const batchHTML = (state.dropRunning || hasResults) ? `
    <div class="live-batch-box">
      <div class="live-batch-head">
        <span style="font-weight:550;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">
          ${esc(t(state.lang, state.dropRunning ? "drop.auditing" : "drop.auditComplete"))} · ${esc(state.dropTarget ? state.dropTarget.split(/[\\/]/).pop() : t(state.lang, "view.drop"))}
        </span>
        <div class="live-batch-actions">
          <span class="mono" style="color:var(--text-tertiary)">${esc(t(state.lang, state.dropResults.length === 1 ? "view.metaTrackOne" : "view.metaTrackMany", { n: state.dropResults.length }))}</span>
          ${state.dropRunning ? `<button class="btn-ghost" id="btn-drop-cancel">${esc(t(state.lang, "drop.cancel"))}</button>` : ""}
          ${pdfBtnHTML}
          ${!state.dropRunning && hasResults ? `<button class="btn-secondary" id="btn-drop-save-diag" title="${esc(t(state.lang, "albumDetail.saveDiagTitle"))}">${esc(t(state.lang, "albumDetail.saveDiag"))}</button>` : ""}
          ${!state.dropRunning && hasResults ? `<button class="btn-ghost" id="btn-drop-report-issue" title="${esc(t(state.lang, "albumDetail.reportIssueTitle"))}">${esc(t(state.lang, "albumDetail.reportIssue"))}</button>` : ""}
          ${!state.dropRunning && hasResults ? `<button class="btn-primary" id="btn-drop-promote">${esc(t(state.lang, "drop.addToLibrary"))}</button>` : ""}
        </div>
      </div>
      ${state.dropResults.map((tr, idx) => `
        <button class="recent-row" data-drop-idx="${idx}">
          <span class="mono" style="color:var(--text-tertiary);width:24px">${esc(tr.track_number || String(idx + 1).padStart(2, "0"))}</span>
          <span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-weight:500">${esc(tr.title)}</span>
          <span class="finding-tag">${esc(translatePrimaryFinding(state.lang, tr.primary_finding))}</span>
          <span class="chip ${tr.verdict_class}"><i class="chip-dot"></i>${esc(shortVerdictLabel(tr))}</span>
          <span class="mono" style="width:30px;text-align:right">${tr.score != null ? Math.round(tr.score) : "—"}</span>
        </button>
      `).join("")}
    </div>` : "";

  const libraryHintHTML = state.counts.albums === 0 ? `
    <div class="drop-library-card">
      <div style="min-width:0">
        <div class="drop-library-title">${esc(t(state.lang, "drop.libCardTitle"))}</div>
        <div class="drop-library-sub">${esc(t(state.lang, "drop.libCardSub"))}</div>
      </div>
      <button class="btn-secondary" id="btn-drop-add-lib" style="flex-shrink:0">${esc(t(state.lang, "nav.addLibraryFolder"))}</button>
    </div>` : "";

  const recentHTML = state.recentQuickDrops.length ? `
    <div class="recent-head">
      <span>${esc(t(state.lang, "drop.recentTitle"))}</span>
      <div class="recent-head-actions">
        <span class="recent-head-hint">${esc(t(state.lang, "drop.recentHint"))}</span>
        <button type="button" class="recent-clear-btn" id="btn-drop-clear-recent" title="${esc(t(state.lang, "drop.clearAllTitle"))}">${esc(t(state.lang, "drop.clearAll"))}</button>
      </div>
    </div>
    <div class="recent-list">
      ${state.recentQuickDrops.map((r) => `
        <div class="recent-item">
          <button type="button" class="recent-row" data-recent-path="${esc(r.path)}" title="${esc(t(state.lang, "drop.reauditTitle", { label: r.label }))}">
            <div style="flex:1;min-width:0">
              <div style="font-weight:500;overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(r.label)}</div>
              <div style="font-size:11.5px;color:var(--text-tertiary)">${esc(t(state.lang, "drop.recentMeta", {
                tracks: t(state.lang, Number(r.track_count) === 1 ? "view.metaTrackOne" : "view.metaTrackMany", { n: r.track_count }),
                flagged: r.flagged_count,
                ver: r.engine_version || state.engineVersion,
              }))}</div>
            </div>
            <span class="tabular" style="font-size:11.5px;color:var(--text-tertiary)">${esc((r.scanned_at || "").slice(0, 10))}</span>
          </button>
          <button type="button" class="recent-remove-btn" data-remove-recent-id="${r.id}" title="${esc(t(state.lang, "drop.removeRecentTitle"))}" aria-label="${esc(t(state.lang, "drop.removeRecentAria", { label: r.label }))}">
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M18 6 6 18M6 6l12 12"/></svg>
          </button>
        </div>
      `).join("")}
    </div>` : "";

  const prevScrollTop = opts && opts.scrollTop != null
    ? Number(opts.scrollTop)
    : (preserveScroll && vp ? Number(vp.scrollTop || 0) : 0);

  vp.innerHTML = `
    <div class="drop-wrap">
      <div class="drop-header">
        <h2>${esc(t(state.lang, "drop.heading"))}</h2>
        <p>${esc(t(state.lang, "drop.subheading"))}</p>
      </div>

      <div class="drop-panel">
        <div class="drop-zone" id="drop-zone">
          <div class="drop-icon drop-icon-falcon">
            ${FALCON_MARK_SVG("drop-falcon-svg")}
          </div>
          <div class="drop-title">${esc(t(state.lang, "drop.zoneTitle"))}</div>
          <div class="drop-sub">${esc(t(state.lang, "drop.zoneSub"))}</div>
          <div class="drop-actions">
            <button class="btn-primary" id="btn-drop-browse-dir">${esc(t(state.lang, "drop.selectFolder"))}</button>
            <button class="btn-secondary" id="btn-drop-browse-file">${esc(t(state.lang, "drop.selectFlac"))}</button>
          </div>
        </div>

        <div class="drop-options">
          <label class="opt-check"><input type="checkbox" id="chk-drop-pdf" ${state.dropPdf ? "checked" : ""}> ${esc(t(state.lang, "drop.genPdf"))}</label>
          <label class="opt-check"><input type="checkbox" id="chk-drop-nocache" ${state.dropIgnoreCache ? "checked" : ""}> ${esc(t(state.lang, "drop.ignoreCache"))}</label>
          <div class="opt-select">
            <span>${esc(t(state.lang, "drop.workers"))}</span>
            <select id="sel-drop-workers">${workerOpts}</select>
          </div>
        </div>
      </div>

      ${state.dropPdf ? `
        <div class="drop-options drop-pdf-card">
          <div class="drop-pdf-kicker">${esc(t(state.lang, "drop.pdfDest"))}</div>
          <label class="opt-check">
            <input type="radio" name="pdf-dest" value="album" ${state.dropPdfDest === "album" ? "checked" : ""}>
            <span>${esc(t(state.lang, "drop.pdfAlbum"))} <span style="color:var(--text-tertiary);margin-left:4px">${esc(t(state.lang, "drop.pdfHint"))}</span></span>
          </label>
          <label class="opt-check">
            <input type="radio" name="pdf-dest" value="custom" ${state.dropPdfDest === "custom" ? "checked" : ""}>
            <span>${esc(t(state.lang, "drop.pdfCustom"))} <span style="color:var(--text-tertiary);margin-left:4px">${esc(t(state.lang, "drop.pdfHint"))}</span></span>
          </label>
          ${state.dropPdfDest === "custom" ? `
            <div class="drop-pdf-dir-row">
              <input class="text-input" id="inp-pdf-dir" type="text" placeholder="${esc(t(state.lang, "drop.pdfPlaceholder"))}" value="${esc(state.dropCustomPdfDir)}">
              <button class="btn-secondary" id="btn-pick-pdf-dir">${esc(t(state.lang, "drop.browse"))}</button>
            </div>
          ` : ""}
        </div>
      ` : ""}

      ${batchHTML}
      ${libraryHintHTML}
      ${recentHTML}
    </div>`;

  $("#btn-drop-browse-dir").onclick = async () => {
    if (!api()) return;
    const picked = await api().pick_folder("");
    if (picked.ok && picked.path) await launchQuickDrop(picked.path);
  };
  $("#btn-drop-browse-file").onclick = async () => {
    if (!api()) return;
    const picked = await api().pick_flac_file("");
    if (picked.ok && picked.path) await launchQuickDrop(picked.path);
  };
  $("#chk-drop-pdf").onchange = (e) => {
    state.dropPdf = e.target.checked;
    state.settings.quick_drop_pdf = state.dropPdf;
    if (api()) api().save_preferences({ quick_drop_pdf: state.dropPdf });
    renderQuickDrop({ preserveScroll: true });
  };
  $("#chk-drop-nocache").onchange = (e) => {
    state.dropIgnoreCache = e.target.checked;
  };
  $("#sel-drop-workers").onchange = (e) => {
    state.dropWorkers = Number(e.target.value || 0);
    state.settings.workers = state.dropWorkers;
    if (api()) api().save_preferences({ workers: state.dropWorkers });
  };

  $$("input[name='pdf-dest']").forEach((r) => {
    r.onchange = (e) => {
      state.dropPdfDest = e.target.value;
      state.settings.pdf_dest_mode = state.dropPdfDest;
      if (api()) api().save_preferences({ pdf_dest_mode: state.dropPdfDest });
      renderQuickDrop({ preserveScroll: true });
    };
  });
  const inpDir = $("#inp-pdf-dir");
  if (inpDir) {
    inpDir.onchange = (e) => {
      state.dropCustomPdfDir = e.target.value.trim();
      state.settings.custom_pdf_dir = state.dropCustomPdfDir;
      if (api()) api().save_preferences({ custom_pdf_dir: state.dropCustomPdfDir });
    };
  }
  const pickDirBtn = $("#btn-pick-pdf-dir");
  if (pickDirBtn) {
    pickDirBtn.onclick = async () => {
      if (!api()) return;
      const picked = await api().pick_folder(state.dropCustomPdfDir);
      if (picked.ok && picked.path) {
        state.dropCustomPdfDir = picked.path;
        state.settings.custom_pdf_dir = picked.path;
        await api().save_preferences({ custom_pdf_dir: picked.path });
        renderQuickDrop({ preserveScroll: true });
      }
    };
  }

  const cancelBtn = $("#btn-drop-cancel");
  if (cancelBtn) {
    cancelBtn.onclick = async () => {
      if (api()) await api().cancel_quick_drop();
    };
  }
  const genPdfBtn = $("#btn-drop-gen-pdf");
  if (genPdfBtn) {
    genPdfBtn.onclick = () => generateQuickDropPdf();
  }
  const openPdfBtn = $("#btn-drop-open-pdf");
  if (openPdfBtn) {
    openPdfBtn.onclick = async () => {
      if (api() && state.dropPdfs[0]) await api().open_external_path(state.dropPdfs[0]);
    };
  }
  const promoteBtn = $("#btn-drop-promote");
  if (promoteBtn) {
    promoteBtn.onclick = async () => {
      if (!api()) return;
      const res = await api().promote_quick_drop();
      if (res.ok) {
        state.counts = res.counts || state.counts;
        renderSidebarChrome();
        renderQuickDrop({ preserveScroll: true });
        showToast(t(state.lang, "toast.promotedAlbums", {
          n: res.added_albums,
          albumWord: t(state.lang, res.added_albums === 1 ? "nav.folderAlbumOne" : "nav.folderAlbumMany", { n: res.added_albums }).replace(/^\d+\s*/, ""),
        }));
      }
    };
  }
  const dropSaveDiagBtn = $("#btn-drop-save-diag");
  if (dropSaveDiagBtn) {
    dropSaveDiagBtn.onclick = () => {
      const rawAlbumTracks = state.dropResults.map((x) => x.raw_result).filter(Boolean);
      const albumTitle = state.dropTarget ? state.dropTarget.split(/[\\/]/).pop() : "";
      saveAlbumDiagnosticJson({ rawAlbumTracks, albumTitle });
    };
  }
  const dropReportBtn = $("#btn-drop-report-issue");
  if (dropReportBtn) {
    dropReportBtn.onclick = () => {
      const rawAlbumTracks = state.dropResults.map((x) => x.raw_result).filter(Boolean);
      const albumTitle = state.dropTarget ? state.dropTarget.split(/[\\/]/).pop() : "Quick Drop";
      openReportVerdictModal({
        scope: "album",
        rawAlbumTracks,
        albumTitle,
        label: albumTitle,
      });
    };
  }
  const addLibBtn = $("#btn-drop-add-lib");
  if (addLibBtn) {
    addLibBtn.onclick = () => triggerAddLibraryFolder();
  }

  $$("[data-drop-idx]").forEach((btn) => {
    btn.onclick = () => {
      const t = state.dropResults[Number(btn.dataset.dropIdx)];
      if (t) openInspectorWithTrack(t);
    };
  });
  $$("[data-recent-path]").forEach((btn) => {
    btn.onclick = () => launchQuickDrop(btn.dataset.recentPath);
  });
  $$("[data-remove-recent-id]").forEach((btn) => {
    btn.onclick = async (e) => {
      e.stopPropagation();
      const dropId = Number(btn.dataset.removeRecentId);
      if (!api() || !Number.isFinite(dropId)) return;
      const res = await api().remove_recent_quick_drop(dropId);
      if (res && res.ok) {
        state.recentQuickDrops = Array.isArray(res.recent_quick_drops)
          ? res.recent_quick_drops
          : state.recentQuickDrops.filter((r) => Number(r.id) !== dropId);
        renderQuickDrop({ preserveScroll: true });
        showToast(t(state.lang, "toast.removedRecent"));
      } else {
        showToast((res && res.error) || t(state.lang, "toast.couldNotRemoveRecent"));
      }
    };
  });

  if (vp) {
    if (opts && opts.resetScroll) {
      vp.scrollTop = 0;
    } else if (preserveScroll) {
      const maxScroll = Math.max(0, Number(vp.scrollHeight || 0) - Number(vp.clientHeight || 0));
      vp.scrollTop = Math.min(Math.max(0, prevScrollTop), maxScroll);
    }
  }
  const clearRecentBtn = $("#btn-drop-clear-recent");
  if (clearRecentBtn) {
    clearRecentBtn.onclick = async () => {
      if (!api()) return;
      const res = await api().clear_recent_quick_drops();
      if (res && res.ok) {
        state.recentQuickDrops = [];
        renderQuickDrop({ preserveScroll: true });
        showToast(t(state.lang, "toast.clearedRecent"));
      } else {
        showToast((res && res.error) || t(state.lang, "toast.couldNotClearRecent"));
      }
    };
  }
}

async function generateQuickDropPdf() {
  if (!api() || state.dropPdfGenerating || state.dropRunning || !state.dropResults.length) return;
  state.dropPdfGenerating = true;
  if (state.view === "drop") renderQuickDrop({ preserveScroll: true });
  showToast(t(state.lang, "toast.generatingDropPdf"));
  const destMode = state.dropPdfDest === "custom" ? "custom" : "album";
  const customDir = state.dropCustomPdfDir || state.settings.custom_pdf_dir || "";
  const res = await api().generate_quick_drop_pdf(destMode, customDir);
  if (!res || res.cancelled || !res.ok) {
    state.dropPdfGenerating = false;
    if (state.view === "drop") renderQuickDrop({ preserveScroll: true });
    if (res && !res.cancelled && res.error) showToast(res.error);
  } else if (res.settings) {
    state.settings = { ...state.settings, ...res.settings };
    state.dropPdfDest = state.settings.pdf_dest_mode || "album";
    state.dropCustomPdfDir = state.settings.custom_pdf_dir || "";
  }
}

async function launchQuickDrop(targetPath) {
  if (!api()) return;
  if (state.dropPdf && state.dropPdfDest === "custom" && !state.dropCustomPdfDir) {
    showToast(t(state.lang, "toast.selectCustomPdfDir"));
    return;
  }
  clearTrackSelection({ repaint: false });
  state.view = "drop";
  state.smartFilter = null;
  state.rootFilter = null;
  state.dropTarget = targetPath;
  state.dropResults = [];
  state.dropPdfs = [];
  state.dropPdfGenerating = false;
  state.dropRunning = true;
  renderSidebarChrome();
  $("#subbar").style.display = "none";
  updateViewHeaderFromState();
  renderQuickDrop();

  const res = await api().start_quick_drop(
    targetPath,
    state.dropPdf,
    state.dropPdfDest,
    state.dropCustomPdfDir,
    state.dropWorkers,
    state.dropIgnoreCache
  );
  if (!res.ok) {
    state.dropRunning = false;
    showToast(res.error || t(state.lang, "toast.couldNotStartDrop"));
    updateViewHeaderFromState();
    renderQuickDrop();
  }
}

/* ==========================================================================
   FORENSIC INSPECTOR + REAL CANVAS SPECTROGRAM
   ========================================================================== */
async function selectLibraryTrack(trackId) {
  if (!api()) return;
  const res = await api().get_track_detail(trackId);
  if (!res.ok || !res.track) return;
  openInspectorWithTrack(res.track);
  $$(".track-row").forEach((r) => {
    const rid = Number(r.dataset.trackId);
    const isSel = rid === Number(trackId);
    r.classList.toggle("selected", isSel);
    if (isSel || state.selectedTrackIds.has(rid)) r.setAttribute("aria-selected", "true");
    else r.removeAttribute("aria-selected");
  });
}

function openInspectorWithTrack(track, opts = {}) {
  state.selectedTrack = track;
  $("#app").classList.add("inspector-open");
  $("#inspector").classList.remove("closed");
  renderInspector(track, opts);
}

function closeInspector() {
  cancelPendingSpectrogramPrefetch();
  state.selectedTrack = null;
  $("#app").classList.remove("inspector-open");
  $("#inspector").classList.add("closed");
  $$(".track-row").forEach((r) => {
    r.classList.remove("selected");
    if (!r.classList.contains("multi-selected")) {
      r.removeAttribute("aria-selected");
    }
  });
}

const CAUTIONARY_NOTE_RE = /\b(partial|limited|below|missing|warning|suspicious|unverified|borderline|reduced|no ultrasonic|no high|low ceiling|low spectral|low-brightness|very low high-to-mid|inactive|inconclusive|dual-mono|limiter|upscale|cut-off|jitter|shelf|mirroring|sub-ceiling|skipped|stationary)\b/i;

function formatInspectorTitle(t) {
  const title = String(t.title || "").trim();
  const num = String(t.track_number || "").trim();
  if (!num) return title;
  const numInt = Number.parseInt(num, 10);
  if (Number.isFinite(numInt)) {
    const leadMatch = title.match(/^\s*0*(\d{1,3})\s*[-._)\u2013\u2014]/);
    if (leadMatch && Number.parseInt(leadMatch[1], 10) === numInt) {
      return title;
    }
  }
  return `${num} · ${title}`;
}

function formatInspectorSubtitle(t) {
  const artist = String(t.artist || t.album_artist || "").trim();
  const album = String(t.album_title || "").trim();
  if (artist && album) return `${artist} — ${album}`;
  return artist || album || "";
}

function resolveEvidenceDotColor(item, trackVerdictClass) {
  const lvl = String(item.level || "neutral");
  if (lvl === "bad") return "var(--bad)";
  if (lvl === "warn") return "var(--warn)";
  if (lvl === "neutral") return "var(--neutral)";
  if (trackVerdictClass === "bad" || trackVerdictClass === "warn") return "var(--neutral)";
  if (CAUTIONARY_NOTE_RE.test(String(item.text || ""))) return "var(--neutral)";
  return "var(--ok)";
}

function renderInspector(tr, opts = {}) {
  if (!tr) return;
  const cls = tr.verdict_class || "neutral";
  const verdictColor = cls === "ok" ? "var(--ok)" : (cls === "warn" ? "var(--warn)" : (cls === "bad" ? "var(--bad)" : "var(--neutral)"));
  const isLibTrack = typeof tr.id === "number";
  $("#btn-mark-reviewed").hidden = !isLibTrack;
  $("#lbl-reviewed").textContent = t(state.lang, tr.reviewed ? "select.restoreFlag" : "select.markReviewed");
  updateInspectorPdfButton();

  const seed = `${tr.album_artist || tr.artist || ""}-${tr.album_title || ""}`;
  const md5 = String(tr.md5_status || "");
  const md5Col = md5 === "match" ? "var(--ok)" : (md5 === "mismatch" ? "var(--bad)" : "var(--text-secondary)");
  const originLabel = originAxisLabel(tr);
  const integrityLabel = integrityAxisLabel(md5);
  const caveatText = integrityOriginCaveat(tr);
  const caveatHighlight = isMd5OkWithOriginFlag(tr);
  const arObj = tr.accuraterip;
  const arLabel = arObj && arObj.aplica
    ? `v1 ${arObj.v1 || "—"} / v2 ${arObj.v2 || "—"}`
    : "—";
  const evidence = Array.isArray(tr.evidence) ? tr.evidence : [];
  const nyqKhz = tr.sample_rate ? (Number(tr.sample_rate) / 2000).toFixed(1) : "22.1";
  const inspTitle = formatInspectorTitle(tr);
  const inspSub = formatInspectorSubtitle(tr);
  const drTip = translateTechGlossaryTerm(state.lang, "DR");
  const arTip = translateTechGlossaryTerm(state.lang, "AccurateRip");
  const verdictUpper = String(tr.verdict || "INDETERMINATE").toUpperCase();
  const verdictDisplay = translateVerdict(state.lang, verdictUpper, false);
  const isProbLossless = verdictUpper === "PROBABLY LOSSLESS";
  const probPassTip = isProbLossless ? t(state.lang, "verdictTip.PROBABLY LOSSLESS") : "";
  const hasTruncatedError = evidence.some((e) => /truncated (?:flac|wav|aiff|alac|wavpack) stream/i.test(String(e?.text || "")))
    || /truncated (?:flac|wav|aiff|alac|wavpack) stream/i.test(String(tr.raw_result?.error || ""));
  const containerLabel = getTrackContainerLabel(tr) || "FLAC";
  const vendorStr = String(tr.vendor || tr.raw_result?.meta?.vendor || "").trim();
  const floatPcm = isTrackFloatPcm(tr);
  const depthText = tr.bit_depth
    ? (floatPcm ? `${t(state.lang, "insp.bitUnit", { n: tr.bit_depth })} float` : t(state.lang, "insp.bitUnit", { n: tr.bit_depth }))
    : "-";
  const findingTxt = tr.primary_finding ? translatePrimaryFinding(state.lang, tr.primary_finding) : "—";
  const cohRaw = (tr.album_coherence || "").split("·")[0].trim();
  const cohTxt = cohRaw ? translateCoherenceSummary(state.lang, cohRaw) : "—";

  $("#insp-body").innerHTML = `
    <div class="insp-track-head">
      <div class="insp-cover">${renderCoverHTML(tr.cover_hash, seed)}</div>
      <div style="min-width:0">
        <div class="insp-title">${esc(inspTitle)}</div>
        ${inspSub ? `<div class="insp-sub">${esc(inspSub)}</div>` : ""}
      </div>
    </div>

    <div class="verdict-card">
      <div class="verdict-axis-kicker">${esc(t(state.lang, "insp.originAnalysis"))}</div>
      <div class="verdict-row">
        <span class="verdict-word" style="color:${verdictColor}"${probPassTip ? ` title="${esc(probPassTip)}"` : ""}>${esc(verdictDisplay)}</span>
        <span class="verdict-score">${(cls !== "neutral" && tr.score != null) ? `${Math.round(Number(tr.score))}<small> /100</small>` : "—"}</span>
      </div>
      <div class="verdict-axis-sub">${esc(originLabel)}</div>
      ${probPassTip ? `<div class="verdict-pass-hint">${esc(probPassTip)}</div>` : ""}
      <div class="specs-grid">
        <div><span class="spec-k">${esc(t(state.lang, "insp.depth"))}</span><span class="spec-v">${esc(depthText)}</span></div>
        <div><span class="spec-k">${esc(t(state.lang, "insp.rate"))}</span><span class="spec-v">${esc(formatRateFull(tr.sample_rate))}</span></div>
        <div><span class="spec-k"><span class="tech-term" data-tip="${esc(drTip)}">${esc(t(state.lang, "insp.dr"))}</span></span><span class="spec-v">${tr.dr != null ? `DR ${Math.round(Number(tr.dr))}` : "-"}</span></div>
        <div class="spec-cell-integrity"><span class="spec-k">${esc(t(state.lang, "insp.streamIntegrity"))}</span><span class="spec-v" style="color:${md5Col}">${esc(integrityLabel)}</span></div>
      </div>
      <div class="axis-note${caveatHighlight ? " highlight" : ""}">${esc(caveatText)}</div>
    </div>

    <div class="spec-section">
      <div class="section-head">
        <span class="section-title">${esc(t(state.lang, "insp.spectrogramTitle"))}</span>
        <div class="spec-controls">
          <button class="mini-pill ${state.specZoom === "full" ? "active" : ""}" data-zoom="full">${esc(t(state.lang, "insp.zoomFull"))}</button>
          <button class="mini-pill ${state.specZoom === "high" ? "active" : ""}" data-zoom="high">${esc(t(state.lang, "insp.zoomUpper"))}</button>
          <button class="mini-pill ${state.specOverlay ? "active" : ""}" id="btn-overlay" title="${esc(t(state.lang, "insp.markersTitle"))}">${esc(t(state.lang, "insp.markers"))}</button>
          <button class="mini-pill icon-pill" id="btn-spec-expand" title="${esc(t(state.lang, "insp.expandSpecTitle"))}">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9"><path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7"/></svg>
          </button>
        </div>
      </div>
      <div class="spec-frame" id="spec-frame">
        <canvas class="spec-canvas" id="spec-canvas" width="712" height="352" title="${esc(t(state.lang, "insp.clickExpandTitle"))}"></canvas>
        <div class="spec-loading" id="spec-loading">${esc(t(state.lang, "insp.renderingSpec"))}</div>
        <div class="spec-readout">
          <span id="spec-cursor">${esc(t(state.lang, "insp.hoverPrompt"))}</span>
          <span id="spec-range">0.0 - ${nyqKhz} kHz</span>
        </div>
      </div>
    </div>

    <div class="section-head"><span class="section-title">${esc(t(state.lang, "insp.evidence"))}</span></div>
    <div class="ev-micro-help">${esc(t(state.lang, "insp.evidenceHelp"))}</div>
    <div class="evidence-list">
      ${evidence.length ? evidence.map((e) => {
        const c = resolveEvidenceDotColor(e, cls);
        return `<div class="ev-item"><span class="ev-dot" style="background:${c}"></span><span>${formatEvidenceText(translateCoreEvidence(state.lang, e.text))}</span></div>`;
      }).join("") : (cls === "neutral"
        ? `<div class="ev-item"><span class="ev-dot" style="background:var(--neutral)"></span><span>${esc(t(state.lang, "insp.emptyIndeterminate"))}</span></div>`
        : (cls === "bad" || cls === "warn"
          ? `<div class="ev-item"><span class="ev-dot" style="background:var(--neutral)"></span><span>${esc(t(state.lang, "insp.emptyWarnBad"))}</span></div>`
          : `<div class="ev-item"><span class="ev-dot" style="background:var(--ok)"></span><span>${esc(t(state.lang, "insp.emptyClean"))}</span></div>`))}
      ${hasTruncatedError ? `<div class="ev-context-note">${esc(t(state.lang, "insp.truncatedNote"))}</div>` : ""}
    </div>

    <div class="section-head"><span class="section-title">${esc(t(state.lang, "insp.telemetry"))}</span></div>
    <div class="kv-table">
      <div class="kv-row"><span>${esc(t(state.lang, "insp.container"))}</span><span>${esc(containerLabel)}</span></div>
      ${vendorStr ? `<div class="kv-row"><span>${esc(t(state.lang, "insp.encoder"))}</span><span>${esc(vendorStr)}</span></div>` : ""}
      <div class="kv-row"><span>${esc(t(state.lang, "insp.spectralCeiling"))}</span><span>${tr.ceiling_hz ? (Number(tr.ceiling_hz) / 1000).toFixed(2) + " kHz" : "-"}</span></div>
      <div class="kv-row"><span>${esc(t(state.lang, "insp.primaryFinding"))}</span><span>${esc(findingTxt)}</span></div>
      <div class="kv-row"><span><span class="tech-term" data-tip="${esc(arTip)}">${esc(t(state.lang, "insp.accurateRip"))}</span></span><span>${esc(arLabel)}</span></div>
      <div class="kv-row"><span>${esc(t(state.lang, "insp.albumCoherence"))}</span><span>${esc(cohTxt)}</span></div>
      <div class="kv-row"><span>${esc(t(state.lang, "insp.engineCache"))}</span><span>${esc(t(state.lang, "insp.engineCacheVal", { ver: tr.engine_version || state.engineVersion }))}</span></div>
    </div>`;

  attachCoverFallbacks($("#insp-body"));

  $$("[data-zoom]").forEach((b) => {
    b.onclick = () => {
      state.specZoom = b.dataset.zoom;
      renderInspector(tr);
    };
  });
  $("#btn-overlay").onclick = () => {
    state.specOverlay = !state.specOverlay;
    renderInspector(tr);
  };
  $("#btn-spec-expand").onclick = () => openSpectrogramLightbox(tr);
  $("#spec-canvas").onclick = () => openSpectrogramLightbox(tr);

  if (!opts.skipSpectrogram) {
    loadAndDrawSpectrogram(tr);
  }
}

function updateMarkersButtonState(btn, markers) {
  if (!btn) return;
  const hasMarkers = Array.isArray(markers) && markers.length > 0;
  btn.disabled = !hasMarkers;
  if (!hasMarkers) {
    btn.classList.remove("active");
    btn.title = t(state.lang, "insp.noMarkersTitle");
  } else {
    btn.classList.toggle("active", Boolean(state.specOverlay));
    btn.title = t(state.lang, "insp.markersTitle");
  }
}

function cancelPendingSpectrogramPrefetch() {
  if (specPrefetchTimer) {
    clearTimeout(specPrefetchTimer);
    specPrefetchTimer = null;
  }
}

function sizeSpectrogramCanvasHiDPI(canvas, minW = 80, minH = 60) {
  if (!canvas) return;
  const rect = canvas.getBoundingClientRect();
  const dpr = Math.min(3, window.devicePixelRatio || 1);
  if (rect.width >= minW && rect.height >= minH) {
    const targetW = Math.round(rect.width * dpr);
    const targetH = Math.round(rect.height * dpr);
    if (canvas.width !== targetW || canvas.height !== targetH) {
      canvas.width = targetW;
      canvas.height = targetH;
    }
  }
}

function prefetchNextTrackSpectrogram(currentTrack, expectedSeq) {
  cancelPendingSpectrogramPrefetch();
  if (!api() || !currentTrack || !state.tracks.length) return;
  if (state.libraryStatus.state !== "idle" || state.dropRunning) return;
  const idx = state.tracks.findIndex((r) => r.id === currentTrack.id);
  if (idx < 0 || idx + 1 >= state.tracks.length) return;
  const next = state.tracks[idx + 1];
  if (!next || !next.file_path || state.specCache.has(next.file_path)) return;
  if (
    currentTrack.album_id != null &&
    next.album_id != null &&
    Number(currentTrack.album_id) !== Number(next.album_id)
  ) {
    return;
  }
  const scheduledAlbumId = state.albumId;
  const scheduledView = state.view;
  specPrefetchTimer = setTimeout(() => {
    specPrefetchTimer = null;
    if (!api()) return;
    if (expectedSeq != null && expectedSeq !== state.specRequestSeq) return;
    if (state.view !== scheduledView || state.albumId !== scheduledAlbumId) return;
    if (state.libraryStatus.state !== "idle" || state.dropRunning) return;
    if (state.specCache.has(next.file_path)) return;
    try {
      api().prefetch_spectrogram(next.file_path, typeof next.id === "number" ? next.id : null);
    } catch (_err) {
      // Best-effort silent cache warming.
    }
  }, 180);
}

function getActiveLightboxList() {
  return state.view === "drop" ? state.dropResults : state.tracks;
}

function getLightboxTrackIndex(track) {
  const list = getActiveLightboxList();
  if (!track || !list.length) return { list, idx: -1 };
  const idx = list.findIndex((r) =>
    (r.id != null && track.id != null && String(r.id) === String(track.id)) ||
    (r.file_path && track.file_path && r.file_path === track.file_path)
  );
  return { list, idx };
}

function updateLightboxNavUI(track) {
  const group = $("#lb-nav-group");
  if (!group) return;
  const { list, idx } = getLightboxTrackIndex(track);
  if (list.length <= 1 || idx < 0) {
    group.hidden = true;
    return;
  }
  group.hidden = false;
  $("#lb-nav-pos").textContent = `${idx + 1} / ${list.length}`;
  $("#lb-prev-track").disabled = idx <= 0;
  $("#lb-next-track").disabled = idx >= list.length - 1;
}

function updateLightboxHeaderMeta(tr) {
  $("#lb-spec-title").textContent = formatInspectorTitle(tr);
  $("#lb-spec-sub").textContent = formatInspectorSubtitle(tr);
  const fmtBits = tr.bit_depth
    ? (isTrackFloatPcm(tr)
      ? `${t(state.lang, "insp.bitUnit", { n: tr.bit_depth })} float`
      : t(state.lang, "insp.bitUnit", { n: tr.bit_depth }))
    : "";
  const fmtSr = tr.sample_rate ? formatRateFull(tr.sample_rate) : "";
  const fmtContainer = getTrackContainerLabel(tr);
  $("#lb-spec-format").textContent = [fmtBits, fmtSr, fmtContainer].filter(Boolean).join(" · ");
  updateLightboxNavUI(tr);
}

async function stepLightboxTrack(delta) {
  const cur = state.selectedTrack;
  const { list, idx } = getLightboxTrackIndex(cur);
  if (idx < 0 || !list.length) return;
  const nextIdx = idx + delta;
  if (nextIdx < 0 || nextIdx >= list.length) return;

  const navSeq = ++state.lightboxNavSeq;
  const rawNext = list[nextIdx];
  let trackObj = rawNext;

  const lbLoading = $("#lb-spec-loading");
  if (lbLoading) {
    lbLoading.hidden = false;
    lbLoading.textContent = t(state.lang, "insp.loadingSpec");
  }

  if (typeof rawNext.id === "number" && api()) {
    try {
      const det = await api().get_track_detail(rawNext.id);
      if (navSeq !== state.lightboxNavSeq) return;
      if (det && det.ok && det.track) trackObj = det.track;
    } catch (_) {}
  }
  if (navSeq !== state.lightboxNavSeq) return;

  openInspectorWithTrack(trackObj, { skipSpectrogram: true });
  if (typeof trackObj.id === "number") {
    $$(".track-row").forEach((r) =>
      r.classList.toggle("selected", Number(r.dataset.trackId) === Number(trackObj.id))
    );
  }
  updateLightboxHeaderMeta(trackObj);

  const cacheKey = trackObj.file_path || "";
  if (cacheKey && state.specCache.has(cacheKey)) {
    state.lightboxSpecData = state.specCache.get(cacheKey);
    if (lbLoading) lbLoading.hidden = true;
    drawLightboxSpectrogram();
    return;
  }

  if (!api()) {
    if (lbLoading) lbLoading.textContent = t(state.lang, "insp.specUnavailable");
    return;
  }

  const reqSeq = ++state.specRequestSeq;
  try {
    const res = await api().get_spectrogram(
      trackObj.file_path || "",
      typeof trackObj.id === "number" ? trackObj.id : null,
      trackObj.raw_result || null,
      reqSeq
    );
    if (navSeq !== state.lightboxNavSeq) return;
    if (!res || !res.ok) {
      if (lbLoading) lbLoading.textContent = (res && res.error) || t(state.lang, "insp.audioOffline");
      return;
    }
    if (cacheKey) {
      if (state.specCache.size > 40) {
        const oldest = state.specCache.keys().next().value;
        state.specCache.delete(oldest);
      }
      state.specCache.set(cacheKey, res);
    }
    state.lightboxSpecData = res;
    if (lbLoading) lbLoading.hidden = true;
    drawLightboxSpectrogram();
    // Keep inspector canvas synced too
    const inspCanvas = $("#spec-canvas");
    const inspLoading = $("#spec-loading");
    if (inspCanvas && inspLoading) {
      inspLoading.hidden = true;
      updateMarkersButtonState($("#btn-overlay"), res.markers);
      sizeSpectrogramCanvasHiDPI(inspCanvas, 80, 60);
      renderInteractiveSpectrogram(inspCanvas, $("#spec-cursor"), $("#spec-range"), res, {
        zoom: state.specZoom,
        overlay: state.specOverlay,
        axes: false,
        idlePrompt: t(state.lang, "insp.hoverPrompt"),
      });
    }
    prefetchNextTrackSpectrogram(trackObj, reqSeq);
  } catch (_) {
    if (navSeq !== state.lightboxNavSeq) return;
    if (lbLoading) lbLoading.textContent = t(state.lang, "insp.specLoadError");
  }
}

function openSpectrogramLightbox(track) {
  const tr = track || state.selectedTrack;
  if (!tr) return;
  const spec = state.specCache.get(tr.file_path || "");
  if (!spec || !spec.ok) {
    showToast(t(state.lang, "toast.waitSpecFirst"));
    return;
  }
  state.lightboxSpecData = spec;
  const lbLoading = $("#lb-spec-loading");
  if (lbLoading) lbLoading.hidden = true;
  updateLightboxHeaderMeta(tr);
  $("#spec-modal").classList.add("open");
  drawLightboxSpectrogram();
}

function closeSpectrogramLightbox() {
  $("#spec-modal").classList.remove("open");
}

function drawLightboxSpectrogram() {
  const spec = state.lightboxSpecData;
  if (!spec || !spec.ok) return;
  $("#lb-zoom-full").classList.toggle("active", state.specZoom === "full");
  $("#lb-zoom-high").classList.toggle("active", state.specZoom === "high");
  updateMarkersButtonState($("#lb-markers-btn"), spec.markers);
  const canvas = $("#lb-spec-canvas");
  sizeSpectrogramCanvasHiDPI(canvas, 100, 100);
  const idlePrompt = t(state.lang, "insp.hoverPrompt");
  if ($("#lb-spec-cursor")) $("#lb-spec-cursor").textContent = idlePrompt;
  renderInteractiveSpectrogram(
    canvas,
    $("#lb-spec-cursor"),
    $("#lb-spec-range"),
    spec,
    { zoom: state.specZoom, overlay: state.specOverlay, axes: true, idlePrompt }
  );
}

async function loadAndDrawSpectrogram(track) {
  cancelPendingSpectrogramPrefetch();
  const canvas = $("#spec-canvas");
  const loading = $("#spec-loading");
  const cursor = $("#spec-cursor");
  const range = $("#spec-range");
  if (!canvas || !loading) return;

  const seq = ++state.specRequestSeq;
  const cacheKey = track.file_path || "";
  if (cacheKey && state.specCache.has(cacheKey)) {
    const cached = state.specCache.get(cacheKey);
    loading.hidden = true;
    updateMarkersButtonState($("#btn-overlay"), cached.markers);
    sizeSpectrogramCanvasHiDPI(canvas, 80, 60);
    const idlePrompt = cached.offline_cache
      ? t(state.lang, "insp.hoverPromptOffline")
      : t(state.lang, "insp.hoverPrompt");
    if (cursor) cursor.textContent = idlePrompt;
    renderInteractiveSpectrogram(canvas, cursor, range, cached, {
      zoom: state.specZoom,
      overlay: state.specOverlay,
      axes: false,
      idlePrompt,
    });
    prefetchNextTrackSpectrogram(track, seq);
    return;
  }

  loading.hidden = false;
  loading.textContent = t(state.lang, "insp.renderingSpec");
  if (!api()) {
    loading.textContent = t(state.lang, "insp.specUnavailableOffline");
    return;
  }

  let res = null;
  try {
    res = await api().get_spectrogram(
      track.file_path || "",
      typeof track.id === "number" ? track.id : null,
      track.raw_result || null,
      seq
    );
  } catch (err) {
    if (seq !== state.specRequestSeq) return;
    loading.textContent = t(state.lang, "insp.specLoadFailed");
    return;
  }
  if (seq !== state.specRequestSeq) return;
  if (res && res.request_id != null && Number(res.request_id) !== seq) return;
  if (res && res.cancelled) return;
  if (!res || !res.ok) {
    loading.textContent = (res && res.error) || t(state.lang, "insp.audioOffline");
    return;
  }
  if (cacheKey) {
    if (state.specCache.size > 40) {
      const oldest = state.specCache.keys().next().value;
      state.specCache.delete(oldest);
    }
    state.specCache.set(cacheKey, res);
  }
  loading.hidden = true;
  updateMarkersButtonState($("#btn-overlay"), res.markers);
  sizeSpectrogramCanvasHiDPI(canvas, 80, 60);
  const idlePrompt = res.offline_cache
    ? t(state.lang, "insp.hoverPromptOffline")
    : t(state.lang, "insp.hoverPrompt");
  renderInteractiveSpectrogram(canvas, cursor, range, res, {
    zoom: state.specZoom,
    overlay: state.specOverlay,
    axes: false,
    idlePrompt,
  });
  if (res.offline_cache && cursor) {
    cursor.textContent = idlePrompt;
  }
  prefetchNextTrackSpectrogram(track, seq);
}

/* ==========================================================================
   LIVE BACKEND EVENTS & NATIVE DRAG-AND-DROP
   ========================================================================== */
function parseQuickDropTrackNum(filename) {
  const base = String(filename || "").replace(/^.*[\\/]/, "");
  // Handle disc-track prefixes like "01-11 Song.flac", "1-03 Song.flac", "02.07 Song.flac".
  const dt = base.match(/^\s*\d{1,2}\s*[-.]\s*(\d{1,3})\b/);
  if (dt) return dt[1].padStart(2, "0");
  const single = base.match(/^\s*(\d{1,3})\b/);
  return single ? single[1].padStart(2, "0") : "";
}

function cleanQuickDropTrackTitle(filename) {
  const stem = String(filename || "").replace(/^.*[\\/]/, "").replace(/\.(flac|wav|aiff?|m4a|wv)$/i, "");
  // 1. Disc-track prefix: "01-01 Song", "1-02 - Song", "02.07. Song".
  const dt = stem.match(/^\s*\d{1,2}\s*[-.]\s*\d{1,3}[\s._)\-–—]+(.+)$/);
  if (dt && dt[1].trim() && !/^\d+$/.test(dt[1].trim())) return dt[1].trim();
  // 2. Track number with explicit separator: "01 - Song", "01. Song", "01_Song", "1) Song" (keeps "2-Step").
  const sep = stem.match(/^\s*(\d{1,3})(\s*)([._)\-–—])(\s*)(.+)$/);
  if (sep) {
    const isHyphenCompound = sep[3] === "-" && sep[1].length === 1 && !sep[2] && !sep[4];
    const rest = sep[5].replace(/^[\s._\-–—]+/, "").trim();
    if (!isHyphenCompound && rest && !/^\d+$/.test(rest)) return rest;
  }
  // 3. Zero-padded track number + space: "01 Song" (keeps "7 Rings", "21 Guns", "1989").
  const zp = stem.match(/^\s*0\d\s+(.+)$/);
  if (zp && zp[1].trim() && !/^\d+$/.test(zp[1].trim())) return zp[1].trim();
  return stem;
}

function normalizeQuickDropResult(ev, albumFolder, albumIndex = 0) {
  const meta = ev.meta || {};
  const esp = ev.esp || {};
  const md5 = ev.md5 || {};
  const errStr = typeof ev.error === "string" ? ev.error : "";
  const isSilenceErr = errStr && errStr.toLowerCase().includes("silence");
  const verdict = md5.estado === "mismatch"
    ? "CORRUPT MD5"
    : (isSilenceErr ? "indeterminate" : (errStr ? "ERROR" : String(ev.veredicto || "indeterminate")));
  const clsMap = {
    "GENUINE LOSSLESS": "ok",
    "PROBABLY LOSSLESS": "ok",
    "SUSPICIOUS": "warn",
    "PROBABLE UPSCALE": "bad",
    "CORRUPT MD5": "bad",
    "ERROR": "bad",
  };
  const verdictClass = clsMap[verdict] || "neutral";
  const evidence = [];
  if (errStr) evidence.push({ level: isSilenceErr ? "neutral" : "bad", text: errStr });
  (ev.problemas || []).forEach((p) => evidence.push({ level: "bad", text: String(p) }));
  (ev.notes || []).forEach((n) => {
    const txt = String(n);
    const lvl = (verdictClass === "bad" || verdictClass === "warn" || CAUTIONARY_NOTE_RE.test(txt))
      ? "neutral"
      : "ok";
    evidence.push({ level: lvl, text: txt });
  });

  const filename = String(ev.archivo || "");
  const sr = Number(meta.sample_rate || 0);
  const bits = Number(meta.bits_per_sample || 0);
  const fc = Number(esp.frecuencia_corte || esp.techo_hz || 0);
  const findingCodes = Array.isArray(esp.finding_codes) ? esp.finding_codes : [];
  const hasCode = (c) => findingCodes.includes(c);
  const coh = String(ev.album_coherence_action || "").toLowerCase();

  let finding = "Check evidence";
  if (md5.estado === "mismatch") finding = "Corrupt MD5";
  else if (isSilenceErr) finding = "Digital silence";
  else if (errStr === "Lossy AAC inside .m4a container (not ALAC lossless)") finding = "Lossy AAC (.m4a)";
  else if (errStr === "WavPack hybrid lossy stream (missing .wvc correction file)") finding = "WavPack hybrid (no .wvc)";
  else if (errStr) finding = "Decode error";
  else if (hasCode("neural_vocoder_artifacts")) {
    const sp = Number(esp.vocoder_comb_spacing_hz || 0);
    finding = sp > 0
      ? (sp >= 1000 ? `AI · ${(sp / 1000).toFixed(1)}k comb` : `AI · ${Math.round(sp)} Hz comb`)
      : "AI · Neural vocoder";
  } else if (hasCode("spectral_folding_bwe")) finding = "Spectral folding BWE";
  else if (hasCode("lapped_codec_lattice")) finding = String(esp.mdct_lattice_family || "MDCT").split("(")[0].trim();
  else if (hasCode("sbr_replica")) finding = "HE-AAC SBR";
  else if (hasCode("exciter_rectification")) finding = "Harmonic exciter / SBR";
  else if (hasCode("nyquist_brickwall")) finding = esp.techo_hz ? `Brickwall ${(Number(esp.techo_hz) / 1000).toFixed(1)} kHz` : "Nyquist brickwall";
  else if (hasCode("aliasing_mirror")) finding = "Aliasing mirror";
  else if (hasCode("padded_16_in_24")) finding = "16-in-24 padded";
  else if (hasCode("dither_16_in_24")) finding = "16-in-24 dither";
  else if (hasCode("gain_comb_24")) finding = "24-bit gain comb";
  else if (hasCode("empty_lsbs")) finding = "Empty LSBs";
  else if (hasCode("noise_shaped_16_in_24")) finding = "16-in-24 shaped";
  else if (hasCode("mp3_sfb21_islands")) finding = "MP3 sfb21";
  else if (hasCode("opus_20k_cutoff")) finding = "20 kHz shelf";
  else if (hasCode("hires_upscale_cutoff")) finding = fc > 0 ? `Source Nyquist ${(fc / 1000).toFixed(1)}k` : "Source Nyquist";
  else if (hasCode("artificial_cutoff")) finding = fc > 0 ? `Cut-off ${(fc / 1000).toFixed(1)} kHz` : "Codec cut-off";
  else if (hasCode("joint_stereo_collapse") || hasCode("stereo_phase_coupling")) finding = "Stereo collapse";
  else if (hasCode("hires_no_ultrasonic") || hasCode("hires_below_cd")) finding = esp.techo_hz ? `No ultrasonic (${(Number(esp.techo_hz) / 1000).toFixed(1)}k)` : "No ultrasonic";
  else if (hasCode("container_not_backed")) finding = "Band-limited container";
  else if (hasCode("low_spectral_ceiling")) finding = "Low ceiling";
  else if (hasCode("cutoff_jitter")) finding = "Cut-off jitter";
  else if (hasCode("partial_lsbs")) finding = "Partial LSBs";
  else if (coh === "convicted_hires_upscale") finding = "Album Hi-Res upscale";
  else if (coh === "convicted_lossy" || hasCode("album_lossy_consistency")) finding = "Album lossy match";
  else if (verdictClass === "ok") {
    if (verdict === "PROBABLY LOSSLESS") {
      if (coh === "rescued_lossless" || ev.coherencia_album) finding = "Album-verified";
      else if (esp.decaimiento_acustico_suave || esp.rolloff_banda_limitada_genuina) finding = "Acoustic / archival";
      else finding = "Likely lossless";
    } else if (esp.es_transferencia_dsd) finding = "DSD transfer";
    else if (bits >= 24 && sr >= 88200) finding = `Native ${bits}/${formatRateCompact(sr)}`;
    else if (sr === 44100 && bits === 16) finding = "Clean CD";
    else finding = "Clean";
  } else if (verdictClass === "neutral") {
    finding = "Indeterminate";
  }

  return {
    id: `qd-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
    _albumIndex: Number(albumIndex || 0),
    _origIndex: typeof ev.indice_original === "number" ? ev.indice_original : 999999,
    file_path: ev.ruta || "",
    filename,
    title: cleanQuickDropTrackTitle(filename),
    album_title: albumFolder ? albumFolder.split(/[\\/]/).pop() : "Quick Drop",
    album_artist: "",
    track_number: parseQuickDropTrackNum(filename),
    verdict,
    verdict_class: verdictClass,
    score: (verdictClass !== "neutral" && typeof ev.score === "number") ? Math.round(ev.score * 1000) / 10 : null,
    bit_depth: meta.bits_per_sample || null,
    sample_rate: meta.sample_rate || null,
    format: meta.format || "",
    vendor: typeof meta.vendor === "string" ? meta.vendor.trim() : "",
    is_float_pcm: Boolean(meta.is_float_pcm),
    dr: ev.dr ?? null,
    ceiling_hz: esp.techo_hz ?? null,
    md5_status: md5.estado || "",
    accuraterip: ev.accuraterip || null,
    album_coherence: ev.album_coherence_note || (ev.coherencia_album ? "Album coherence applied" : ""),
    primary_finding: finding,
    evidence,
    raw_result: ev,
    engine_version: state.engineVersion,
    reviewed: false,
  };
}

function scheduleIndexerFooterRender() {
  if (footerRafId != null) return;
  footerRafId = requestAnimationFrame(() => {
    footerRafId = null;
    renderIndexerFooter();
  });
}

function scheduleLibraryViewRefresh(terminalEvent = null) {
  if (terminalEvent) {
    libTerminalEvent = terminalEvent;
  }
  if (libRefreshRafId != null) return;
  libRefreshRafId = requestAnimationFrame(() => {
    libRefreshRafId = null;
    flushLibraryViewRefresh();
  });
}

async function flushLibraryViewRefresh() {
  if (libRefreshInFlight) {
    libRefreshNeedsFollowup = true;
    return;
  }
  libRefreshInFlight = true;
  const terminal = libTerminalEvent;
  libTerminalEvent = null;
  try {
    await refreshOverview();
    await refreshCurrentView({ preserveScroll: true });
    if (terminal) {
      showToast(t(state.lang, terminal === "cancelled" ? "toast.scanCancelledSaved" : "toast.scanComplete"));
    }
  } finally {
    libRefreshInFlight = false;
    if (libRefreshNeedsFollowup || libTerminalEvent) {
      libRefreshNeedsFollowup = false;
      scheduleLibraryViewRefresh();
    }
  }
}

function sortDropResultsInPlace() {
  if (!dropResultsDirty) return;
  dropResultsDirty = false;
  state.dropResults.sort((a, b) =>
    (a._albumIndex - b._albumIndex) ||
    (a._origIndex - b._origIndex) ||
    String(a.filename || "").localeCompare(String(b.filename || ""), undefined, { numeric: true, sensitivity: "base" })
  );
}

function scheduleQuickDropRender() {
  if (dropRafId != null) return;
  dropRafId = requestAnimationFrame(() => {
    dropRafId = null;
    sortDropResultsInPlace();
    if (state.view === "drop") renderQuickDrop({ preserveScroll: true });
  });
}

const onBackendEvent = async (ev) => {
  if (!ev || typeof ev !== "object") return;
  if (ev.lane === "library") {
    state.libraryStatus = {
      state: ev.state || state.libraryStatus.state,
      paused: Boolean(ev.paused),
      queued_albums: ev.queued_albums ?? state.libraryStatus.queued_albums,
      total_albums: ev.total_albums ?? state.libraryStatus.total_albums,
      done_albums: ev.done_albums ?? state.libraryStatus.done_albums,
      tracks_done: ev.tracks_done ?? state.libraryStatus.tracks_done,
      tracks_total: ev.tracks_total ?? state.libraryStatus.tracks_total,
      progress_pct: ev.progress_pct ?? state.libraryStatus.progress_pct,
      current_album: ev.current_album ?? state.libraryStatus.current_album,
      current_album_path: ev.current_album_path ?? state.libraryStatus.current_album_path,
      current_track_file: ev.current_track_file ?? ev.file ?? state.libraryStatus.current_track_file,
      current_track_index: ev.current_track_index ?? state.libraryStatus.current_track_index,
      current_track_total: ev.current_track_total ?? state.libraryStatus.current_track_total,
      active_workers: ev.active_workers ?? state.libraryStatus.active_workers,
      up_next: Array.isArray(ev.up_next) ? ev.up_next : state.libraryStatus.up_next,
    };
    if (ev.event === "started" || ev.event === "resumed" || ev.event === "finished" || ev.event === "up_to_date") {
      state.libraryScanStopped = false;
    } else if (ev.event === "cancelled") {
      state.libraryScanStopped = true;
    }
    scheduleIndexerFooterRender();

    if (ev.event === "album_done") {
      scheduleLibraryViewRefresh();
    } else if (ev.event === "finished" || ev.event === "cancelled") {
      scheduleLibraryViewRefresh(ev.event);
    } else if (ev.event === "up_to_date") {
      const missingMarked = Number(ev.missing_marked || 0);
      const restored = Number(ev.restored || 0);
      if (missingMarked > 0 || restored > 0) {
        scheduleLibraryViewRefresh();
        showToast(formatMissingReconcileToast(missingMarked, restored));
      } else {
        showToast(t(state.lang, "toast.albumsUpToDate"));
      }
    }
  } else if (ev.lane === "quick_drop") {
    if (ev.event === "track_result" && ev.result) {
      state.dropResults.push(normalizeQuickDropResult(ev.result, ev.album_folder, ev.album_index));
      dropResultsDirty = true;
      scheduleQuickDropRender();
    } else if (ev.event === "pdf_report" && ev.ruta) {
      state.dropPdfs.push(ev.ruta);
    } else if (ev.event === "finished" || ev.event === "cancelled" || ev.event === "error") {
      if (dropRafId != null) {
        cancelAnimationFrame(dropRafId);
        dropRafId = null;
      }
      sortDropResultsInPlace();
      state.dropRunning = false;
      if (api()) {
        const boot = await api().bootstrap();
        state.recentQuickDrops = boot.recent_quick_drops || state.recentQuickDrops;
      }
      if (state.view === "drop") {
        updateViewHeaderFromState();
        renderQuickDrop({ preserveScroll: true });
      }
      if (ev.event === "finished") {
        if (state.dropPdfs.length) {
          showPdfSavedToast(state.dropPdfs[0], state.dropPdfs.length - 1);
        } else {
          showToast(t(state.lang, "toast.dropAuditFinished", { n: ev.track_count || 0 }));
        }
      } else if (ev.event === "cancelled") {
        showToast(t(state.lang, "toast.dropCancelled"));
      } else if (ev.errors && ev.errors.length) {
        showToast(ev.errors[0]);
      }
    }
  } else if (ev.lane === "pdf" && ev.event === "pdf_done") {
    if (ev.ok && ev.pdf_path) {
      if (ev.album_id != null) {
        const aid = Number(ev.album_id);
        state.albumPdfPaths.set(aid, ev.pdf_path);
        if (state.activeAlbum && Number(state.activeAlbum.id) === aid) {
          state.activeAlbum.pdf_path = ev.pdf_path;
          if (state.view === "album_detail") renderAlbumDetail({ preserveScroll: true });
        }
        updateInspectorPdfButton();
      }
      showPdfSavedToast(ev.pdf_path);
    } else {
      showToast(ev.error || t(state.lang, "toast.couldNotGenPdf"));
    }
  } else if (ev.lane === "pdf" && ev.event === "quick_drop_pdf_done") {
    state.dropPdfGenerating = false;
    const paths = Array.isArray(ev.pdf_paths) && ev.pdf_paths.length
      ? ev.pdf_paths
      : (ev.pdf_path ? [ev.pdf_path] : []);
    if (ev.ok && paths.length) {
      state.dropPdfs = paths;
      if (state.view === "drop") renderQuickDrop({ preserveScroll: true });
      showPdfSavedToast(paths[0], paths.length - 1);
    } else {
      if (state.view === "drop") renderQuickDrop({ preserveScroll: true });
      showToast(ev.error || t(state.lang, "toast.couldNotGenPdf"));
    }
  } else if (ev.lane === "updater") {
    if (ev.event === "update_available") {
      state.updateInfo = ev.info;
      renderSidebarChrome();
      renderSettingsModal();
    } else if (ev.event === "download_started") {
      $("#upd-progress-wrap").hidden = false;
      $("#upd-progress-bar").style.width = "6%";
      $("#upd-sub").textContent = t(state.lang, "settings.updatesDownloading", { ver: ev.version });
      $("#btn-install-update").disabled = true;
    } else if (ev.event === "download_progress") {
      const pct = ev.total > 0 ? Math.min(99, Math.round((ev.downloaded / ev.total) * 100)) : 50;
      $("#upd-progress-wrap").hidden = false;
      $("#upd-progress-bar").style.width = `${pct}%`;
      $("#upd-sub").textContent = t(state.lang, "settings.updatesProgress", { pct });
    } else if (ev.event === "installing") {
      $("#upd-progress-bar").style.width = "100%";
      $("#upd-sub").textContent = t(state.lang, "settings.updatesInstalling", { ver: ev.version });
      showToast(t(state.lang, "toast.verifiedRestarting", { ver: ev.version }));
    } else if (ev.event === "download_error") {
      $("#upd-progress-wrap").hidden = true;
      $("#btn-install-update").disabled = false;
      $("#upd-sub").textContent = ev.error || t(state.lang, "settings.updatesDownloadFailed");
      showToast(ev.error || t(state.lang, "toast.updateVerifyFailed"));
    }
  }
};

const onNativeDrop = async (paths) => {
  dragDepth = 0;
  $("#drop-scrim").hidden = true;
  if (!Array.isArray(paths) || !paths.length) return;
  const first = paths[0];
  await launchQuickDrop(first);
};

if (typeof window !== "undefined") {
  window.__flacOnEvent = onBackendEvent;
  window.__flacOnNativeDrop = onNativeDrop;
}

/* ==========================================================================
   NAVIGATION, ACTIONS, COMMAND PALETTE & KEYBOARD SHORTCUTS
   ========================================================================== */
function navigateView(viewName) {
  clearTrackSelection({ repaint: false });
  state.view = viewName;
  state.smartFilter = null;
  state.rootFilter = null;
  state.albumId = null;
  state.lastOpenedAlbumId = null;
  state.albumsReturnState = null;
  state.pill = "all";
  updatePillUI();
  return refreshCurrentView({ resetScroll: true });
}

async function triggerAddLibraryFolder() {
  if (!api()) return;
  const picked = await api().pick_folder("");
  if (!picked || !picked.ok || !picked.path) return;
  openAddRootModal(picked.path);
}

function openAddRootModal(folderPath) {
  state.addRootDraft = {
    path: String(folderPath || ""),
    workers: Number(state.settings.workers || 0),
    pdf: Boolean(state.settings.library_pdf),
    pdf_dest_mode: state.settings.pdf_dest_mode === "custom" ? "custom" : "album",
    custom_pdf_dir: String(state.settings.custom_pdf_dir || ""),
    no_cache: false,
  };
  renderAddRootModal();
  $("#add-root-modal").classList.add("open");
}

function closeAddRootModal() {
  $("#add-root-modal").classList.remove("open");
}

function renderAddRootModal() {
  const d = state.addRootDraft;
  const pathEl = $("#add-root-path");
  pathEl.textContent = d.path || t(state.lang, "addRoot.noneSelected");
  pathEl.title = d.path || "";
  $("#sel-add-root-workers").innerHTML = buildWorkerOptionsHTML(d.workers);
  $("#chk-add-root-pdf").checked = Boolean(d.pdf);
  $("#chk-add-root-nocache").checked = Boolean(d.no_cache);
  $("#add-root-pdf-card").hidden = !d.pdf;
  $$("input[name='add-root-pdf-dest']").forEach((r) => {
    r.checked = r.value === d.pdf_dest_mode;
  });
  $("#add-root-pdf-dir-row").hidden = !d.pdf || d.pdf_dest_mode !== "custom";
  $("#inp-add-root-pdf-dir").value = d.custom_pdf_dir || "";
}

async function confirmAddLibraryFolder() {
  if (!api()) return;
  const d = state.addRootDraft;
  if (!d.path) {
    showToast(t(state.lang, "toast.chooseFolderFirst"));
    return;
  }
  if (d.pdf && d.pdf_dest_mode === "custom" && !d.custom_pdf_dir.trim()) {
    showToast(t(state.lang, "toast.selectCustomPdfReports"));
    return;
  }
  const btn = $("#btn-confirm-add-root");
  btn.disabled = true;
  try {
    const res = await api().add_library_folder(d.path, {
      workers: Number(d.workers || 0),
      pdf: Boolean(d.pdf),
      pdf_dest_mode: d.pdf_dest_mode,
      custom_pdf_dir: d.custom_pdf_dir.trim(),
      no_cache: Boolean(d.no_cache),
    });
    if (!res || res.cancelled) return;
    if (!res.ok) {
      showToast(res.error || t(state.lang, "toast.couldNotAddFolder"));
      return;
    }
    closeAddRootModal();
    state.roots = res.roots || state.roots;
    state.libraryStatus = res.library_status || state.libraryStatus;
    if (res.settings) {
      state.settings = { ...state.settings, ...res.settings };
      state.dropWorkers = Number(state.settings.workers || 0);
      state.dropPdfDest = state.settings.pdf_dest_mode || "album";
      state.dropCustomPdfDir = state.settings.custom_pdf_dir || "";
    }
    renderSidebarChrome();
    const q = res.scan ? res.scan.queued : 0;
    const albumWord = state.lang === "es"
      ? (q === 1 ? "álbum" : "álbumes")
      : (q === 1 ? "album" : "albums");
    showToast(q > 0 ? t(state.lang, "toast.indexingAlbums", { n: q, albumWord }) : t(state.lang, "toast.folderAddedUpToDate"));
    await refreshCurrentView();
  } finally {
    btn.disabled = false;
  }
}

function openScanActivityModal() {
  renderScanActivityModal();
  $("#activity-modal").classList.add("open");
}

function closeScanActivityModal() {
  $("#activity-modal").classList.remove("open");
}

function renderScanActivityModal() {
  const st = state.libraryStatus || {};
  const active = st.state === "scanning" || st.state === "pausing" || st.state === "paused";
  const dot = $("#act-dot");
  dot.classList.remove("scanning", "paused");
  if (st.state === "scanning" || st.state === "pausing") dot.classList.add("scanning");
  else if (st.state === "paused") dot.classList.add("paused");

  const stateLabel = st.state === "scanning"
    ? t(state.lang, "activity.scanning")
    : (st.state === "pausing"
      ? t(state.lang, "activity.pausing")
      : (st.state === "paused"
        ? t(state.lang, "activity.paused")
        : (state.libraryScanStopped ? t(state.lang, "activity.stopped") : t(state.lang, "activity.idle"))));
  $("#act-state-badge").textContent = stateLabel;

  const actRescan = $("#act-btn-rescan");
  const actStop = $("#act-btn-stop");
  if (st.state === "scanning") {
    actRescan.textContent = t(state.lang, "footer.pause");
    actStop.hidden = false;
  } else if (st.state === "paused" || st.state === "pausing") {
    actRescan.textContent = t(state.lang, "footer.resume");
    actStop.hidden = false;
  } else {
    actRescan.textContent = state.libraryScanStopped
      ? t(state.lang, "activity.scanRemaining")
      : t(state.lang, "activity.rescanLibrary");
    actStop.hidden = true;
  }

  const prog = computeLibraryProgress(st);
  const pctLabel = active ? prog.label : "100%";
  const barWidth = active ? `${prog.barPct.toFixed(1)}%` : "100%";
  const barCls = st.state === "scanning" || st.state === "pausing" ? "progress-fill scanning" : "progress-fill";
  const upNext = Array.isArray(st.up_next) ? st.up_next : [];
  const workers = Number(st.active_workers || state.settings.workers || Math.min(8, state.cpuCount));
  const albumsStr = t(state.lang, state.counts.albums === 1 ? "nav.folderAlbumOne" : "nav.folderAlbumMany", {
    n: state.counts.albums,
  });

  const summaryHTML = active ? `
    <div class="act-summary-card">
      <div class="drop-pdf-kicker">${esc(t(state.lang, "activity.currentlyScanning"))}</div>
      <div class="act-album-title">${esc(st.current_album || t(state.lang, "activity.discoveringAlbums"))}</div>
      ${st.current_album_path ? `<div class="act-path" title="${esc(st.current_album_path)}">${esc(st.current_album_path)}</div>` : ""}
      <div class="act-track-row">
        <span class="act-track-name" title="${esc(st.current_track_file || "")}">
          ${esc(t(state.lang, "footer.trackLine", { cur: Math.min(prog.curIdx, prog.curTot), total: prog.curTot }))}${st.current_track_file ? ` · ${esc(st.current_track_file)}` : ""}
        </span>
        <span>${pctLabel}</span>
      </div>
      <div class="progress-track"><div class="${barCls}" style="width:${barWidth}"></div></div>
      <div class="act-meta-pills">
        ${prog.tracksTotal > 0 ? `<span class="act-pill">${esc(t(state.lang, "view.metaTrackMany", { n: `${prog.tracksDone}/${prog.tracksTotal}` }))}</span>` : ""}
        <span class="act-pill">${esc(t(state.lang, "activity.albumOf", { cur: Math.min(prog.albumsDone + 1, prog.albumsTotal), total: prog.albumsTotal }))}</span>
        <span class="act-pill">${esc(t(state.lang, workers === 1 ? "rail.workerOne" : "rail.workerMany", { n: workers }).replace(/^rail\..*$/, `${workers} ${t(state.lang, workers === 1 ? "footer.workerOne" : "footer.workerMany")}`))}</span>
        <span class="act-pill">${esc(t(state.lang, "activity.queued", { n: upNext.length }))}</span>
      </div>
    </div>` : `
    <div class="act-summary-card">
      <div class="act-album-title">${esc(state.libraryScanStopped
        ? t(state.lang, "activity.stoppedSummary")
        : (state.counts.albums ? t(state.lang, "activity.upToDateSummary") : t(state.lang, "activity.emptySummary")))}</div>
      <div class="settings-sub">${esc(t(state.lang, "activity.summaryMeta", { albums: albumsStr, tracks: state.counts.tracks, ver: state.engineVersion }))}</div>
    </div>`;

  const queueHTML = upNext.length ? `
    <div>
      <div class="drop-pdf-kicker" style="margin-bottom:6px">${esc(t(state.lang, "activity.upNext", { n: upNext.length }))}</div>
      <div class="upnext-list">
        ${upNext.map((item, idx) => `
          <div class="upnext-row" title="${esc(item.folder_path || item.title)}">
            <span class="upnext-name"><span class="mono" style="color:var(--text-tertiary);margin-right:8px">${String(idx + 1).padStart(2, "0")}</span>${esc(item.title)}</span>
            <span class="mono" style="font-size:11px;color:var(--text-tertiary);flex-shrink:0">${esc(t(state.lang, "albums.footTracks", { n: item.track_count || 0 }))}</span>
          </div>
        `).join("")}
      </div>
    </div>` : (active ? `<div class="settings-sub">${esc(t(state.lang, "activity.finalAlbum"))}</div>` : "");

  $("#act-body").innerHTML = summaryHTML + queueHTML;
}

function openSettings() {
  renderSettingsModal();
  $("#settings-modal").classList.add("open");
}

function closeSettings() {
  $("#settings-modal").classList.remove("open");
}

function renderSettingsModal() {
  const langSel = $("#sel-settings-language");
  if (langSel) {
    langSel.value = normalizeLang(state.lang);
  }
  const startupSel = $("#sel-settings-startup-view");
  if (startupSel) {
    const sv = state.settings.startup_view;
    startupSel.value = ["auto", "drop", "albums"].includes(sv) ? sv : "auto";
  }
  $("#sel-settings-workers").innerHTML = buildWorkerOptionsHTML(state.settings.workers);
  $("#chk-settings-lib-pdf").checked = Boolean(state.settings.library_pdf);
  const dest = state.settings.pdf_dest_mode === "custom" ? "custom" : "album";
  $("#sel-settings-pdf-dest").value = dest;
  $("#settings-pdf-dir-row").hidden = dest !== "custom";
  $("#inp-settings-pdf-dir").value = state.settings.custom_pdf_dir || "";

  const incFolders = state.settings.report_include_folder_names !== false;
  const driveChk = $("#chk-settings-report-drive-path");
  const folderChk = $("#chk-settings-report-folder-names");
  if (folderChk) folderChk.checked = incFolders;
  if (driveChk) {
    driveChk.checked = incFolders && Boolean(state.settings.report_include_drive_path);
    driveChk.disabled = !incFolders;
  }

  $("#chk-offline-mode").checked = Boolean(state.settings.offline_mode);
  const info = state.updateInfo;
  const installBtn = $("#btn-install-update");
  if (info && info.available) {
    $("#upd-title").textContent = t(state.lang, "settings.updateAvailTitle", { ver: info.version });
    $("#upd-sub").textContent = state.portable || info.is_portable
      ? t(state.lang, "settings.updatesSubPortable")
      : t(state.lang, "settings.updatesSubInstaller");
    installBtn.textContent = state.portable || info.is_portable
      ? t(state.lang, "settings.openRelease")
      : t(state.lang, "settings.installRestart");
    installBtn.hidden = false;
    installBtn.disabled = false;
  } else {
    $("#upd-title").textContent = t(state.lang, "settings.updateTitleVer", { ver: state.appVersion });
    $("#upd-sub").textContent = state.settings.offline_mode
      ? t(state.lang, "settings.updatesSubOffline")
      : t(state.lang, "settings.updatesSub");
    installBtn.hidden = true;
  }
}

function openCmd() {
  $("#cmd-modal").classList.add("open");
  $("#cmd-input").value = "";
  state.cmdActiveIdx = 0;
  renderCmd("");
  $("#cmd-input").focus();
}

function closeCmd() {
  $("#cmd-modal").classList.remove("open");
}

function buildCmdBaseItems() {
  return [
    { kind: t(state.lang, "cmd.kindAction"), label: t(state.lang, "cmd.addFolder"), meta: t(state.lang, "cmd.library"), run: () => triggerAddLibraryFolder() },
    { kind: t(state.lang, "cmd.kindAction"), label: t(state.lang, "cmd.toggleTheme"), meta: t(state.lang, "cmd.appearance"), run: () => toggleTheme() },
    { kind: t(state.lang, "cmd.kindAction"), label: t(state.lang, "cmd.settings"), meta: state.settings.offline_mode ? t(state.lang, "cmd.offline") : `v${state.appVersion}`, run: () => openSettings() },
    { kind: t(state.lang, "cmd.kindView"), label: t(state.lang, "cmd.openAlbums"), meta: t(state.lang, state.counts.albums === 1 ? "nav.folderAlbumOne" : "nav.folderAlbumMany", { n: state.counts.albums }), run: () => navigateView("albums") },
    { kind: t(state.lang, "cmd.kindView"), label: t(state.lang, "cmd.openNeedsReview"), meta: t(state.lang, "cmd.metaFlagged", { n: state.counts.needs_review }), run: () => navigateView("needs_review") },
    { kind: t(state.lang, "cmd.kindView"), label: t(state.lang, "cmd.openQuickDrop"), meta: t(state.lang, "view.metaDrop"), run: () => navigateView("drop") },
    { kind: t(state.lang, "cmd.kindAction"), label: t(state.lang, "cmd.runScan"), meta: t(state.lang, "footer.engine", { ver: state.engineVersion }), run: () => api() && api().rescan_library(null, false) },
  ];
}

function paintCmdItems(items) {
  state.cmdItems = items;
  state.cmdActiveIdx = Math.min(state.cmdActiveIdx, Math.max(0, items.length - 1));
  $("#cmd-results").innerHTML = items.map((i, idx) => `
    <button class="cmd-row ${idx === state.cmdActiveIdx ? "active" : ""}" data-cmd="${idx}">
      <span><strong>${esc(i.label)}</strong> <span style="color:var(--text-tertiary);margin-left:6px">${esc(i.kind)}</span></span>
      <span class="mono" style="font-size:11px;color:var(--text-tertiary)">${esc(i.meta)}</span>
    </button>
  `).join("");
  $$("[data-cmd]").forEach((b) => {
    b.onclick = () => {
      const item = state.cmdItems[Number(b.dataset.cmd)];
      if (item) item.run();
      closeCmd();
    };
  });
}

function mapAlbumsToCmd(albums) {
  return (albums || []).map((a) => ({
    kind: t(state.lang, "cmd.kindAlbum"),
    label: `${a.artist} — ${a.title}`,
    meta: formatAlbumFormat(a.bit_depth, a.sample_rate),
    run: () => {
      clearTrackSelection({ repaint: false });
      state.view = "album_detail";
      state.albumId = a.id;
      state.smartFilter = null;
      state.pill = "all";
      updatePillUI();
      refreshCurrentView();
    },
  }));
}

function mapTracksToCmd(tracks) {
  return (tracks || []).map((tr) => {
    const artist = String(tr.artist || tr.album_artist || "").trim();
    return {
      kind: t(state.lang, "cmd.kindTrack"),
      label: artist ? `${artist} — ${tr.title}` : tr.title,
      meta: tr.primary_finding
        ? translatePrimaryFinding(state.lang, tr.primary_finding)
        : translateVerdict(state.lang, tr.verdict, true, Boolean(tr.reviewed)),
      run: () => selectLibraryTrack(tr.id),
    };
  });
}

function renderCmd(query) {
  const rawQuery = String(query || "").trim();
  const lq = rawQuery.toLowerCase();
  const base = buildCmdBaseItems().filter(
    (i) => !lq || i.label.toLowerCase().includes(lq) || String(i.meta).toLowerCase().includes(lq)
  );

  // Instant in-memory preview while the debounced SQLite search runs across the full library.
  const localAlbums = mapAlbumsToCmd(state.albums.slice(0, 20)).filter(
    (i) => !lq || i.label.toLowerCase().includes(lq) || String(i.meta).toLowerCase().includes(lq)
  );
  const localTracks = mapTracksToCmd(state.tracks.slice(0, 20)).filter(
    (i) => !lq || i.label.toLowerCase().includes(lq) || String(i.meta).toLowerCase().includes(lq)
  );
  paintCmdItems([...base, ...localAlbums, ...localTracks].slice(0, 10));

  clearTimeout(cmdSearchTimer);
  const seq = ++cmdSearchSeq;
  if (!api() || typeof api().search_library !== "function") return;
  cmdSearchTimer = setTimeout(async () => {
    const res = await api().search_library(rawQuery, 10);
    if (seq !== cmdSearchSeq || !$("#cmd-modal").classList.contains("open")) return;
    if (!res || !res.ok) return;
    const dbAlbums = mapAlbumsToCmd(res.albums);
    const dbTracks = mapTracksToCmd(res.tracks);
    const merged = rawQuery
      ? [...dbAlbums, ...dbTracks, ...base].slice(0, 10)
      : [...base, ...dbAlbums, ...dbTracks].slice(0, 10);
    paintCmdItems(merged);
  }, rawQuery ? 90 : 0);
}

function bindStaticEvents() {
  $$(".nav-item[data-view]").forEach((btn) => {
    btn.onclick = () => navigateView(btn.dataset.view);
  });
  $$(".nav-item[data-smart]").forEach((btn) => {
    btn.onclick = () => {
      clearTrackSelection({ repaint: false });
      state.view = "tracks";
      state.smartFilter = btn.dataset.smart;
      state.rootFilter = null;
      state.albumId = null;
      state.lastOpenedAlbumId = null;
      state.albumsReturnState = null;
      state.pill = "all";
      updatePillUI();
      refreshCurrentView({ resetScroll: true });
    };
  });

  $("#btn-add-root-cta").onclick = triggerAddLibraryFolder;
  $("#btn-add-folder").onclick = triggerAddLibraryFolder;

  $("#btn-back").onclick = () => {
    navGoBack();
  };

  $$("#filter-pills .seg-btn").forEach((b) => {
    b.onclick = () => {
      clearTrackSelection({ repaint: false });
      state.pill = b.dataset.pill;
      updatePillUI();
      refreshCurrentView({ resetScroll: true });
    };
  });

  $$("#albums-view-toggle [data-albums-view]").forEach((b) => {
    b.onclick = () => {
      const next = b.dataset.albumsView === "list" ? "list" : "grid";
      if (state.albumsView === next) return;
      state.albumsView = next;
      state.settings.albums_view = next;
      updateAlbumsViewToggleUI();
      if (api()) api().save_preferences({ albums_view: next });
      if (state.view === "albums") renderAlbumsView({ preserveScroll: true });
    };
  });

  $("#sel-albums-sort").onchange = (e) => {
    const key = e.target.value || "artist";
    setAlbumsSort(key, Boolean(DEFAULT_ALBUM_SORT_DESC[key]));
  };
  $("#btn-albums-sort-dir").onclick = () => {
    setAlbumsSort(state.albumsSort, !state.albumsSortDesc);
  };

  // Expanded Spectrogram Lightbox bindings
  $("#btn-close-spec-modal").onclick = closeSpectrogramLightbox;
  $("#spec-modal").onclick = (e) => { if (e.target.id === "spec-modal") closeSpectrogramLightbox(); };
  $("#lb-prev-track").onclick = () => stepLightboxTrack(-1);
  $("#lb-next-track").onclick = () => stepLightboxTrack(1);
  $("#lb-zoom-full").onclick = () => {
    state.specZoom = "full";
    drawLightboxSpectrogram();
    if (state.selectedTrack) renderInspector(state.selectedTrack);
  };
  $("#lb-zoom-high").onclick = () => {
    state.specZoom = "high";
    drawLightboxSpectrogram();
    if (state.selectedTrack) renderInspector(state.selectedTrack);
  };
  $("#lb-markers-btn").onclick = () => {
    if ($("#lb-markers-btn").disabled) return;
    state.specOverlay = !state.specOverlay;
    drawLightboxSpectrogram();
    if (state.selectedTrack) renderInspector(state.selectedTrack);
  };

  // Multi-select albums action bar bindings
  $("#btn-sel-albums-all").onclick = () => {
    state.lastOpenedAlbumId = null;
    state.albums.forEach((a) => state.selectedAlbumIds.add(Number(a.id)));
    updateAlbumSelectBar();
    renderAlbumsView({ preserveScroll: true });
  };
  $("#btn-sel-albums-none").onclick = () => {
    state.selectedAlbumIds.clear();
    updateAlbumSelectBar();
    renderAlbumsView({ preserveScroll: true });
  };
  $("#btn-sel-albums-reverify").onclick = () => reverifySelectedAlbums();
  $("#btn-sel-albums-remove").onclick = () => {
    const selected = state.albums.filter((a) => state.selectedAlbumIds.has(Number(a.id)));
    if (selected.length) openRemoveAlbumsModal(selected);
  };
  $("#btn-sel-albums-done").onclick = () => exitAlbumSelectMode();

  // Multi-select tracks action bar bindings
  $("#btn-sel-tracks-all").onclick = () => selectAllVisibleTracks();
  $("#btn-sel-tracks-none").onclick = () => clearTrackSelection({ keepMode: true });
  $("#btn-sel-tracks-review").onclick = async () => {
    await applyTracksReviewed(Array.from(state.selectedTrackIds), true, null);
  };
  $("#btn-sel-tracks-unreview").onclick = async () => {
    await applyTracksReviewed(Array.from(state.selectedTrackIds), false, null);
  };
  $("#btn-sel-tracks-done").onclick = () => exitTrackSelectMode();

  // Scan Activity modal bindings
  $("#btn-scan-activity").onclick = (e) => {
    if (e.target.closest("#idx-btn") || e.target.closest("#idx-cancel")) return;
    openScanActivityModal();
  };
  $("#btn-scan-activity").onkeydown = (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      openScanActivityModal();
    }
  };
  $("#btn-close-activity").onclick = closeScanActivityModal;
  $("#act-btn-close").onclick = closeScanActivityModal;
  $("#activity-modal").onclick = (e) => { if (e.target.id === "activity-modal") closeScanActivityModal(); };
  $("#act-btn-rescan").onclick = async () => {
    $("#idx-btn").click();
  };
  $("#act-btn-stop").onclick = async () => {
    if (api()) await api().cancel_library_scan();
  };

  // Add Library Folder modal bindings
  $("#btn-close-add-root").onclick = closeAddRootModal;
  $("#btn-cancel-add-root").onclick = closeAddRootModal;
  $("#add-root-modal").onclick = (e) => { if (e.target.id === "add-root-modal") closeAddRootModal(); };
  $("#btn-add-root-change").onclick = async () => {
    if (!api()) return;
    const picked = await api().pick_folder(state.addRootDraft.path);
    if (picked && picked.ok && picked.path) {
      state.addRootDraft.path = picked.path;
      renderAddRootModal();
    }
  };
  $("#sel-add-root-workers").onchange = (e) => {
    state.addRootDraft.workers = Number(e.target.value || 0);
  };
  $("#chk-add-root-pdf").onchange = (e) => {
    state.addRootDraft.pdf = e.target.checked;
    renderAddRootModal();
  };
  $("#chk-add-root-nocache").onchange = (e) => {
    state.addRootDraft.no_cache = e.target.checked;
  };
  $$("input[name='add-root-pdf-dest']").forEach((r) => {
    r.onchange = (e) => {
      state.addRootDraft.pdf_dest_mode = e.target.value === "custom" ? "custom" : "album";
      renderAddRootModal();
    };
  });
  $("#inp-add-root-pdf-dir").oninput = (e) => {
    state.addRootDraft.custom_pdf_dir = e.target.value.trim();
  };
  $("#btn-add-root-pick-pdf").onclick = async () => {
    if (!api()) return;
    const picked = await api().pick_folder(state.addRootDraft.custom_pdf_dir);
    if (picked && picked.ok && picked.path) {
      state.addRootDraft.custom_pdf_dir = picked.path;
      renderAddRootModal();
    }
  };
  $("#btn-confirm-add-root").onclick = confirmAddLibraryFolder;

  // Settings modal preferences bindings
  const langSel = $("#sel-settings-language");
  if (langSel) {
    langSel.onchange = (e) => {
      applyLanguage(e.target.value, { persist: true });
    };
  }
  const startupSel = $("#sel-settings-startup-view");
  if (startupSel) {
    startupSel.onchange = async (e) => {
      const val = ["auto", "drop", "albums"].includes(e.target.value) ? e.target.value : "auto";
      state.settings.startup_view = val;
      if (api()) await api().save_preferences({ startup_view: val });
    };
  }
  $("#sel-settings-workers").onchange = async (e) => {
    const val = Number(e.target.value || 0);
    state.settings.workers = val;
    state.dropWorkers = val;
    if (api()) await api().save_preferences({ workers: val });
  };
  $("#chk-settings-lib-pdf").onchange = async (e) => {
    const enabled = e.target.checked;
    state.settings.library_pdf = enabled;
    if (api()) await api().save_preferences({ library_pdf: enabled });
  };
  $("#sel-settings-pdf-dest").onchange = async (e) => {
    const mode = e.target.value === "custom" ? "custom" : "album";
    state.settings.pdf_dest_mode = mode;
    state.dropPdfDest = mode;
    renderSettingsModal();
    if (api()) await api().save_preferences({ pdf_dest_mode: mode });
  };
  $("#inp-settings-pdf-dir").onchange = async (e) => {
    const dir = e.target.value.trim();
    state.settings.custom_pdf_dir = dir;
    state.dropCustomPdfDir = dir;
    if (api()) await api().save_preferences({ custom_pdf_dir: dir });
  };
  $("#btn-settings-pick-pdf").onclick = async () => {
    if (!api()) return;
    const picked = await api().pick_folder(state.settings.custom_pdf_dir || "");
    if (picked && picked.ok && picked.path) {
      state.settings.custom_pdf_dir = picked.path;
      state.dropCustomPdfDir = picked.path;
      renderSettingsModal();
      await api().save_preferences({ custom_pdf_dir: picked.path });
    }
  };
  const drivePathChk = $("#chk-settings-report-drive-path");
  if (drivePathChk) {
    drivePathChk.onchange = async (e) => {
      const enabled = e.target.checked;
      state.settings.report_include_drive_path = enabled;
      if (api()) await api().save_preferences({ report_include_drive_path: enabled });
    };
  }
  const folderNamesChk = $("#chk-settings-report-folder-names");
  if (folderNamesChk) {
    folderNamesChk.onchange = async (e) => {
      const enabled = e.target.checked;
      state.settings.report_include_folder_names = enabled;
      const updates = { report_include_folder_names: enabled };
      if (!enabled) {
        state.settings.report_include_drive_path = false;
        updates.report_include_drive_path = false;
      }
      renderSettingsModal();
      if (api()) await api().save_preferences(updates);
    };
  }

  $("#search-input").addEventListener("input", (e) => {
    state.search = e.target.value;
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      clearTrackSelection({ repaint: false });
      refreshCurrentView({ resetScroll: true });
    }, 110);
  });

  $("#btn-theme").onclick = toggleTheme;
  $("#btn-settings").onclick = openSettings;
  $("#btn-update-pill").onclick = openSettings;
  $("#btn-close-settings").onclick = closeSettings;
  $("#settings-modal").onclick = (e) => { if (e.target.id === "settings-modal") closeSettings(); };
  $("#chk-offline-mode").onchange = async (e) => {
    const enabled = e.target.checked;
    state.settings.offline_mode = enabled;
    if (enabled) state.updateInfo = null;
    if (api()) await api().set_offline_mode(enabled);
    renderSidebarChrome();
    renderSettingsModal();
    showToast(enabled ? t(state.lang, "toast.offlineEnabled") : t(state.lang, "toast.offlineDisabled"));
  };
  $("#btn-check-updates").onclick = async () => {
    if (!api()) return;
    $("#upd-sub").textContent = t(state.lang, "settings.updatesChecking");
    const res = await api().check_updates(true);
    if (res && res.available) {
      state.updateInfo = res;
      renderSidebarChrome();
      renderSettingsModal();
    } else if (res && res.ok) {
      $("#upd-sub").textContent = res.message || t(state.lang, "settings.updatesUpToDate", { ver: state.appVersion });
      showToast(
        res.skipped === "unsupported_platform" || res.reason === "offline_mode"
          ? (res.message || t(state.lang, "toast.autoUpdatesDisabledPlatform"))
          : t(state.lang, "toast.appUpToDate")
      );
    } else {
      $("#upd-sub").textContent = (res && res.error) || t(state.lang, "settings.updatesReachError");
    }
  };
  $("#btn-install-update").onclick = async () => {
    if (!api()) return;
    const res = await api().install_update();
    if (res && res.mode === "portable") {
      showToast(t(state.lang, "toast.openedReleasePage"));
      closeSettings();
    } else if (res && !res.ok) {
      showToast(res.error || t(state.lang, "toast.updateFailed"));
    }
  };
  $("#btn-close-insp").onclick = closeInspector;

  $("#btn-mark-reviewed").onclick = async () => {
    const tr = state.selectedTrack;
    if (!tr || typeof tr.id !== "number" || !api()) return;
    await applyTracksReviewed([tr.id], !tr.reviewed, tr.reviewed_note || "");
  };

  $("#btn-pdf").onclick = async () => {
    const tr = state.selectedTrack;
    if (!tr || !api()) return;
    if (typeof tr.album_id === "number") {
      const existingPdf = getKnownAlbumPdfPath(tr.album_id);
      if (existingPdf) {
        const res = await api().open_external_path(existingPdf);
        if (res && res.ok) return;
        clearMissingAlbumPdf(tr.album_id);
      }
      showToast(t(state.lang, "toast.generatingAlbumPdf"));
      await api().generate_album_pdf(tr.album_id, "album", "");
    } else if (state.dropPdfs[0]) {
      await api().open_external_path(state.dropPdfs[0]);
    } else if (state.dropResults.length && !state.dropRunning) {
      await generateQuickDropPdf();
    } else {
      showToast(t(state.lang, "toast.waitDropPdf"));
    }
  };

  $("#btn-reveal").onclick = async () => {
    const tr = state.selectedTrack;
    if (!tr || !tr.file_path || !api()) return;
    const res = await api().reveal_in_explorer(tr.file_path);
    if (!res.ok) showToast(res.error || t(state.lang, "toast.couldNotOpenExplorer"));
  };

  $("#btn-copy-diag").onclick = async () => {
    await copyTrackDiagnosticJson(state.selectedTrack);
  };

  $("#btn-report-verdict").onclick = async () => {
    const tr = state.selectedTrack;
    if (!tr) return;
    const isLib = typeof tr.id === "number";
    const rawAlbumTracks = !isLib
      ? state.dropResults.map((x) => x.raw_result).filter(Boolean)
      : null;
    await openReportVerdictModal({
      scope: "track",
      trackId: isLib ? tr.id : null,
      albumId: typeof tr.album_id === "number" ? tr.album_id : null,
      rawTrack: !isLib ? (tr.raw_result || null) : null,
      rawAlbumTracks,
      albumTitle: tr.album_title || (state.dropTarget ? state.dropTarget.split(/[\\/]/).pop() : ""),
      label: tr.filename || tr.title || "Track",
    });
  };

  // Report Verdict Issue modal controls
  $("#btn-close-report-verdict").onclick = closeReportVerdictModal;
  $("#btn-rep-done").onclick = closeReportVerdictModal;
  $("#report-verdict-modal").onclick = (e) => {
    if (e.target.id === "report-verdict-modal") closeReportVerdictModal();
  };
  $("#btn-rep-copy-email").onclick = async () => {
    const email = ($("#rep-private-email").textContent || "flac-verifier@pm.me").trim();
    const ok = await copyTextToClipboard(email);
    showToast(ok ? t(state.lang, "toast.copiedEmail", { email }) : t(state.lang, "toast.couldNotCopyEmail"));
  };
  $("#btn-rep-copy-url").onclick = async () => {
    const url = ($("#rep-offline-url").value || "").trim();
    if (!url) return;
    const ok = await copyTextToClipboard(url);
    showToast(ok ? t(state.lang, "toast.copiedUrl") : t(state.lang, "toast.couldNotCopyUrl"));
  };

  $("#btn-export").onclick = (e) => {
    e.stopPropagation();
    toggleExportPopover();
  };
  $$("#export-popover [data-export-fmt]").forEach((btn) => {
    btn.onclick = (e) => {
      e.stopPropagation();
      runTrackExport(btn.dataset.exportFmt);
    };
  });

  // Remove Album confirmation modal
  $("#btn-close-remove-album").onclick = closeRemoveAlbumModal;
  $("#btn-cancel-remove-album").onclick = closeRemoveAlbumModal;
  $("#remove-album-modal").onclick = (e) => {
    if (e.target.id === "remove-album-modal") closeRemoveAlbumModal();
  };
  $("#btn-confirm-remove-album").onclick = confirmRemoveAlbum;

  // Dismiss floating popovers / context menus on outside click, scroll, or resize
  document.addEventListener("click", (e) => {
    if (!e.target.closest("#export-menu-wrap")) closeExportPopover();
    if (!e.target.closest("#alb-pdf-menu-wrap")) closeAlbumPdfPopover();
    if (!e.target.closest("#album-ctx-menu") && !e.target.closest("[data-album-menu]")) {
      closeAlbumContextMenu();
    }
    if (!e.target.closest("#track-ctx-menu")) {
      closeTrackContextMenu();
    }
    if (
      state.view === "albums" &&
      state.lastOpenedAlbumId != null &&
      !e.target.closest("[data-open-album]") &&
      !e.target.closest("#btn-back") &&
      !e.target.closest("#albums-view-toggle") &&
      !e.target.closest("#album-ctx-menu") &&
      !e.target.closest("[data-album-menu]") &&
      !e.target.closest(".modal-backdrop.open") &&
      !e.target.closest(".popover-menu:not([hidden])")
    ) {
      clearLastOpenedAlbumHighlight();
    }
    if (
      !state.trackSelectMode &&
      isTrackTableView() &&
      state.selectedTrackIds.size > 1 &&
      !e.target.closest(".track-row") &&
      !e.target.closest("#tracks-select-bar") &&
      !e.target.closest("#track-ctx-menu") &&
      !e.target.closest("#inspector") &&
      !e.target.closest(".modal-backdrop.open") &&
      !e.target.closest(".popover-menu:not([hidden])")
    ) {
      collapseTrackSelectionToActive();
    }
  });
  window.addEventListener("resize", () => {
    closeAlbumContextMenu();
    closeTrackContextMenu();
    closeExportPopover();
    closeAlbumPdfPopover();
  });
  $("#viewport").addEventListener("scroll", () => {
    closeAlbumContextMenu();
    closeTrackContextMenu();
    closeAlbumPdfPopover();
  }, { passive: true });

  $("#idx-btn").onclick = async (e) => {
    e.stopPropagation();
    if (!api()) return;
    const st = state.libraryStatus.state;
    if (st === "scanning") await api().pause_library_scan();
    else if (st === "paused" || st === "pausing") await api().resume_library_scan();
    else {
      const res = await api().rescan_library(null, false);
      if (res && res.scan && res.scan.queued === 0) {
        const missingMarked = Number(res.scan.missing_marked || 0);
        const restored = Number(res.scan.restored || 0);
        if (missingMarked > 0 || restored > 0) {
          scheduleLibraryViewRefresh();
          showToast(formatMissingReconcileToast(missingMarked, restored));
        } else {
          const empty = Number(res.scan.discovered || 0) === 0 && Number(state.counts.albums || 0) === 0;
          showToast(t(state.lang, empty ? "toast.noFoldersToScan" : "toast.libraryUpToDateToast"));
        }
      }
    }
  };
  const pruneBtn = $("#btn-prune-missing");
  if (pruneBtn) {
    pruneBtn.onclick = () => pruneMissingAlbums();
  }
  $("#idx-cancel").onclick = async (e) => {
    e.stopPropagation();
    if (api()) await api().cancel_library_scan();
  };

  $("#btn-reverify-flagged").onclick = async () => {
    if (!api()) return;
    const res = await api().rescan_outdated(true);
    if (res.ok) showToast(t(state.lang, "toast.queuedFlaggedOutdated", { n: res.queued, ver: state.engineVersion }));
  };
  $("#btn-reverify-all").onclick = async () => {
    if (!api()) return;
    const res = await api().rescan_outdated(false);
    if (res.ok) showToast(t(state.lang, "toast.queuedAllOutdated", { n: res.queued, ver: state.engineVersion }));
  };
  $("#btn-dismiss-banner").onclick = () => {
    state.bannerDismissed = true;
    $("#engine-banner").hidden = true;
  };

  // Command palette
  $("#cmd-input").oninput = (e) => {
    state.cmdActiveIdx = 0;
    renderCmd(e.target.value);
  };
  $("#cmd-modal").onclick = (e) => { if (e.target.id === "cmd-modal") closeCmd(); };

  // Keyboard shortcuts
  document.addEventListener("keydown", (e) => {
    const cmdOpen = $("#cmd-modal").classList.contains("open");
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      cmdOpen ? closeCmd() : openCmd();
      return;
    }
    if (cmdOpen) {
      if (e.key === "Escape") { closeCmd(); return; }
      if (e.key === "ArrowDown" && state.cmdItems.length) {
        e.preventDefault();
        state.cmdActiveIdx = (state.cmdActiveIdx + 1) % state.cmdItems.length;
        renderCmd($("#cmd-input").value);
      } else if (e.key === "ArrowUp" && state.cmdItems.length) {
        e.preventDefault();
        state.cmdActiveIdx = (state.cmdActiveIdx - 1 + state.cmdItems.length) % state.cmdItems.length;
        renderCmd($("#cmd-input").value);
      } else if (e.key === "Enter" && state.cmdItems[state.cmdActiveIdx]) {
        e.preventDefault();
        state.cmdItems[state.cmdActiveIdx].run();
        closeCmd();
      }
      return;
    }
    if (e.key === "Escape") {
      if ($("#track-ctx-menu") && !$("#track-ctx-menu").hidden) closeTrackContextMenu();
      else if (!$("#album-ctx-menu").hidden) closeAlbumContextMenu();
      else if ($("#alb-pdf-popover") && !$("#alb-pdf-popover").hidden) closeAlbumPdfPopover();
      else if (!$("#export-popover").hidden) closeExportPopover();
      else if ($("#remove-album-modal").classList.contains("open")) closeRemoveAlbumModal();
      else if ($("#report-verdict-modal").classList.contains("open")) closeReportVerdictModal();
      else if ($("#spec-modal").classList.contains("open")) closeSpectrogramLightbox();
      else if ($("#activity-modal").classList.contains("open")) closeScanActivityModal();
      else if ($("#add-root-modal").classList.contains("open")) closeAddRootModal();
      else if ($("#settings-modal").classList.contains("open")) closeSettings();
      else if (state.albumSelectMode) exitAlbumSelectMode();
      else if (state.trackSelectMode) exitTrackSelectMode();
      else if (isTrackTableView() && state.selectedTrackIds.size > 1) collapseTrackSelectionToActive();
      else if (state.selectedTrack) {
        closeInspector();
        if (isTrackTableView() && state.selectedTrackIds.size > 0) clearTrackSelection();
      } else if (state.view === "albums" && state.lastOpenedAlbumId != null) {
        clearLastOpenedAlbumHighlight();
      }
      return;
    }
    if (e.altKey && e.key === "ArrowLeft") {
      e.preventDefault();
      navGoBack();
      return;
    }
    if (e.altKey && e.key === "ArrowRight") {
      e.preventDefault();
      navGoForward();
      return;
    }
    if ($("#spec-modal").classList.contains("open")) {
      if (e.key === "ArrowLeft") {
        e.preventDefault();
        stepLightboxTrack(-1);
        return;
      }
      if (e.key === "ArrowRight") {
        e.preventDefault();
        stepLightboxTrack(1);
        return;
      }
    }
    if ((e.key === "ArrowDown" || e.key === "ArrowUp") && state.tracks.length && state.view !== "albums" && state.view !== "drop") {
      if (document.activeElement && document.activeElement.tagName === "INPUT") return;
      e.preventDefault();
      const curIdx = state.selectedTrack ? state.tracks.findIndex((r) => r.id === state.selectedTrack.id) : -1;
      const nextIdx = curIdx < 0
        ? 0
        : Math.max(0, Math.min(state.tracks.length - 1, curIdx + (e.key === "ArrowDown" ? 1 : -1)));
      const nextId = Number(state.tracks[nextIdx].id);
      if (!state.trackSelectMode && state.selectedTrackIds.size <= 1) {
        state.selectedTrackIds = new Set([nextId]);
        state.lastClickedTrackId = nextId;
        state.trackSelectionRev++;
        if (typeof repaintTrackTable === "function") repaintTrackTable();
        updateTrackSelectBar();
      }
      selectLibraryTrack(nextId);
    }
  });

  // Mouse Back / Forward side buttons (XButton1 = button 3, XButton2 = button 4)
  const handleMouseNav = (e) => {
    if (e.button === 3 || e.button === 4) {
      e.preventDefault();
      e.stopPropagation();
    }
  };
  window.addEventListener("mousedown", handleMouseNav, true);
  window.addEventListener("auxclick", handleMouseNav, true);
  window.addEventListener("mouseup", (e) => {
    if (e.button === 3) {
      e.preventDefault();
      e.stopPropagation();
      navGoBack();
    } else if (e.button === 4) {
      e.preventDefault();
      e.stopPropagation();
      navGoForward();
    }
  }, true);

  // Visual drag-over overlay (actual full paths arrive via window.__flacOnNativeDrop)
  document.addEventListener("dragenter", (e) => {
    e.preventDefault();
    dragDepth += 1;
    $("#drop-scrim").hidden = false;
  });
  document.addEventListener("dragover", (e) => { e.preventDefault(); });
  document.addEventListener("dragleave", () => {
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) $("#drop-scrim").hidden = true;
  });
  document.addEventListener("drop", (e) => {
    e.preventDefault();
    dragDepth = 0;
    $("#drop-scrim").hidden = true;
  });
}

/* ==========================================================================
   I18N STATIC SYNC, LIVE LANGUAGE SWITCH & INITIALIZATION
   ========================================================================== */
function applyStaticI18n(lang) {
  if (typeof document === "undefined") return;
  document.documentElement.lang = lang;
  document.title = t(lang, "app.title");

  $$("[data-i18n]").forEach((el) => {
    el.textContent = t(lang, el.dataset.i18n);
  });
  $$("[data-i18n-placeholder]").forEach((el) => {
    el.placeholder = t(lang, el.dataset.i18nPlaceholder);
  });
  $$("[data-i18n-title]").forEach((el) => {
    el.title = t(lang, el.dataset.i18nTitle);
  });
  $$("[data-i18n-aria]").forEach((el) => {
    el.setAttribute("aria-label", t(lang, el.dataset.i18nAria));
  });
}

function refreshOpenModalsForLanguage() {
  if ($("#settings-modal")?.classList.contains("open")) renderSettingsModal();
  if ($("#add-root-modal")?.classList.contains("open")) renderAddRootModal();
  if ($("#activity-modal")?.classList.contains("open")) renderScanActivityModal();
  if ($("#spec-modal")?.classList.contains("open")) {
    if (state.selectedTrack) updateLightboxHeaderMeta(state.selectedTrack);
    drawLightboxSpectrogram();
    const lbLoad = $("#lb-spec-loading");
    if (lbLoad && !lbLoad.hidden) lbLoad.textContent = t(state.lang, "insp.renderingSpec");
  }
  if ($("#remove-album-modal")?.classList.contains("open")) refreshRemoveAlbumModalI18n();
  if ($("#report-verdict-modal")?.classList.contains("open")) refreshReportVerdictModalI18n();
  if ($("#cmd-modal")?.classList.contains("open")) renderCmd($("#cmd-input")?.value || "");
}

function applyLanguage(lang, { persist = true, render = true } = {}) {
  const next = normalizeLang(lang);
  state.lang = next;
  state.settings.language = next;
  applyStaticI18n(next);
  const langSel = $("#sel-settings-language");
  if (langSel) langSel.value = next;

  if (persist) {
    persistLang(next);
    if (api() && typeof api().save_preferences === "function") {
      api().save_preferences({ language: next });
    }
  }

  if (!render) return next;

  renderSidebarChrome();
  updateAlbumsViewToggleUI();
  updateAlbumSelectBar();
  updateTrackSelectBar();
  updateInspectorPdfButton();
  updateViewHeaderFromState();

  if (state.view === "drop") {
    renderQuickDrop({ preserveScroll: true });
  } else if (isEmptyWelcomeState()) {
    renderWelcomeEmptyState();
  } else if (state.view === "albums") {
    renderAlbumsView({ preserveScroll: true });
  } else if (state.view === "album_detail" && state.activeAlbum) {
    renderAlbumDetail({ preserveScroll: true });
  } else if (isTrackTableView()) {
    renderVirtualizedTrackTable(state.tracks, true, "", { preserveScroll: true });
  }

  if (state.selectedTrack) {
    renderInspector(state.selectedTrack);
  }
  refreshOpenModalsForLanguage();
  return next;
}

async function initApp() {
  bindStaticEvents();
  bindGlobalTooltips();

  let hasBootSettingsLang = false;
  if (api()) {
    const boot = await api().bootstrap();
    if (boot && boot.ok) {
      state.appVersion = boot.app_version || state.appVersion;
      state.engineVersion = boot.engine_version || state.engineVersion;
      state.portable = Boolean(boot.portable);
      state.cpuCount = Number(boot.cpu_count || 8);
      state.settings = { ...state.settings, ...(boot.settings || {}) };
      hasBootSettingsLang = Boolean(boot.settings && typeof boot.settings.language === "string" && boot.settings.language.trim() !== "");
      state.counts = boot.counts || state.counts;
      state.roots = boot.roots || [];
      state.outdated = boot.outdated || state.outdated;
      state.libraryStatus = boot.library_status || state.libraryStatus;
      state.recentQuickDrops = boot.recent_quick_drops || [];
      state.updateInfo = boot.update_info || null;

      state.dropWorkers = Number(state.settings.workers || 0);
      state.dropPdf = Boolean(state.settings.quick_drop_pdf);
      state.dropPdfDest = state.settings.pdf_dest_mode || "album";
      state.dropCustomPdfDir = state.settings.custom_pdf_dir || "";
      state.albumsView = state.settings.albums_view === "list" ? "list" : "grid";
      state.albumsSort = state.settings.albums_sort || "artist";
      state.albumsSortDesc = Boolean(state.settings.albums_sort_desc);

      const startupPref = state.settings.startup_view || "auto";
      if (startupPref === "drop") {
        state.view = "drop";
      } else if (startupPref === "albums") {
        state.view = "albums";
      } else {
        state.view = Number(state.counts.albums || 0) === 0 ? "drop" : "albums";
      }

      applyThemeUI(boot.theme || "dark");
      const initialLang = detectInitialLang({
        settingsLanguage: hasBootSettingsLang ? state.settings.language : undefined,
      });
      applyLanguage(initialLang, { persist: false, render: false });

      if (boot.initial_path) {
        await launchQuickDrop(boot.initial_path);
        return;
      }
    }
  }

  if (!hasBootSettingsLang) {
    applyLanguage(detectInitialLang(), { persist: false, render: false });
  }

  // Optional deep-link query params for deterministic inspection/audits
  const qp = new URLSearchParams(window.location.search);
  if (qp.get("theme") === "light") applyThemeUI("light");
  if (qp.get("albums_view") === "list") state.albumsView = "list";
  else if (qp.get("albums_view") === "grid") state.albumsView = "grid";
  if (qp.get("albums_sort")) state.albumsSort = qp.get("albums_sort");
  if (qp.get("pdf") === "1") state.dropPdf = true;
  if (qp.get("pdf_dest") === "custom") {
    state.dropPdf = true;
    state.dropPdfDest = "custom";
    if (!state.dropCustomPdfDir) state.dropCustomPdfDir = "D:\\Reports\\FLAC_Verifier";
  }
  if (qp.get("album")) {
    state.view = "album_detail";
    state.albumId = Number(qp.get("album"));
  } else if (qp.get("view")) {
    state.view = qp.get("view");
  }

  await refreshCurrentView();
  if (qp.get("track")) {
    await selectLibraryTrack(Number(qp.get("track")));
  }
  if (qp.get("modal") === "add_root") {
    const samplePath = qp.get("folder") || "Z:\\Rips_FLAC_Verifier";
    openAddRootModal(samplePath);
    if (qp.get("modal_pdf") === "1") {
      state.addRootDraft.pdf = true;
      state.addRootDraft.pdf_dest_mode = "custom";
      state.addRootDraft.custom_pdf_dir = "D:\\Reports\\FLAC_Verifier";
      state.addRootDraft.workers = 4;
      renderAddRootModal();
    }
  } else if (qp.get("modal") === "lightbox") {
    setTimeout(() => openSpectrogramLightbox(state.selectedTrack), 900);
  } else if (qp.get("modal") === "activity") {
    state.libraryStatus = {
      state: "scanning",
      paused: false,
      queued_albums: 4,
      total_albums: 10,
      done_albums: 1,
      current_album: "Midnight Sessions Disc 1",
      current_album_path: "Z:\\FLAC_Library\\Midnight Sessions Disc 1",
      current_track_file: "07 - Autumn Nocturne.flac",
      current_track_index: 7,
      current_track_total: 20,
      active_workers: 4,
      up_next: [
        { title: "Midnight Sessions Disc 2", folder_path: "Z:\\FLAC_Library\\Midnight Sessions Disc 2", track_count: 18 },
        { title: "Steven Wilson - Grace for Drowning (24-96)", folder_path: "Z:\\FLAC_Library\\Grace for Drowning", track_count: 12 },
        { title: "Pink Floyd - Wish You Were Here", folder_path: "Z:\\FLAC_Library\\Wish You Were Here", track_count: 5 },
        { title: "Miles Davis - Kind of Blue", folder_path: "Z:\\FLAC_Library\\Kind of Blue", track_count: 6 },
      ],
    };
    renderIndexerFooter();
    openScanActivityModal();
  }
}

if (typeof window !== "undefined" && typeof document !== "undefined") {
  if (window.pywebview && window.pywebview.api) {
    initApp();
  } else {
    window.addEventListener("pywebviewready", initApp, { once: true });
  }
}

export {
  state,
  initApp,
  applyLanguage,
  bindStaticEvents,
  renderSidebarChrome,
  renderSettingsModal,
  renderInspector,
  renderVirtualizedTrackTable,
  renderAlbumsGrid,
  renderAlbumsList,
  renderAlbumDetail,
  renderQuickDrop,
  renderWelcomeEmptyState,
  openSettings,
  openAddRootModal,
  openScanActivityModal,
  openRemoveAlbumsModal,
  openReportVerdictModal,
  openSpectrogramLightbox,
  openCmd,
  enterAlbumSelectMode,
  enterTrackSelectMode,
  exitTrackSelectMode,
  refreshCurrentView,
  onBackendEvent,
  pruneMissingAlbums,
  formatAlbumIssuePct,
  getAlbumIssueSummary,
  openAlbumById,
  navGoBack,
  clearLastOpenedAlbumHighlight,
  setAlbumsSort,
  navigateView,
  getTrackContainerLabel,
};
