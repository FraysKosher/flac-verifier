/* Thin Tauri v2 <-> ui_v3 bridge.
 *
 * Maps `window.pywebview.api.*` calls onto Tauri `invoke(...)`, unpacks raw
 * binary spectrogram responses with zero base64 overhead, forwards backend
 * scan events to `window.__flacOnEvent`, and binds native Tauri v2 drag-and-drop
 * (`tauri://drag-drop`) so full filesystem paths flow into Quick Drop and Library.
 */
(function () {
  const tauri = window.__TAURI__;
  if (!tauri || !tauri.core || typeof tauri.core.invoke !== "function") {
    return;
  }

  const invoke = tauri.core.invoke;
  const listen = tauri.event && typeof tauri.event.listen === "function"
    ? tauri.event.listen
    : null;
  const decoder = new TextDecoder("utf-8");

  // Custom URI scheme URL for 320x320 cached covers (zero base64; backend
  // resolves both legacy `.webp` and Rust `.jpg` cache entries by hash stem).
  const isWindows = /Windows/i.test(navigator.userAgent || "");
  window.__fvCoverUrl = function (coverHash) {
    const clean = String(coverHash || "").toLowerCase();
    return isWindows
      ? `http://fvcover.localhost/${clean}.webp`
      : `fvcover://localhost/${clean}.webp`;
  };

  function unpackBinarySpectrogram(buf) {
    const u8 = buf instanceof Uint8Array
      ? buf
      : (buf instanceof ArrayBuffer ? new Uint8Array(buf) : new Uint8Array(buf || 0));
    if (u8.byteLength < 4) {
      return { ok: false, error: "Invalid binary spectrogram response" };
    }
    const view = new DataView(u8.buffer, u8.byteOffset, u8.byteLength);
    const metaLen = view.getUint32(0, true);
    if (4 + metaLen > u8.byteLength) {
      return { ok: false, error: "Truncated binary spectrogram header" };
    }
    const metaText = decoder.decode(u8.subarray(4, 4 + metaLen));
    const payload = JSON.parse(metaText);
    const gridLen = u8.byteLength - (4 + metaLen);
    if (payload && payload.ok && gridLen > 0) {
      payload._decodedGrid = u8.subarray(4 + metaLen);
    }
    return payload;
  }

  const api = {
    bootstrap: () => invoke("fv_bootstrap"),
    set_theme: (mode) => invoke("fv_set_theme", { mode: String(mode || "dark") }),
    save_preferences: (prefs) => invoke("fv_save_preferences", { prefs: prefs || {} }),
    search_library: (query = "", limit = 10) =>
      invoke("fv_search_library", { query: String(query || ""), limit: Number(limit || 10) }),
    get_overview: () => invoke("fv_get_overview"),

    get_albums: (rootId = null, verdictPill = "all", search = "", sortBy = null, sortDesc = null) =>
      invoke("fv_get_albums", {
        rootId: rootId == null ? null : Number(rootId),
        verdictPill: String(verdictPill || "all"),
        search: String(search || ""),
        sortBy: sortBy == null ? null : String(sortBy),
        sortDesc: sortDesc == null ? null : Boolean(sortDesc),
      }),

    get_album_detail: (albumId, verdictPill = "all", search = "", sortBy = "num", sortDesc = false) =>
      invoke("fv_get_album_detail", {
        albumId: Number(albumId),
        verdictPill: String(verdictPill || "all"),
        search: String(search || ""),
        sortBy: String(sortBy || "num"),
        sortDesc: Boolean(sortDesc),
      }),

    get_tracks: (
      view = "all",
      rootId = null,
      verdictPill = "all",
      search = "",
      sortBy = "score",
      sortDesc = false,
      limit = null,
      offset = 0
    ) =>
      invoke("fv_get_tracks", {
        view: String(view || "all"),
        rootId: rootId == null ? null : Number(rootId),
        verdictPill: String(verdictPill || "all"),
        search: String(search || ""),
        sortBy: String(sortBy || "score"),
        sortDesc: Boolean(sortDesc),
        limit: limit == null ? null : Number(limit),
        offset: Number(offset || 0),
      }),

    get_track_detail: (trackId) => invoke("fv_get_track_detail", { trackId: Number(trackId) }),

    get_spectrogram: async (filePath = "", trackId = null, rawResult = null, requestId = null) => {
      const rawBuf = await invoke("fv_get_spectrogram_binary", {
        filePath: String(filePath || ""),
        trackId: trackId == null ? null : Number(trackId),
        rawResult: rawResult || null,
        requestId: requestId == null ? null : Number(requestId),
      });
      return unpackBinarySpectrogram(rawBuf);
    },

    prefetch_spectrogram: (filePath = "", trackId = null) =>
      invoke("fv_prefetch_spectrogram", {
        filePath: String(filePath || ""),
        trackId: trackId == null ? null : Number(trackId),
      }),

    set_track_reviewed: (trackId, reviewed, note = "") =>
      invoke("fv_set_track_reviewed", {
        trackId: Number(trackId),
        reviewed: Boolean(reviewed),
        note: String(note || ""),
      }),

    set_tracks_reviewed: (trackIds, reviewed, note = null) =>
      invoke("fv_set_tracks_reviewed", {
        trackIds: (Array.isArray(trackIds) ? trackIds : []).map((x) => Number(x)),
        reviewed: Boolean(reviewed),
        note: note == null ? null : String(note),
      }),

    pick_folder: (directory = "") => invoke("fv_pick_folder", { directory: String(directory || "") }),
    pick_flac_file: (directory = "") => invoke("fv_pick_flac_file", { directory: String(directory || "") }),

    add_library_folder: (folderPath = null, options = null) =>
      invoke("fv_add_library_folder", {
        folderPath: folderPath ? String(folderPath) : null,
        options: options || null,
      }),

    remove_library_folder: (rootId, deleteAlbums = true) =>
      invoke("fv_remove_library_folder", {
        rootId: Number(rootId),
        deleteAlbums: Boolean(deleteAlbums),
      }),

    remove_album: (albumId, deletePdf = false) => invoke("fv_remove_album", {
      albumId: Number(albumId),
      deletePdf: Boolean(deletePdf),
    }),
    remove_albums: (albumIds, deletePdf = false) => invoke("fv_remove_albums", {
      albumIds: (Array.isArray(albumIds) ? albumIds : []).map((x) => Number(x)),
      deletePdf: Boolean(deletePdf),
    }),
    prune_missing_albums: (rootId = null) => invoke("fv_prune_missing_albums", {
      rootId: rootId == null ? null : Number(rootId),
    }),

    rescan_library: (rootId = null, force = false) =>
      invoke("fv_rescan_library", {
        rootId: rootId == null ? null : Number(rootId),
        force: Boolean(force),
      }),

    rescan_outdated: (flaggedOnly = false) =>
      invoke("fv_rescan_outdated", { flaggedOnly: Boolean(flaggedOnly) }),

    reverify_album: (albumId) => invoke("fv_reverify_album", { albumId: Number(albumId) }),
    reverify_albums: (albumIds) => invoke("fv_reverify_albums", {
      albumIds: (Array.isArray(albumIds) ? albumIds : []).map((x) => Number(x)),
    }),
    pause_library_scan: () => invoke("fv_pause_library_scan"),
    resume_library_scan: () => invoke("fv_resume_library_scan"),
    cancel_library_scan: () => invoke("fv_cancel_library_scan"),

    start_quick_drop: (
      targetPath,
      pdf = false,
      pdfDestMode = "album",
      customPdfDir = "",
      workers = 0,
      noCache = false
    ) =>
      invoke("fv_start_quick_drop", {
        targetPath: String(targetPath || ""),
        pdf: Boolean(pdf),
        pdfDestMode: String(pdfDestMode || "album"),
        customPdfDir: String(customPdfDir || ""),
        workers: Number(workers || 0),
        noCache: Boolean(noCache),
      }),

    cancel_quick_drop: () => invoke("fv_cancel_quick_drop"),
    promote_quick_drop: () => invoke("fv_promote_quick_drop"),
    remove_recent_quick_drop: (dropId) =>
      invoke("fv_remove_recent_quick_drop", { dropId: Number(dropId) }),
    clear_recent_quick_drops: () => invoke("fv_clear_recent_quick_drops"),

    generate_quick_drop_pdf: (pdfDestMode = "album", customPdfDir = "") =>
      invoke("fv_generate_quick_drop_pdf", {
        pdfDestMode: String(pdfDestMode || "album"),
        customPdfDir: String(customPdfDir || ""),
      }),

    generate_album_pdf: (albumId, pdfDestMode = "album", customPdfDir = "") =>
      invoke("fv_generate_album_pdf", {
        albumId: Number(albumId),
        pdfDestMode: String(pdfDestMode || "album"),
        customPdfDir: String(customPdfDir || ""),
      }),

    export_tracks: (
      fmt = "csv",
      view = "all",
      albumId = null,
      rootId = null,
      verdictPill = "all",
      search = "",
      destPath = null
    ) =>
      invoke("fv_export_tracks", {
        fmt: String(fmt || "csv"),
        view: String(view || "all"),
        albumId: albumId == null ? null : Number(albumId),
        rootId: rootId == null ? null : Number(rootId),
        verdictPill: String(verdictPill || "all"),
        search: String(search || ""),
        destPath: destPath ? String(destPath) : null,
      }),

    reveal_in_explorer: (path) => invoke("fv_reveal_in_explorer", { path: String(path || "") }),
    open_external_path: (path) => invoke("fv_open_external_path", { path: String(path || "") }),
    open_external_url: (url) => invoke("fv_open_external_url", { url: String(url || "") }),
    build_diagnostic_report: (opts = {}) =>
      invoke("fv_build_diagnostic_report", {
        scope: opts.scope ? String(opts.scope) : "track",
        trackId: opts.trackId == null ? null : Number(opts.trackId),
        albumId: opts.albumId == null ? null : Number(opts.albumId),
        rawTrack: opts.rawTrack || null,
        rawAlbumTracks: Array.isArray(opts.rawAlbumTracks) ? opts.rawAlbumTracks : null,
        albumTitle: opts.albumTitle ? String(opts.albumTitle) : null,
      }),
    save_diagnostic_json: (opts = {}) =>
      invoke("fv_save_diagnostic_json", {
        scope: opts.scope ? String(opts.scope) : "track",
        trackId: opts.trackId == null ? null : Number(opts.trackId),
        albumId: opts.albumId == null ? null : Number(opts.albumId),
        rawTrack: opts.rawTrack || null,
        rawAlbumTracks: Array.isArray(opts.rawAlbumTracks) ? opts.rawAlbumTracks : null,
        albumTitle: opts.albumTitle ? String(opts.albumTitle) : null,
      }),
    open_verdict_issue_url: (url) =>
      invoke("fv_open_verdict_issue_url", { url: String(url || "") }),
    set_offline_mode: (enabled) => invoke("fv_set_offline_mode", { enabled: Boolean(enabled) }),
    check_updates: (force = false) => invoke("fv_check_updates", { force: Boolean(force) }),
    install_update: () => invoke("fv_install_update"),
  };

  window.pywebview = { api };

  if (listen) {
    let pendingTrackProgress = null;
    let progressRafId = null;
    const flushTrackProgress = () => {
      progressRafId = null;
      const payload = pendingTrackProgress;
      pendingTrackProgress = null;
      if (payload && typeof window.__flacOnEvent === "function") {
        window.__flacOnEvent(payload);
      }
    };

    listen("flac-event", (event) => {
      if (typeof window.__flacOnEvent !== "function") return;
      const payload = event ? event.payload : null;
      if (
        payload &&
        payload.lane === "library" &&
        payload.event === "track_progress"
      ) {
        pendingTrackProgress = payload;
        if (progressRafId == null) {
          progressRafId = requestAnimationFrame(flushTrackProgress);
        }
        return;
      }
      if (payload && payload.lane === "library" && pendingTrackProgress) {
        if (progressRafId != null) {
          cancelAnimationFrame(progressRafId);
          progressRafId = null;
        }
        pendingTrackProgress = null;
      }
      window.__flacOnEvent(payload);
    });

    const setDropScrim = (visible) => {
      const el = document.getElementById("drop-scrim");
      if (el) el.hidden = !visible;
    };

    listen("tauri://drag-enter", () => setDropScrim(true));
    listen("tauri://drag-leave", () => setDropScrim(false));
    listen("tauri://drag-drop", async (event) => {
      setDropScrim(false);
      const rawPaths = (event && event.payload && Array.isArray(event.payload.paths))
        ? event.payload.paths
        : [];
      if (!rawPaths.length) return;
      try {
        const normalized = await invoke("fv_normalize_paths", { rawPaths });
        if (Array.isArray(normalized) && normalized.length && typeof window.__flacOnNativeDrop === "function") {
          window.__flacOnNativeDrop(normalized);
        }
      } catch (_) {}
    });
  }
})();
