// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Client-side EN / ES i18n dictionary and deterministic presentation translators
// for Desktop ui_v3. Zero DSP, scoring, or threshold logic.

export const SUPPORTED_LANGS = ["en", "es"];
export const DEFAULT_LANG = "en";
export const LANG_STORAGE_KEY = "fv_lang";

const EN = {
  "app.title": "FLAC Verifier",

  "nav.library": "Library",
  "nav.addLibraryFolder": "Add Library Folder...",
  "nav.addLibraryFolderTitle": "Add a root music folder to scan all albums recursively",
  "nav.albums": "Albums",
  "nav.allTracks": "All Tracks",
  "nav.needsReview": "Needs Review",
  "nav.quickDrop": "Quick Drop",
  "nav.forensicViews": "Forensic Views",
  "nav.lossyTranscodes": "Lossy Transcodes",
  "nav.hiresUpscaled": "Hi-Res Upscaled",
  "nav.fake24bit": "Fake 24-bit",
  "nav.aiNeural": "AI / Neural",
  "nav.corruptMd5": "Corrupt / Decode Errors",
  "nav.nonstandardWrapper": "ID3 Wrapper (FLAC)",
  "nav.reviewedIgnored": "Reviewed / Ignored",
  "nav.libraryFolders": "Library Folders",
  "nav.addRootBtnTitle": "Add root music folder to library",
  "nav.noFolders": "No folders connected yet",
  "nav.removeFolderTitle": "Remove folder from library",
  "nav.folderAlbumOne": "{n} album",
  "nav.folderAlbumMany": "{n} albums",
  "nav.folderOffline": "Offline",

  "footer.scanActivityTitle": "Click to inspect live scan activity & queue",
  "footer.scanningLibrary": "Scanning library...",
  "footer.scanPaused": "Scan paused",
  "footer.scanStopped": "Scan stopped",
  "footer.libraryUpToDate": "Library up to date",
  "footer.readyToIndex": "Ready to index",
  "footer.ready": "Ready",
  "footer.noActiveScan": "No active scan",
  "footer.rescan": "Rescan",
  "footer.resume": "Resume",
  "footer.pause": "Pause",
  "footer.pausing": "Pausing",
  "footer.stop": "Stop",
  "footer.stopTitle": "Cancel active scan",
  "footer.trackLine": "Track {cur}/{total}",
  "footer.pausingDetail": "Pausing · {part}",
  "footer.pausedTracks": "Paused · {done}/{total} trk",
  "footer.pausedAlbums": "Paused · {done}/{total} albums",
  "footer.tracksAbbr": "{done}/{total} trk",
  "footer.albumsAbbr": "Alb {cur}/{total}",
  "footer.activeDetailTitle": "Album {cur} of {total} · {workers} active {workerWord}",
  "footer.workerOne": "worker",
  "footer.workerMany": "workers",
  "footer.idleSummary": "{albums} · {tracks} tracks",
  "footer.dbPortable": "Portable · SQLite",
  "footer.dbLibrary": "library.db · SQLite",
  "footer.engine": "Engine {ver}",
  "footer.updateAvailable": "Update available",
  "footer.updateVersionAvailable": "Update {ver} available",

  "topbar.backTitle": "Back to Albums",
  "topbar.searchPlaceholder": "Search library...",
  "topbar.export": "Export",
  "topbar.exportTitle": "Export library audit results to CSV or JSON",
  "topbar.exportHead": "Export current audit view",
  "topbar.exportCsvTitle": "CSV spreadsheet (.csv)",
  "topbar.exportCsvSub": "Verdicts, scores, MD5 & forensic telemetry",
  "topbar.exportJsonTitle": "JSON report (.json)",
  "topbar.exportJsonSub": "Structured verdicts, scores, MD5 & full telemetry",
  "topbar.settingsTitle": "Settings & Updates",
  "topbar.themeTitle": "Switch Dark / Light theme",

  "banner.engineUpdated": "Engine updated to <strong>{ver}</strong> · <strong>{count}</strong> {albumWord} analyzed with {prev}",
  "banner.previousVersion": "previous version",
  "banner.reverifyFlagged": "Re-verify flagged",
  "banner.reverifyAll": "Re-verify all",
  "banner.dismissTitle": "Dismiss for this session",

  "subbar.all": "All",
  "subbar.genuine": "Genuine",
  "subbar.suspicious": "Suspicious",
  "subbar.upscaleFake": "Upscale / Fake",
  "subbar.albumsViewAria": "Albums view mode",
  "subbar.grid": "Grid",
  "subbar.gridTitle": "Grid view",
  "subbar.list": "List",
  "subbar.listTitle": "Compact list view",
  "subbar.sortTitle": "Sort albums",
  "subbar.sortArtist": "Artist (A-Z)",
  "subbar.sortTitleOpt": "Album title",
  "subbar.sortFlagged": "Flagged first",
  "subbar.sortIssuePct": "Issue %",
  "subbar.sortYear": "Year",
  "subbar.sortFormat": "Format",
  "subbar.sortRecent": "Recently scanned",
  "subbar.sortDirTitle": "Toggle sort direction",
  "subbar.sortDirDesc": "Descending (click to flip)",
  "subbar.sortDirAsc": "Ascending (click to flip)",
  "subbar.statGenuine": "Genuine",
  "subbar.statFlagged": "Flagged",
  "subbar.statEngine": "Engine",
  "subbar.pruneMissing": "Prune missing albums ({n})",
  "subbar.pruneMissingTitle": "Remove missing album entries from the library index (audio files on disk are never deleted)",

  "select.count": "{n} selected",
  "select.all": "Select all",
  "select.clear": "Clear",
  "select.reverifySelected": "Re-verify selected",
  "select.removeFromLibrary": "Remove from library...",
  "select.done": "Done",
  "select.markReviewed": "Mark reviewed",
  "select.restoreFlag": "Restore flag",

  "view.albums": "Albums",
  "view.tracks": "All Tracks",
  "view.tracksFallback": "Tracks",
  "view.needs_review": "Needs Review",
  "view.drop": "Quick Drop",
  "view.welcome": "Welcome",
  "view.lossy": "Lossy Transcodes",
  "view.hires_upscaled": "Hi-Res Upscaled",
  "view.fake_24bit": "Fake 24-bit Containers",
  "view.ai_neural": "AI / Neural Attacks",
  "view.corrupt_md5": "Corrupt / Decode Errors",
  "view.nonstandard_wrapper": "ID3 Wrapper (FLAC)",
  "view.reviewed": "Reviewed / Ignored",
  "view.metaDrop": "One-off forensic audit",
  "view.metaDropAuditing": "Auditing...",
  "view.metaIndexed": "{n} indexed",
  "view.metaTrackOne": "{n} track",
  "view.metaTrackMany": "{n} tracks",

  "welcome.title": "Verify your lossless library",
  "welcome.sub": "Connect a root music folder to discover and audit every album recursively in the background, or run a one-off check with Quick Drop.",
  "welcome.addBtn": "Add Music Library Folder...",
  "welcome.dropBtn": "Open Quick Drop",
  "welcome.hint": "Tip: drag and drop any lossless audio file (.flac, .wav, .aiff, .m4a, .wv) or album folder onto this window at any time.",

  "albums.empty": "No albums match the current filter.",
  "albums.actionsTitle": "Album actions",
  "albums.unknownArtist": "Unknown Artist",
  "albums.untitled": "Untitled album",
  "albums.untitledShort": "Untitled",
  "albums.badgeFlagged": "{n} Flagged",
  "albums.badgeCheck": "{n} Check",
  "albums.badgeSuspicious": "{n} Suspicious",
  "albums.badgeIndeterminate": "{n} Indeterminate",
  "albums.badgeReviewed": "{n} Reviewed",
  "albums.badgeGenuine": "Genuine",
  "albums.badgeVerified": "Album Verified",
  "albums.badgeMissing": "Missing",
  "albums.badgeMissingTitle": "Album folder was not found during the last online rescan (kept in index until pruned or restored)",
  "albums.footTracks": "{n} trk",
  "albums.colAlbumArtist": "Album / Artist",
  "albums.colFormat": "Format",
  "albums.colYear": "Year",
  "albums.colTracks": "Tracks",
  "albums.colVerdict": "Verdict",
  "albums.colIssuePct": "Issue %",
  "albums.issueSummaryTitle": "{issues} of {tracks} tracks with issues ({pct})",

  "albumDetail.openPdf": "Open PDF",
  "albumDetail.openPdfTitle": "Open existing PDF report",
  "albumDetail.morePdfTitle": "More PDF options",
  "albumDetail.revealPdf": "Reveal PDF in File Explorer",
  "albumDetail.regenPdf": "Regenerate PDF",
  "albumDetail.savePdfTo": "Save PDF to folder...",
  "albumDetail.genPdf": "Generate PDF Report",
  "albumDetail.saveDiag": "Save Album Diagnostic JSON",
  "albumDetail.saveDiagTitle": "Save sanitized forensic diagnostic JSON for this album",
  "albumDetail.reportIssue": "Report Album Issue...",
  "albumDetail.reportIssueTitle": "Open guided GitHub Verdict Issue reporting modal",
  "albumDetail.reverify": "Re-verify album",
  "albumDetail.remove": "Remove from library",

  "tracks.colTitleAlbum": "Track / Album",
  "tracks.colTitle": "Track",
  "tracks.colVerdict": "Verdict",
  "tracks.colScore": "Score",
  "tracks.colFormat": "Format",
  "tracks.colCeiling": "Ceiling",
  "tracks.colEvidence": "Evidence",
  "tracks.colMd5": "MD5",
  "tracks.empty": "No tracks match the current filter.",
  "tracks.disc": "Disc {n}",

  "ctx.openAlbum": "Open album",
  "ctx.reverifyAlbum": "Re-verify album",
  "ctx.genPdf": "Generate PDF Report",
  "ctx.selectMultipleAlbums": "Select multiple albums",
  "ctx.removeFromLibrary": "Remove from library...",
  "ctx.inspectTrack": "Inspect track",
  "ctx.markReviewed": "Mark reviewed",
  "ctx.restoreFlag": "Restore flag",
  "ctx.selectMultipleTracks": "Select multiple tracks",
  "ctx.revealExplorer": "Reveal in File Explorer",
  "ctx.markNReviewed": "Mark {n} tracks reviewed",
  "ctx.restoreNFlag": "Restore {n} tracks flag",
  "ctx.selectAllN": "Select all ({n})",
  "ctx.clearSelection": "Clear selection",

  "drop.heading": "Quick Forensic Drop",
  "drop.subheading": "Run a one-off audit on a single lossless audio file, album, or multi-album folder without indexing your persistent library.",
  "drop.zoneTitle": "Drop an audio file (.flac, .wav, .aiff, .m4a, .wv), album, or multi-album folder here",
  "drop.zoneSub": "One-off audit only · does not index your library · leaves source files untouched",
  "drop.selectFolder": "Select folder...",
  "drop.selectFlac": "Select audio file...",
  "drop.genPdf": "Generate PDF report",
  "drop.ignoreCache": "Ignore cache",
  "drop.workers": "Workers",
  "drop.workerAuto": "Auto ({n})",
  "drop.pdfDest": "PDF destination",
  "drop.pdfAlbum": "Save in each album folder",
  "drop.pdfCustom": "Save in custom folder...",
  "drop.pdfHint": "(<Album> - FLAC Verifier.pdf)",
  "drop.pdfPlaceholder": "Choose destination folder...",
  "drop.browse": "Browse...",
  "drop.auditing": "Auditing",
  "drop.auditComplete": "Audit Complete",
  "drop.cancel": "Cancel",
  "drop.generatingPdf": "Generating PDF...",
  "drop.genPdfShort": "Generate PDF",
  "drop.addToLibrary": "Add to Library",
  "drop.libCardTitle": "Want to index a full collection?",
  "drop.libCardSub": "Optionally connect a root music folder to browse albums offline and track flagged files - Quick Drop never indexes your library automatically.",
  "drop.recentTitle": "Recently Checked",
  "drop.recentHint": "Click to re-audit",
  "drop.clearAll": "Clear all",
  "drop.clearAllTitle": "Clear recently checked history (does not delete files or library albums)",
  "drop.recentMeta": "{tracks} · {flagged} flagged · Engine {ver}",
  "drop.reauditTitle": "Click to re-audit {label}",
  "drop.removeRecentTitle": "Remove from recently checked list",
  "drop.removeRecentAria": "Remove {label} from recently checked list",
  "drop.scrimTitle": "Drop to run Quick Forensic Audit",
  "drop.scrimSub": "One-off audit only - does not index your full library · supports .flac, .wav, .aiff, .m4a, .wv files, albums, or folders",

  "insp.header": "Forensic Inspector",
  "insp.closeTitle": "Close inspector (Esc)",
  "insp.copyDiag": "Copy Diagnostic JSON",
  "insp.copyDiagTitle": "Copy sanitized forensic diagnostic JSON to clipboard",
  "insp.reportIssue": "Report Verdict Issue...",
  "insp.reportIssueTitle": "Open guided GitHub Verdict Issue reporting modal",
  "insp.pdf": "PDF",
  "insp.pdfTitle": "Generate PDF report",
  "insp.openPdf": "Open PDF",
  "insp.openPdfTitle": "Open existing PDF report",
  "insp.revealTitle": "Reveal in File Explorer",
  "insp.originAnalysis": "Origin Analysis",
  "insp.depth": "Depth",
  "insp.rate": "Rate",
  "insp.dr": "DR (peak/RMS)",
  "insp.streamIntegrity": "Stream Integrity (MD5)",
  "insp.bitUnit": "{n}-bit",
  "insp.spectrogramTitle": "Interactive Spectrogram",
  "insp.zoomFull": "Full",
  "insp.zoomUpper": "Upper",
  "insp.markers": "Markers",
  "insp.markersTitle": "Show/hide forensic markers and CD Nyquist reference",
  "insp.noMarkersTitle": "No forensic markers on this track",
  "insp.expandSpecTitle": "Expand spectrogram",
  "insp.clickExpandTitle": "Click to expand spectrogram",
  "insp.renderingSpec": "Rendering spectrogram...",
  "insp.loadingSpec": "Loading spectrogram...",
  "insp.specUnavailableOffline": "Spectrogram unavailable offline",
  "insp.specUnavailable": "Spectrogram unavailable",
  "insp.specLoadFailed": "Could not load spectrogram (audio file inaccessible)",
  "insp.specLoadError": "Could not load spectrogram",
  "insp.audioOffline": "Audio file offline or inaccessible",
  "insp.hoverPrompt": "Hover to inspect Hz / dBFS",
  "insp.hoverPromptOffline": "Hover to inspect Hz / dBFS (offline cache)",
  "insp.evidence": "Forensic Evidence",
  "insp.evidenceHelp": "Combines STREAMINFO MD5 integrity, bit-depth analysis, spectral modeling, and codec lattices (not just a simple kHz cutoff). Authentic masters can still include individual tracks with studio filters or band-limited stems.",
  "insp.truncatedNote": "This file ended before reaching the total samples declared in STREAMINFO. Players and tools such as Spek or FFmpeg often still open truncated FLAC files by tolerating early EOF. Verify stream integrity with 'flac -t' or foobar2000's Verify Integrity.",
  "insp.emptyIndeterminate": "Indeterminate: insufficient analyzable audio to issue a verdict.",
  "insp.emptyWarnBad": "No detailed evidence recorded.",
  "insp.emptyClean": "No forensic defects detected.",
  "insp.telemetry": "Telemetry",
  "insp.spectralCeiling": "Spectral ceiling",
  "insp.primaryFinding": "Primary finding",
  "insp.accurateRip": "AccurateRip CRC",
  "insp.albumCoherence": "Album coherence",
  "insp.engineCache": "Engine cache",
  "insp.engineCacheVal": "v{ver} · SQLite",

  "lightbox.title": "Spectrogram",
  "lightbox.prevTitle": "Previous track (Left arrow)",
  "lightbox.prevAria": "Previous track",
  "lightbox.nextTitle": "Next track (Right arrow)",
  "lightbox.nextAria": "Next track",
  "lightbox.closeTitle": "Close (Esc)",

  "cmd.placeholder": "Jump to album, track, filter, or command...",
  "cmd.kindAction": "Action",
  "cmd.kindView": "View",
  "cmd.kindAlbum": "Album",
  "cmd.kindTrack": "Track",
  "cmd.addFolder": "Add Music Library Folder...",
  "cmd.library": "Library",
  "cmd.toggleTheme": "Toggle Dark / Light Theme",
  "cmd.appearance": "Appearance",
  "cmd.settings": "Settings & Updates",
  "cmd.offline": "Offline",
  "cmd.openAlbums": "Open Albums",
  "cmd.openNeedsReview": "Open Needs Review Inbox",
  "cmd.openQuickDrop": "Open Quick Drop",
  "cmd.runScan": "Run Incremental Library Scan",
  "cmd.metaFlagged": "{n} flagged",

  "addRoot.title": "Add Library Folder",
  "addRoot.selectedLabel": "Selected root folder",
  "addRoot.noneSelected": "No folder selected",
  "addRoot.change": "Change...",
  "addRoot.workersLabel": "Parallel workers",
  "addRoot.workersSub": "Use 2-4 workers for laptops or SMB/network drives to avoid saturating Wi-Fi.",
  "addRoot.genPdfLabel": "Generate PDF report",
  "addRoot.genPdfSub": "Creates a per-album forensic PDF report while indexing.",
  "addRoot.ignoreCacheLabel": "Ignore cache",
  "addRoot.ignoreCacheSub": "Force fresh decoding instead of reusing cached track entries.",
  "addRoot.cancel": "Cancel",
  "addRoot.confirm": "Add & Scan",

  "settings.title": "Settings & Updates",
  "settings.closeTitle": "Close (Esc)",
  "settings.languageLabel": "Language",
  "settings.languageSub": "Choose the interface language for FLAC Verifier.",
  "settings.startupLabel": "Startup view",
  "settings.startupSub": "Choose which screen opens when launching FLAC Verifier.",
  "settings.startupAuto": "Auto (Quick Drop when library is empty)",
  "settings.startupDrop": "Quick Drop",
  "settings.startupAlbums": "Albums",
  "settings.workersLabel": "Default workers",
  "settings.workersSub": "Applied to Library scans and Quick Drop (2-4 recommended over Wi-Fi/SMB).",
  "settings.libPdfLabel": "Generate PDF reports on Library scans",
  "settings.libPdfSub": "Off by default so music folders stay untouched unless opted in.",
  "settings.defaultPdfDest": "Default PDF destination",
  "settings.pdfAlbum": "Each album folder",
  "settings.pdfCustom": "Custom folder...",
  "settings.pdfPlaceholder": "Choose custom PDF folder...",
  "settings.drivePathLabel": "Include drive path in reports & exports",
  "settings.drivePathSub": "Off by default for privacy - omits local drive letters, mount roots, and usernames from PDF reports and CSV/JSON exports.",
  "settings.folderNamesLabel": "Include folder names in reports & exports",
  "settings.folderNamesSub": "When off, hides album and parent folder names from PDF reports and CSV/JSON exports (shows filenames or album tags only).",
  "settings.offlineLabel": "Offline mode",
  "settings.offlineSub": "Disable background update checks against GitHub Releases.",
  "settings.updatesLabel": "Application updates",
  "settings.updatesSub": "Verified via HTTPS + SHA-256 against official GitHub Releases.",
  "settings.updatesSubOffline": "Offline mode enabled - automatic update checks are disabled.",
  "settings.updatesSubPortable": "Opens the official GitHub Release page to download the new release.",
  "settings.updatesSubInstaller": "Downloads from GitHub Releases, verifies SHA-256, and preserves library.db.",
  "settings.updatesChecking": "Checking GitHub Releases...",
  "settings.updatesUpToDate": "You are up to date (v{ver}).",
  "settings.updatesReachError": "Could not reach GitHub Releases",
  "settings.updatesDownloading": "Downloading v{ver} & verifying SHA-256...",
  "settings.updatesProgress": "Downloading update... {pct}%",
  "settings.updatesInstalling": "SHA-256 verified · launching installer for v{ver}...",
  "settings.updatesDownloadFailed": "Update download failed",
  "settings.checkNow": "Check now",
  "settings.installRestart": "Install & Restart",
  "settings.openRelease": "Open GitHub Release",
  "settings.updateTitleVer": "FLAC Verifier v{ver}",
  "settings.updateAvailTitle": "Update v{ver} available",

  "activity.title": "Scan Activity",
  "activity.idle": "Idle",
  "activity.scanning": "Scanning",
  "activity.pausing": "Pausing",
  "activity.paused": "Paused",
  "activity.stopped": "Stopped",
  "activity.scanRemaining": "Scan remaining",
  "activity.rescanLibrary": "Rescan library",
  "activity.stopScan": "Stop scan",
  "activity.done": "Done",
  "activity.currentlyScanning": "Currently scanning",
  "activity.discoveringAlbums": "Discovering albums...",
  "activity.albumOf": "Album {cur} of {total}",
  "activity.queued": "{n} queued",
  "activity.stoppedSummary": "Scan stopped · completed albums saved",
  "activity.upToDateSummary": "Library is up to date",
  "activity.emptySummary": "No library folders indexed yet",
  "activity.summaryMeta": "{albums} · {tracks} tracks · Engine {ver}",
  "activity.upNext": "Up next ({n})",
  "activity.finalAlbum": "Final album in current scan queue.",

  "removeModal.title": "Remove album from library",
  "removeModal.copy": "This only removes the album from the FLAC Verifier library index. Your audio files on disk will not be deleted.",
  "removeModal.selectedTitle": "{n} selected albums",
  "removeModal.more": " + {n} more",
  "removeModal.pdfSingle": "Also delete generated PDF report from disk",
  "removeModal.pdfMulti": "Also delete any generated PDF reports from disk",
  "removeModal.pdfMultiSub": "Only removes PDF reports belonging to the selected albums",
  "removeModal.rootSingle": "This album belongs to a connected Library Folder{label}. Running Rescan later will index it again.",
  "removeModal.rootMulti": "Some selected albums belong to connected Library Folders. Running Rescan later will index them again.",
  "removeModal.cancel": "Cancel",
  "removeModal.confirmSingle": "Remove from library",
  "removeModal.confirmMulti": "Remove {n} albums",
  "removeModal.removing": "Removing...",

  "report.titleTrack": "Report Verdict Issue",
  "report.titleAlbum": "Report Album Issue",
  "report.privacy": "Sanitized forensic telemetry only: no audio files or local drive paths included.",
  "report.step1TrackTitle": "Copy Track Diagnostic JSON",
  "report.step1TrackDescPrefilled": "The GitHub form will auto-fill this track JSON. You can also copy it now as a backup.",
  "report.step1TrackDescCap": "This track JSON is larger than the URL limit. Copy it now so you can paste it into the GitHub form.",
  "report.step1TrackBtn": "Copy Diagnostic JSON",
  "report.step1AlbumTitle": "Save Album Diagnostic JSON",
  "report.step1AlbumDesc": "Save \"{filename}\" so you can drag and drop it directly into the GitHub issue.",
  "report.step1AlbumBtn": "Save Album Diagnostic JSON",
  "report.statusSaved": "Saved {filename}",
  "report.statusCopied": "Copied to clipboard",
  "report.step2Title": "Optional: attach visual context",
  "report.step2Desc": "Attaching the generated PDF report or a screenshot of the spectrogram helps verify visual roll-offs and spectral shelves alongside the JSON metrics. Never upload copyrighted audio files.",
  "report.step3Title": "Submit on GitHub Issue Form",
  "report.step3DescOffline": "Offline mode prevents opening external links. Copy the pre-filled GitHub Issue Form URL below.",
  "report.step3DescAlbum": "Opens the pre-filled GitHub Issue Form. Drag and drop \"{filename}\" into the form.",
  "report.step3DescTrackPrefilled": "Copies Track Diagnostic JSON to your clipboard as backup and opens the pre-filled GitHub Issue Form.",
  "report.step3DescTrackManual": "Copies Track Diagnostic JSON to your clipboard and opens the GitHub Issue Form so you can paste it.",
  "report.openGithub": "Open GitHub Issue Form",
  "report.offlineLabel": "Offline mode is enabled. Copy this pre-filled URL to open it manually when online:",
  "report.copyUrl": "Copy URL",
  "report.privatePrefix": "No GitHub account or prefer private reporting? Email your diagnostic JSON to",
  "report.copyEmail": "Copy email",
  "report.done": "Done",

  "verdict.GENUINE LOSSLESS": "GENUINE LOSSLESS",
  "verdict.PROBABLY LOSSLESS": "PROBABLY LOSSLESS",
  "verdict.SUSPICIOUS": "SUSPICIOUS",
  "verdict.PROBABLE UPSCALE": "PROBABLE UPSCALE",
  "verdict.CORRUPT MD5": "CORRUPT MD5",
  "verdict.INDETERMINATE": "INDETERMINATE",
  "verdict.ERROR": "ERROR",
  "verdictShort.reviewed": "Reviewed",
  "verdictShort.GENUINE LOSSLESS": "Genuine",
  "verdictShort.PROBABLY LOSSLESS": "Prob. Lossless",
  "verdictShort.SUSPICIOUS": "Suspicious",
  "verdictShort.PROBABLE UPSCALE": "Upscale",
  "verdictShort.CORRUPT MD5": "Corrupt MD5",
  "verdictShort.INDETERMINATE": "Indeterminate",
  "verdictShort.ERROR": "Error",
  "verdictTip.PROBABLY LOSSLESS": "Pass (not a warning): clean lossless audio with a warm or darker mix, natural roll-off, or verified by album coherence.",

  "axis.originClean": "No lossy evidence detected",
  "axis.originUpscale": "Lossy or upscale evidence detected",
  "axis.originSuspicious": "Review recommended",
  "axis.originInconclusive": "Inconclusive",
  "axis.md5Match": "Verified (MD5 match)",
  "axis.md5Mismatch": "Corrupt (MD5 mismatch)",
  "axis.md5Absent": "Not embedded (no MD5)",
  "axis.md5Unverifiable": "Not verifiable at bit depth",
  "axis.md5NotSupported": "Not supported by container",
  "insp.container": "Container",
  "insp.encoder": "Encoder",
  "axis.baseCaveat": "A valid MD5 proves stream integrity rather than lossless provenance; no detected artifacts does not constitute absolute proof against every transparent lossy master.",
  "axis.contrastCaveat": "Stream integrity is intact (MD5 verified), meaning the FLAC container is uncorrupted, while origin analysis detected lossy or upscaled evidence inside.",

  "toast.pdfSaved": "Saved {filename}{suffix}",
  "toast.pdfMore": " (+{n} more)",
  "toast.openPdf": "Open PDF",
  "toast.showInFolder": "Show in folder",
  "toast.removedFolder": "Removed folder from library",
  "toast.queuedAlbum": "Queued \"{title}\" for re-verification",
  "toast.couldNotReverifyAlbum": "Could not re-verify album",
  "toast.generatingAlbumPdf": "Generating album PDF report...",
  "toast.queuedAlbums": "Queued {n} album(s) for re-verification",
  "toast.couldNotReverifyAlbums": "Could not re-verify selected albums",
  "toast.couldNotBuildTrackDiag": "Could not build track Diagnostic JSON",
  "toast.copiedTrackDiagFull": "Copied sanitized Track Diagnostic JSON (no local paths or audio)",
  "toast.copiedTrackDiag": "Copied sanitized Track Diagnostic JSON",
  "toast.couldNotCopyDiag": "Could not copy Diagnostic JSON to clipboard",
  "toast.couldNotCopyDiagShort": "Could not copy Diagnostic JSON",
  "toast.savedAlbumDiag": "Saved {filename} (sanitized, no local paths)",
  "toast.couldNotSaveAlbumDiag": "Could not save Album Diagnostic JSON",
  "toast.couldNotPrepareDiag": "Could not prepare diagnostic report",
  "toast.offlineCopyStep3": "Offline mode is enabled. Copy the URL shown in Step 3.",
  "toast.openedGithubAlbum": "Opened GitHub Issue Form in your browser",
  "toast.copiedAndOpenedGithub": "Diagnostic JSON copied and GitHub Issue Form opened",
  "toast.couldNotOpenGithub": "Could not open GitHub Issue Form",
  "toast.removedAlbumAndPdfs": "Removed {label} from library and deleted {n} {pdfWord}",
  "toast.removedAlbum": "Removed {label} from library",
  "toast.couldNotRemoveAlbum": "Could not remove album from library",
  "toast.pdfWordOne": "PDF report",
  "toast.pdfWordMany": "PDF reports",
  "toast.exportedRows": "Exported {n} rows to {fmt}",
  "toast.exportFailed": "Export failed",
  "toast.pdfMovedOrDeleted": "Previous PDF was moved or deleted - click Generate PDF Report to recreate it",
  "toast.pdfMissingDisk": "PDF file is no longer on disk",
  "toast.generatingPdfInFolder": "Generating PDF in selected folder...",
  "toast.couldNotUpdateReview": "Could not update review status",
  "toast.couldNotOpenExplorer": "Could not open Explorer",
  "toast.markedOneReviewed": "Marked \"{title}\" as reviewed",
  "toast.restoredOneReview": "Restored \"{title}\" to Needs Review",
  "toast.markedManyReviewed": "Marked {n} tracks as reviewed",
  "toast.restoredManyReview": "Restored {n} tracks to Needs Review",
  "toast.promotedAlbums": "Added {n} {albumWord} to Library",
  "toast.removedRecent": "Removed from recently checked list",
  "toast.couldNotRemoveRecent": "Could not remove item from history",
  "toast.clearedRecent": "Cleared recently checked history",
  "toast.couldNotClearRecent": "Could not clear recently checked history",
  "toast.generatingDropPdf": "Generating PDF report from audit results...",
  "toast.selectCustomPdfDir": "Select a custom destination folder for the PDF report",
  "toast.couldNotStartDrop": "Could not start Quick Drop",
  "toast.waitSpecFirst": "Wait for the spectrogram to finish loading first",
  "toast.scanCancelledSaved": "Library scan cancelled · completed albums saved",
  "toast.scanComplete": "Library scan complete",
  "toast.albumsUpToDate": "All albums in folder are already up to date",
  "toast.dropAuditFinished": "Audit finished · {n} tracks",
  "toast.dropCancelled": "Quick Drop cancelled",
  "toast.couldNotGenPdf": "Could not generate PDF report",
  "toast.verifiedRestarting": "Verified v{ver} · restarting to finish update",
  "toast.updateVerifyFailed": "Update verification failed",
  "toast.chooseFolderFirst": "Choose a library folder first",
  "toast.selectCustomPdfReports": "Select a custom destination folder for PDF reports",
  "toast.couldNotAddFolder": "Could not add folder",
  "toast.indexingAlbums": "Indexing {n} {albumWord} in background...",
  "toast.folderAddedUpToDate": "Folder added · already up to date",
  "toast.offlineEnabled": "Offline mode enabled",
  "toast.offlineDisabled": "Automatic update checks enabled",
  "toast.autoUpdatesDisabledPlatform": "Automatic updates are disabled on this platform",
  "toast.appUpToDate": "FLAC Verifier is up to date",
  "toast.openedReleasePage": "Opened official GitHub Release page",
  "toast.updateFailed": "Update failed",
  "toast.waitDropPdf": "Wait for the Quick Drop audit to finish to export PDFs",
  "toast.copiedEmail": "Copied {email}",
  "toast.couldNotCopyEmail": "Could not copy email address",
  "toast.copiedUrl": "Copied pre-filled GitHub Issue Form URL",
  "toast.couldNotCopyUrl": "Could not copy URL",
  "toast.noFoldersToScan": "No library folders or albums to scan",
  "toast.libraryUpToDateToast": "Library already up to date",
  "toast.queuedFlaggedOutdated": "Queued {n} flagged album(s) for Engine {ver}",
  "toast.queuedAllOutdated": "Queued {n} album(s) for Engine {ver}",
  "toast.missingMarkedOne": "1 album marked as missing",
  "toast.missingMarkedMany": "{n} albums marked as missing",
  "toast.missingRestoredOne": "1 missing album restored",
  "toast.missingRestoredMany": "{n} missing albums restored",
  "toast.missingReconciledBoth": "{marked} marked as missing · {restored} restored",
  "toast.prunedMissingOne": "Pruned 1 missing album from library index",
  "toast.prunedMissingMany": "Pruned {n} missing albums from library index",
  "toast.noMissingToPrune": "No missing albums to prune",
  "toast.couldNotPruneMissing": "Could not prune missing albums",
};

const ES = {
  "app.title": "FLAC Verifier",

  "nav.library": "Biblioteca",
  "nav.addLibraryFolder": "Añadir carpeta...",
  "nav.addLibraryFolderTitle": "Añadir una carpeta raíz de música para analizar álbumes recursivamente",
  "nav.albums": "Álbumes",
  "nav.allTracks": "Todas las pistas",
  "nav.needsReview": "Requieren revisión",
  "nav.quickDrop": "Análisis rápido",
  "nav.forensicViews": "Vistas forenses",
  "nav.lossyTranscodes": "Transcodificados lossy",
  "nav.hiresUpscaled": "Hi-Res reescalado",
  "nav.fake24bit": "24 bits falsos",
  "nav.aiNeural": "IA / Neuronal",
  "nav.corruptMd5": "Corruptos / Errores",
  "nav.nonstandardWrapper": "Etiquetas ID3 (FLAC)",
  "nav.reviewedIgnored": "Revisados / Ignorados",
  "nav.libraryFolders": "Carpetas de biblioteca",
  "nav.addRootBtnTitle": "Añadir carpeta raíz a la biblioteca",
  "nav.noFolders": "Sin carpetas conectadas",
  "nav.removeFolderTitle": "Quitar carpeta de la biblioteca",
  "nav.folderAlbumOne": "{n} álbum",
  "nav.folderAlbumMany": "{n} álbumes",
  "nav.folderOffline": "Sin conexión",

  "footer.scanActivityTitle": "Haz clic para ver la actividad y cola de análisis",
  "footer.scanningLibrary": "Analizando biblioteca...",
  "footer.scanPaused": "Análisis en pausa",
  "footer.scanStopped": "Análisis detenido",
  "footer.libraryUpToDate": "Biblioteca al día",
  "footer.readyToIndex": "Listo para indexar",
  "footer.ready": "Listo",
  "footer.noActiveScan": "Sin análisis activo",
  "footer.rescan": "Reanalizar",
  "footer.resume": "Reanudar",
  "footer.pause": "Pausar",
  "footer.pausing": "Pausando",
  "footer.stop": "Detener",
  "footer.stopTitle": "Cancelar análisis activo",
  "footer.trackLine": "Pista {cur}/{total}",
  "footer.pausingDetail": "Pausando · {part}",
  "footer.pausedTracks": "En pausa · {done}/{total} pistas",
  "footer.pausedAlbums": "En pausa · {done}/{total} álbumes",
  "footer.tracksAbbr": "{done}/{total} p.",
  "footer.albumsAbbr": "Álb {cur}/{total}",
  "footer.activeDetailTitle": "Álbum {cur} de {total} · {workers} {workerWord}",
  "footer.workerOne": "hilo activo",
  "footer.workerMany": "hilos activos",
  "footer.idleSummary": "{albums} · {tracks} pistas",
  "footer.dbPortable": "Portátil · SQLite",
  "footer.dbLibrary": "library.db · SQLite",
  "footer.engine": "Motor {ver}",
  "footer.updateAvailable": "Actualización disponible",
  "footer.updateVersionAvailable": "Actualización {ver} disponible",

  "topbar.backTitle": "Volver a Álbumes",
  "topbar.searchPlaceholder": "Buscar en biblioteca...",
  "topbar.export": "Exportar",
  "topbar.exportTitle": "Exportar resultados de auditoría a CSV o JSON",
  "topbar.exportHead": "Exportar vista de auditoría actual",
  "topbar.exportCsvTitle": "Hoja de cálculo CSV (.csv)",
  "topbar.exportCsvSub": "Veredictos, puntuaciones, MD5 y telemetría forense",
  "topbar.exportJsonTitle": "Informe JSON (.json)",
  "topbar.exportJsonSub": "Veredictos estructurados, puntuaciones, MD5 y telemetría completa",
  "topbar.settingsTitle": "Ajustes y actualizaciones",
  "topbar.themeTitle": "Cambiar tema oscuro / claro",

  "banner.engineUpdated": "Motor actualizado a <strong>{ver}</strong> · <strong>{count}</strong> {albumWord} analizados con {prev}",
  "banner.previousVersion": "versión anterior",
  "banner.reverifyFlagged": "Reverificar marcados",
  "banner.reverifyAll": "Reverificar todo",
  "banner.dismissTitle": "Ocultar en esta sesión",

  "subbar.all": "Todo",
  "subbar.genuine": "Genuinos",
  "subbar.suspicious": "Sospechosos",
  "subbar.upscaleFake": "Reescalados / Falsos",
  "subbar.albumsViewAria": "Modo de vista de álbumes",
  "subbar.grid": "Cuadrícula",
  "subbar.gridTitle": "Vista en cuadrícula",
  "subbar.list": "Lista",
  "subbar.listTitle": "Vista en lista compacta",
  "subbar.sortTitle": "Ordenar álbumes",
  "subbar.sortArtist": "Artista (A-Z)",
  "subbar.sortTitleOpt": "Título del álbum",
  "subbar.sortFlagged": "Marcados primero",
  "subbar.sortIssuePct": "% de problemas",
  "subbar.sortYear": "Año",
  "subbar.sortFormat": "Formato",
  "subbar.sortRecent": "Recientes",
  "subbar.sortDirTitle": "Cambiar sentido de ordenación",
  "subbar.sortDirDesc": "Descendente (clic para invertir)",
  "subbar.sortDirAsc": "Ascendente (clic para invertir)",
  "subbar.statGenuine": "Genuinos",
  "subbar.statFlagged": "Marcados",
  "subbar.statEngine": "Motor",
  "subbar.pruneMissing": "Limpiar faltantes ({n})",
  "subbar.pruneMissingTitle": "Quitar del índice de biblioteca los álbumes desaparecidos (nunca borra archivos de audio en disco)",

  "select.count": "{n} seleccionados",
  "select.all": "Seleccionar todo",
  "select.clear": "Limpiar",
  "select.reverifySelected": "Reverificar selección",
  "select.removeFromLibrary": "Quitar de biblioteca...",
  "select.done": "Listo",
  "select.markReviewed": "Marcar revisado",
  "select.restoreFlag": "Restaurar marca",

  "view.albums": "Álbumes",
  "view.tracks": "Todas las pistas",
  "view.tracksFallback": "Pistas",
  "view.needs_review": "Requieren revisión",
  "view.drop": "Análisis rápido",
  "view.welcome": "Inicio",
  "view.lossy": "Transcodificados lossy",
  "view.hires_upscaled": "Hi-Res reescalado",
  "view.fake_24bit": "Contenedores 24 bits falsos",
  "view.ai_neural": "IA / Redes neuronales",
  "view.corrupt_md5": "Corruptos / Errores",
  "view.nonstandard_wrapper": "Etiquetas ID3 (FLAC)",
  "view.reviewed": "Revisados / Ignorados",
  "view.metaDrop": "Auditoría forense puntual",
  "view.metaDropAuditing": "Auditando...",
  "view.metaIndexed": "{n} indexados",
  "view.metaTrackOne": "{n} pista",
  "view.metaTrackMany": "{n} pistas",

  "welcome.title": "Verifica tu biblioteca lossless",
  "welcome.sub": "Conecta una carpeta raíz de música para descubrir y auditar cada álbum recursivamente en segundo plano, o ejecuta una comprobación puntual con Análisis rápido.",
  "welcome.addBtn": "Añadir carpeta de biblioteca...",
  "welcome.dropBtn": "Abrir Análisis rápido",
  "welcome.hint": "Consejo: arrastra y suelta cualquier archivo lossless (.flac, .wav, .aiff, .m4a, .wv) o carpeta de álbum sobre esta ventana en cualquier momento.",

  "albums.empty": "Ningún álbum coincide con el filtro actual.",
  "albums.actionsTitle": "Acciones del álbum",
  "albums.unknownArtist": "Artista desconocido",
  "albums.untitled": "Álbum sin título",
  "albums.untitledShort": "Sin título",
  "albums.badgeFlagged": "{n} marcados",
  "albums.badgeCheck": "{n} revisar",
  "albums.badgeSuspicious": "{n} sospechosos",
  "albums.badgeIndeterminate": "{n} indeterminados",
  "albums.badgeReviewed": "{n} revisados",
  "albums.badgeGenuine": "Genuino",
  "albums.badgeVerified": "Álbum verificado",
  "albums.badgeMissing": "Desaparecido",
  "albums.badgeMissingTitle": "La carpeta del álbum no se encontró en el último reanálisis en línea (se conserva en el índice hasta limpiarla o restaurarla)",
  "albums.footTracks": "{n} p.",
  "albums.colAlbumArtist": "Álbum / Artista",
  "albums.colFormat": "Formato",
  "albums.colYear": "Año",
  "albums.colTracks": "Pistas",
  "albums.colVerdict": "Veredicto",
  "albums.colIssuePct": "% Problemas",
  "albums.issueSummaryTitle": "{issues} de {tracks} pistas con problemas ({pct})",

  "albumDetail.openPdf": "Abrir PDF",
  "albumDetail.openPdfTitle": "Abrir informe PDF existente",
  "albumDetail.morePdfTitle": "Más opciones de PDF",
  "albumDetail.revealPdf": "Mostrar PDF en el explorador",
  "albumDetail.regenPdf": "Regenerar PDF",
  "albumDetail.savePdfTo": "Guardar PDF en carpeta...",
  "albumDetail.genPdf": "Generar informe PDF",
  "albumDetail.saveDiag": "Guardar JSON diagnóstico del álbum",
  "albumDetail.saveDiagTitle": "Guardar JSON de diagnóstico forense sanitizado para este álbum",
  "albumDetail.reportIssue": "Reportar fallo del álbum...",
  "albumDetail.reportIssueTitle": "Abrir formulario guiado de reporte de veredicto en GitHub",
  "albumDetail.reverify": "Reverificar álbum",
  "albumDetail.remove": "Quitar de biblioteca",

  "tracks.colTitleAlbum": "Pista / Álbum",
  "tracks.colTitle": "Pista",
  "tracks.colVerdict": "Veredicto",
  "tracks.colScore": "Punt.",
  "tracks.colFormat": "Formato",
  "tracks.colCeiling": "Techo",
  "tracks.colEvidence": "Evidencia",
  "tracks.colMd5": "MD5",
  "tracks.empty": "Ninguna pista coincide con el filtro actual.",
  "tracks.disc": "Disco {n}",

  "ctx.openAlbum": "Abrir álbum",
  "ctx.reverifyAlbum": "Reverificar álbum",
  "ctx.genPdf": "Generar informe PDF",
  "ctx.selectMultipleAlbums": "Seleccionar varios álbumes",
  "ctx.removeFromLibrary": "Quitar de biblioteca...",
  "ctx.inspectTrack": "Inspeccionar pista",
  "ctx.markReviewed": "Marcar como revisada",
  "ctx.restoreFlag": "Restaurar marca",
  "ctx.selectMultipleTracks": "Seleccionar varias pistas",
  "ctx.revealExplorer": "Mostrar en el explorador",
  "ctx.markNReviewed": "Marcar {n} pistas revisadas",
  "ctx.restoreNFlag": "Restaurar marca en {n} pistas",
  "ctx.selectAllN": "Seleccionar todo ({n})",
  "ctx.clearSelection": "Limpiar selección",

  "drop.heading": "Análisis rápido forense",
  "drop.subheading": "Ejecuta una auditoría puntual sobre un archivo lossless, un álbum o una carpeta multiálbum sin indexar tu biblioteca persistente.",
  "drop.zoneTitle": "Suelta aquí un archivo (.flac, .wav, .aiff, .m4a, .wv), álbum o carpeta multiálbum",
  "drop.zoneSub": "Solo auditoría puntual · no indexa tu biblioteca · deja intactos los archivos fuente",
  "drop.selectFolder": "Elegir carpeta...",
  "drop.selectFlac": "Elegir archivo...",
  "drop.genPdf": "Generar informe PDF",
  "drop.ignoreCache": "Ignorar caché",
  "drop.workers": "Hilos",
  "drop.workerAuto": "Auto ({n})",
  "drop.pdfDest": "Destino del PDF",
  "drop.pdfAlbum": "Guardar en cada carpeta del álbum",
  "drop.pdfCustom": "Guardar en carpeta personalizada...",
  "drop.pdfHint": "(<Álbum> - FLAC Verifier.pdf)",
  "drop.pdfPlaceholder": "Elige la carpeta de destino...",
  "drop.browse": "Examinar...",
  "drop.auditing": "Auditando",
  "drop.auditComplete": "Auditoría completada",
  "drop.cancel": "Cancelar",
  "drop.generatingPdf": "Generando PDF...",
  "drop.genPdfShort": "Generar PDF",
  "drop.addToLibrary": "Añadir a biblioteca",
  "drop.libCardTitle": "¿Quieres indexar una colección completa?",
  "drop.libCardSub": "Conecta opcionalmente una carpeta raíz de música para explorar álbumes offline y seguir archivos marcados - Análisis rápido nunca indexa tu biblioteca automáticamente.",
  "drop.recentTitle": "Comprobados recientemente",
  "drop.recentHint": "Clic para reauditar",
  "drop.clearAll": "Borrar todo",
  "drop.clearAllTitle": "Borrar historial reciente (no elimina archivos ni álbumes de la biblioteca)",
  "drop.recentMeta": "{tracks} · {flagged} marcados · Motor {ver}",
  "drop.reauditTitle": "Clic para reauditar {label}",
  "drop.removeRecentTitle": "Quitar de la lista reciente",
  "drop.removeRecentAria": "Quitar {label} de la lista reciente",
  "drop.scrimTitle": "Suelta para ejecutar auditoría forense rápida",
  "drop.scrimSub": "Solo auditoría puntual - no indexa toda la biblioteca · admite archivos .flac, .wav, .aiff, .m4a, .wv, álbumes o carpetas",

  "insp.header": "Inspector forense",
  "insp.closeTitle": "Cerrar inspector (Esc)",
  "insp.copyDiag": "Copiar JSON diagnóstico",
  "insp.copyDiagTitle": "Copiar JSON de diagnóstico forense sanitizado al portapapeles",
  "insp.reportIssue": "Reportar veredicto...",
  "insp.reportIssueTitle": "Abrir formulario guiado de reporte de veredicto en GitHub",
  "insp.pdf": "PDF",
  "insp.pdfTitle": "Generar informe PDF",
  "insp.openPdf": "Abrir PDF",
  "insp.openPdfTitle": "Abrir informe PDF existente",
  "insp.revealTitle": "Mostrar en el explorador",
  "insp.originAnalysis": "Análisis de origen",
  "insp.depth": "Profundidad",
  "insp.rate": "Muestreo",
  "insp.dr": "DR (pico/RMS)",
  "insp.streamIntegrity": "Integridad del flujo (MD5)",
  "insp.bitUnit": "{n} bits",
  "insp.spectrogramTitle": "Espectrograma interactivo",
  "insp.zoomFull": "Completo",
  "insp.zoomUpper": "Banda alta",
  "insp.markers": "Marcadores",
  "insp.markersTitle": "Mostrar/ocultar marcadores forenses y referencia Nyquist CD",
  "insp.noMarkersTitle": "Sin marcadores forenses en esta pista",
  "insp.expandSpecTitle": "Ampliar espectrograma",
  "insp.clickExpandTitle": "Clic para ampliar el espectrograma",
  "insp.renderingSpec": "Renderizando espectrograma...",
  "insp.loadingSpec": "Cargando espectrograma...",
  "insp.specUnavailableOffline": "Espectrograma no disponible offline",
  "insp.specUnavailable": "Espectrograma no disponible",
  "insp.specLoadFailed": "No se pudo cargar el espectrograma (archivo inaccesible)",
  "insp.specLoadError": "No se pudo cargar el espectrograma",
  "insp.audioOffline": "Archivo de audio desconectado o inaccesible",
  "insp.hoverPrompt": "Pasa el cursor para inspeccionar Hz / dBFS",
  "insp.hoverPromptOffline": "Pasa el cursor para inspeccionar Hz / dBFS (caché offline)",
  "insp.evidence": "Evidencia forense",
  "insp.evidenceHelp": "Combina integridad STREAMINFO MD5, análisis de profundidad de bits, modelado espectral y rejillas de códec (no solo un corte simple en kHz). Un máster auténtico puede incluir pistas puntuales con filtros de estudio o stems de banda limitada.",
  "insp.truncatedNote": "Este archivo terminó antes de alcanzar el total de muestras declaradas en STREAMINFO. Reproductores o herramientas como Spek o FFmpeg suelen abrirlo igual al tolerar cortes finales. Verifica su integridad con 'flac -t' o Verify Integrity en foobar2000.",
  "insp.emptyIndeterminate": "Indeterminado: audio analizable insuficiente para emitir un veredicto.",
  "insp.emptyWarnBad": "No se registró evidencia detallada.",
  "insp.emptyClean": "No se detectaron defectos forenses.",
  "insp.telemetry": "Telemetría",
  "insp.spectralCeiling": "Techo espectral",
  "insp.primaryFinding": "Hallazgo principal",
  "insp.accurateRip": "CRC AccurateRip",
  "insp.albumCoherence": "Coherencia de álbum",
  "insp.engineCache": "Caché del motor",
  "insp.engineCacheVal": "v{ver} · SQLite",

  "lightbox.title": "Espectrograma",
  "lightbox.prevTitle": "Pista anterior (Flecha izquierda)",
  "lightbox.prevAria": "Pista anterior",
  "lightbox.nextTitle": "Pista siguiente (Flecha derecha)",
  "lightbox.nextAria": "Pista siguiente",
  "lightbox.closeTitle": "Cerrar (Esc)",

  "cmd.placeholder": "Ir a álbum, pista, filtro o comando...",
  "cmd.kindAction": "Acción",
  "cmd.kindView": "Vista",
  "cmd.kindAlbum": "Álbum",
  "cmd.kindTrack": "Pista",
  "cmd.addFolder": "Añadir carpeta de biblioteca...",
  "cmd.library": "Biblioteca",
  "cmd.toggleTheme": "Cambiar tema oscuro / claro",
  "cmd.appearance": "Apariencia",
  "cmd.settings": "Ajustes y actualizaciones",
  "cmd.offline": "Sin conexión",
  "cmd.openAlbums": "Abrir Álbumes",
  "cmd.openNeedsReview": "Abrir bandeja Requieren revisión",
  "cmd.openQuickDrop": "Abrir Análisis rápido",
  "cmd.runScan": "Ejecutar análisis incremental de biblioteca",
  "cmd.metaFlagged": "{n} marcadas",

  "addRoot.title": "Añadir carpeta de biblioteca",
  "addRoot.selectedLabel": "Carpeta raíz seleccionada",
  "addRoot.noneSelected": "Ninguna carpeta seleccionada",
  "addRoot.change": "Cambiar...",
  "addRoot.workersLabel": "Hilos en paralelo",
  "addRoot.workersSub": "Usa 2-4 hilos en portátiles o unidades SMB/red para no saturar el Wi-Fi.",
  "addRoot.genPdfLabel": "Generar informe PDF",
  "addRoot.genPdfSub": "Crea un informe PDF forense por álbum durante la indexación.",
  "addRoot.ignoreCacheLabel": "Ignorar caché",
  "addRoot.ignoreCacheSub": "Fuerza una decodificación nueva en lugar de reutilizar entradas en caché.",
  "addRoot.cancel": "Cancelar",
  "addRoot.confirm": "Añadir y analizar",

  "settings.title": "Ajustes y actualizaciones",
  "settings.closeTitle": "Cerrar (Esc)",
  "settings.languageLabel": "Idioma",
  "settings.languageSub": "Elige el idioma de la interfaz de FLAC Verifier.",
  "settings.startupLabel": "Vista inicial",
  "settings.startupSub": "Elige qué pantalla se abre al iniciar FLAC Verifier.",
  "settings.startupAuto": "Automático (Análisis rápido si la biblioteca está vacía)",
  "settings.startupDrop": "Análisis rápido",
  "settings.startupAlbums": "Álbumes",
  "settings.workersLabel": "Hilos predeterminados",
  "settings.workersSub": "Aplicado a análisis de biblioteca y Análisis rápido (2-4 recomendado sobre Wi-Fi/SMB).",
  "settings.libPdfLabel": "Generar informes PDF en análisis de biblioteca",
  "settings.libPdfSub": "Desactivado por defecto para no modificar carpetas de música salvo indicación.",
  "settings.defaultPdfDest": "Destino PDF predeterminado",
  "settings.pdfAlbum": "Cada carpeta del álbum",
  "settings.pdfCustom": "Carpeta personalizada...",
  "settings.pdfPlaceholder": "Elige una carpeta PDF personalizada...",
  "settings.drivePathLabel": "Incluir ruta de unidad en informes y exportaciones",
  "settings.drivePathSub": "Desactivado por defecto por privacidad: omite letras de unidad, raíces de montaje y nombres de usuario en informes PDF y exportaciones CSV/JSON.",
  "settings.folderNamesLabel": "Incluir nombres de carpeta en informes y exportaciones",
  "settings.folderNamesSub": "Al desactivarlo, oculta los nombres de carpeta del álbum y superiores en informes PDF y CSV/JSON (muestra solo nombres de archivo o etiquetas).",
  "settings.offlineLabel": "Modo sin conexión",
  "settings.offlineSub": "Desactiva la comprobación automática de actualizaciones en GitHub Releases.",
  "settings.updatesLabel": "Actualizaciones de la aplicación",
  "settings.updatesSub": "Verificadas por HTTPS + SHA-256 frente a GitHub Releases oficiales.",
  "settings.updatesSubOffline": "Modo sin conexión activado - las comprobaciones automáticas están desactivadas.",
  "settings.updatesSubPortable": "Abre la página oficial de GitHub Release para descargar la nueva versión.",
  "settings.updatesSubInstaller": "Descarga desde GitHub Releases, verifica SHA-256 y conserva library.db.",
  "settings.updatesChecking": "Comprobando GitHub Releases...",
  "settings.updatesUpToDate": "Estás al día (v{ver}).",
  "settings.updatesReachError": "No se pudo conectar con GitHub Releases",
  "settings.updatesDownloading": "Descargando v{ver} y verificando SHA-256...",
  "settings.updatesProgress": "Descargando actualización... {pct}%",
  "settings.updatesInstalling": "SHA-256 verificado · iniciando instalador para v{ver}...",
  "settings.updatesDownloadFailed": "Error al descargar la actualización",
  "settings.checkNow": "Comprobar ahora",
  "settings.installRestart": "Instalar y reiniciar",
  "settings.openRelease": "Abrir GitHub Release",
  "settings.updateTitleVer": "FLAC Verifier v{ver}",
  "settings.updateAvailTitle": "Actualización v{ver} disponible",

  "activity.title": "Actividad de análisis",
  "activity.idle": "En espera",
  "activity.scanning": "Analizando",
  "activity.pausing": "Pausando",
  "activity.paused": "En pausa",
  "activity.stopped": "Detenido",
  "activity.scanRemaining": "Analizar restantes",
  "activity.rescanLibrary": "Reanalizar biblioteca",
  "activity.stopScan": "Detener análisis",
  "activity.done": "Listo",
  "activity.currentlyScanning": "Analizando ahora",
  "activity.discoveringAlbums": "Descubriendo álbumes...",
  "activity.albumOf": "Álbum {cur} de {total}",
  "activity.queued": "{n} en cola",
  "activity.stoppedSummary": "Análisis detenido · álbumes completados guardados",
  "activity.upToDateSummary": "La biblioteca está al día",
  "activity.emptySummary": "Aún no hay carpetas indexadas",
  "activity.summaryMeta": "{albums} · {tracks} pistas · Motor {ver}",
  "activity.upNext": "Siguientes ({n})",
  "activity.finalAlbum": "Último álbum en la cola de análisis actual.",

  "removeModal.title": "Quitar álbum de la biblioteca",
  "removeModal.copy": "Esto solo quita el álbum del índice de FLAC Verifier. Tus archivos de audio en disco no se eliminarán.",
  "removeModal.selectedTitle": "{n} álbumes seleccionados",
  "removeModal.more": " + {n} más",
  "removeModal.pdfSingle": "Eliminar también el informe PDF generado del disco",
  "removeModal.pdfMulti": "Eliminar también cualquier informe PDF generado del disco",
  "removeModal.pdfMultiSub": "Solo elimina los informes PDF pertenecientes a los álbumes seleccionados",
  "removeModal.rootSingle": "Este álbum pertenece a una carpeta conectada{label}. Si vuelves a analizar más tarde se indexará de nuevo.",
  "removeModal.rootMulti": "Algunos álbumes seleccionados pertenecen a carpetas conectadas. Si vuelves a analizar más tarde se indexarán de nuevo.",
  "removeModal.cancel": "Cancelar",
  "removeModal.confirmSingle": "Quitar de biblioteca",
  "removeModal.confirmMulti": "Quitar {n} álbumes",
  "removeModal.removing": "Quitando...",

  "report.titleTrack": "Reportar fallo de veredicto",
  "report.titleAlbum": "Reportar fallo del álbum",
  "report.privacy": "Solo telemetría forense sanitizada: no se incluyen archivos de audio ni rutas locales.",
  "report.step1TrackTitle": "Copiar JSON diagnóstico de la pista",
  "report.step1TrackDescPrefilled": "El formulario de GitHub rellenará este JSON automáticamente. También puedes copiarlo como respaldo.",
  "report.step1TrackDescCap": "El JSON de esta pista supera el límite de la URL. Cópialo ahora para pegarlo en el formulario de GitHub.",
  "report.step1TrackBtn": "Copiar JSON diagnóstico",
  "report.step1AlbumTitle": "Guardar JSON diagnóstico del álbum",
  "report.step1AlbumDesc": "Guarda \"{filename}\" para poder arrastrarlo directamente dentro del issue en GitHub.",
  "report.step1AlbumBtn": "Guardar JSON diagnóstico del álbum",
  "report.statusSaved": "Guardado {filename}",
  "report.statusCopied": "Copiado al portapapeles",
  "report.step2Title": "Opcional: adjuntar contexto visual",
  "report.step2Desc": "Adjuntar el informe PDF generado o una captura del espectrograma ayuda a verificar caídas visuales y escalones espectrales junto a las métricas JSON. Nunca subas archivos de audio con copyright.",
  "report.step3Title": "Enviar en el formulario de GitHub",
  "report.step3DescOffline": "El modo sin conexión impide abrir enlaces externos. Copia debajo la URL prellenada del formulario de GitHub.",
  "report.step3DescAlbum": "Abre el formulario prellenado en GitHub. Arrastra y suelta \"{filename}\" dentro del formulario.",
  "report.step3DescTrackPrefilled": "Copia el JSON diagnóstico de la pista al portapapeles como respaldo y abre el formulario prellenado en GitHub.",
  "report.step3DescTrackManual": "Copia el JSON diagnóstico de la pista al portapapeles y abre el formulario de GitHub para que puedas pegarlo.",
  "report.openGithub": "Abrir formulario en GitHub",
  "report.offlineLabel": "El modo sin conexión está activado. Copia esta URL prellenada para abrirla manualmente cuando tengas conexión:",
  "report.copyUrl": "Copiar URL",
  "report.privatePrefix": "¿No tienes cuenta en GitHub o prefieres reportar en privado? Envía tu JSON diagnóstico a",
  "report.copyEmail": "Copiar correo",
  "report.done": "Listo",

  "verdict.GENUINE LOSSLESS": "LOSSLESS GENUINO",
  "verdict.PROBABLY LOSSLESS": "PROBABLEMENTE LOSSLESS",
  "verdict.SUSPICIOUS": "SOSPECHOSO",
  "verdict.PROBABLE UPSCALE": "PROBABLE REESCALADO",
  "verdict.CORRUPT MD5": "MD5 CORRUPTO",
  "verdict.INDETERMINATE": "INDETERMINADO",
  "verdict.ERROR": "ERROR",
  "verdictShort.reviewed": "Revisado",
  "verdictShort.GENUINE LOSSLESS": "Genuino",
  "verdictShort.PROBABLY LOSSLESS": "Prob. Lossless",
  "verdictShort.SUSPICIOUS": "Sospechoso",
  "verdictShort.PROBABLE UPSCALE": "Reescalado",
  "verdictShort.CORRUPT MD5": "MD5 corrupto",
  "verdictShort.INDETERMINATE": "Indeterminado",
  "verdictShort.ERROR": "Error",
  "verdictTip.PROBABLY LOSSLESS": "Aprobado (no es una alerta): audio lossless limpio con mezcla cálida u oscura, techo natural más bajo o respaldado por coherencia de álbum.",

  "axis.originClean": "Sin evidencia lossy detectada",
  "axis.originUpscale": "Evidencia lossy o de reescalado detectada",
  "axis.originSuspicious": "Revisión recomendada",
  "axis.originInconclusive": "No concluyente",
  "axis.md5Match": "Verificado (MD5 coincide)",
  "axis.md5Mismatch": "Corrupto (MD5 no coincide)",
  "axis.md5Absent": "No incrustado (sin MD5)",
  "axis.md5Unverifiable": "No verificable en esta profundidad",
  "axis.md5NotSupported": "No soportado por el contenedor",
  "insp.container": "Contenedor",
  "insp.encoder": "Codificador",
  "axis.baseCaveat": "Un MD5 válido demuestra integridad del flujo, nunca procedencia lossless; no detectar artefactos no constituye prueba absoluta frente a todo máster lossy transparente.",
  "axis.contrastCaveat": "La integridad del flujo está intacta (MD5 verificado), es decir, el contenedor FLAC no está corrupto, pero el análisis de origen detectó evidencia lossy o de reescalado en su interior.",

  "toast.pdfSaved": "Guardado {filename}{suffix}",
  "toast.pdfMore": " (+{n} más)",
  "toast.openPdf": "Abrir PDF",
  "toast.showInFolder": "Mostrar en carpeta",
  "toast.removedFolder": "Carpeta quitada de la biblioteca",
  "toast.queuedAlbum": "\"{title}\" añadido a la cola de reverificación",
  "toast.couldNotReverifyAlbum": "No se pudo reverificar el álbum",
  "toast.generatingAlbumPdf": "Generando informe PDF del álbum...",
  "toast.queuedAlbums": "{n} álbum(es) añadidos a la cola de reverificación",
  "toast.couldNotReverifyAlbums": "No se pudieron reverificar los álbumes seleccionados",
  "toast.couldNotBuildTrackDiag": "No se pudo generar el JSON diagnóstico de la pista",
  "toast.copiedTrackDiagFull": "JSON diagnóstico de pista sanitizado copiado (sin rutas locales ni audio)",
  "toast.copiedTrackDiag": "JSON diagnóstico de pista sanitizado copiado",
  "toast.couldNotCopyDiag": "No se pudo copiar el JSON diagnóstico al portapapeles",
  "toast.couldNotCopyDiagShort": "No se pudo copiar el JSON diagnóstico",
  "toast.savedAlbumDiag": "Guardado {filename} (sanitizado, sin rutas locales)",
  "toast.couldNotSaveAlbumDiag": "No se pudo guardar el JSON diagnóstico del álbum",
  "toast.couldNotPrepareDiag": "No se pudo preparar el informe diagnóstico",
  "toast.offlineCopyStep3": "El modo sin conexión está activado. Copia la URL mostrada en el paso 3.",
  "toast.openedGithubAlbum": "Formulario de GitHub abierto en tu navegador",
  "toast.copiedAndOpenedGithub": "JSON diagnóstico copiado y formulario de GitHub abierto",
  "toast.couldNotOpenGithub": "No se pudo abrir el formulario de GitHub",
  "toast.removedAlbumAndPdfs": "Quitado {label} de la biblioteca y eliminados {n} {pdfWord}",
  "toast.removedAlbum": "Quitado {label} de la biblioteca",
  "toast.couldNotRemoveAlbum": "No se pudo quitar el álbum de la biblioteca",
  "toast.pdfWordOne": "informe PDF",
  "toast.pdfWordMany": "informes PDF",
  "toast.exportedRows": "Exportadas {n} filas a {fmt}",
  "toast.exportFailed": "Error al exportar",
  "toast.pdfMovedOrDeleted": "El PDF anterior se movió o eliminó - pulsa Generar informe PDF para recrearlo",
  "toast.pdfMissingDisk": "El archivo PDF ya no está en el disco",
  "toast.generatingPdfInFolder": "Generando PDF en la carpeta seleccionada...",
  "toast.couldNotUpdateReview": "No se pudo actualizar el estado de revisión",
  "toast.couldNotOpenExplorer": "No se pudo abrir el explorador",
  "toast.markedOneReviewed": "\"{title}\" marcada como revisada",
  "toast.restoredOneReview": "\"{title}\" restaurada a Requieren revisión",
  "toast.markedManyReviewed": "{n} pistas marcadas como revisadas",
  "toast.restoredManyReview": "{n} pistas restauradas a Requieren revisión",
  "toast.promotedAlbums": "{n} {albumWord} añadidos a la biblioteca",
  "toast.removedRecent": "Quitado de la lista reciente",
  "toast.couldNotRemoveRecent": "No se pudo quitar el elemento del historial",
  "toast.clearedRecent": "Historial reciente borrado",
  "toast.couldNotClearRecent": "No se pudo borrar el historial reciente",
  "toast.generatingDropPdf": "Generando informe PDF desde los resultados...",
  "toast.selectCustomPdfDir": "Elige una carpeta de destino personalizada para el informe PDF",
  "toast.couldNotStartDrop": "No se pudo iniciar el Análisis rápido",
  "toast.waitSpecFirst": "Espera a que termine de cargar el espectrograma",
  "toast.scanCancelledSaved": "Análisis de biblioteca cancelado · álbumes completados guardados",
  "toast.scanComplete": "Análisis de biblioteca completado",
  "toast.albumsUpToDate": "Todos los álbumes de la carpeta ya están al día",
  "toast.dropAuditFinished": "Auditoría finalizada · {n} pistas",
  "toast.dropCancelled": "Análisis rápido cancelado",
  "toast.couldNotGenPdf": "No se pudo generar el informe PDF",
  "toast.verifiedRestarting": "v{ver} verificada · reiniciando para completar la actualización",
  "toast.updateVerifyFailed": "Falló la verificación de la actualización",
  "toast.chooseFolderFirst": "Elige primero una carpeta de biblioteca",
  "toast.selectCustomPdfReports": "Elige una carpeta de destino personalizada para los informes PDF",
  "toast.couldNotAddFolder": "No se pudo añadir la carpeta",
  "toast.indexingAlbums": "Indexando {n} {albumWord} en segundo plano...",
  "toast.folderAddedUpToDate": "Carpeta añadida · ya estaba al día",
  "toast.offlineEnabled": "Modo sin conexión activado",
  "toast.offlineDisabled": "Comprobación automática de actualizaciones activada",
  "toast.autoUpdatesDisabledPlatform": "Las actualizaciones automáticas están desactivadas en esta plataforma",
  "toast.appUpToDate": "FLAC Verifier está actualizado",
  "toast.openedReleasePage": "Página oficial de GitHub Release abierta",
  "toast.updateFailed": "Error al actualizar",
  "toast.waitDropPdf": "Espera a que termine el Análisis rápido para exportar PDFs",
  "toast.copiedEmail": "Copiado {email}",
  "toast.couldNotCopyEmail": "No se pudo copiar la dirección de correo",
  "toast.copiedUrl": "URL prellenada del formulario de GitHub copiada",
  "toast.couldNotCopyUrl": "No se pudo copiar la URL",
  "toast.noFoldersToScan": "No hay carpetas ni álbumes para analizar",
  "toast.libraryUpToDateToast": "La biblioteca ya está al día",
  "toast.queuedFlaggedOutdated": "{n} álbum(es) marcados añadidos para Motor {ver}",
  "toast.queuedAllOutdated": "{n} álbum(es) añadidos para Motor {ver}",
  "toast.missingMarkedOne": "1 álbum marcado como desaparecido",
  "toast.missingMarkedMany": "{n} álbumes marcados como desaparecidos",
  "toast.missingRestoredOne": "1 álbum desaparecido restaurado",
  "toast.missingRestoredMany": "{n} álbumes desaparecidos restaurados",
  "toast.missingReconciledBoth": "{marked} marcados como desaparecidos · {restored} restaurados",
  "toast.prunedMissingOne": "Se limpió 1 álbum desaparecido del índice",
  "toast.prunedMissingMany": "Se limpiaron {n} álbumes desaparecidos del índice",
  "toast.noMissingToPrune": "No hay álbumes desaparecidos para limpiar",
  "toast.couldNotPruneMissing": "No se pudieron limpiar los álbumes desaparecidos",
};

export const DICTIONARIES = { en: EN, es: ES };

export function normalizeLang(raw) {
  const s = String(raw ?? "").trim().toLowerCase();
  if (s === "es" || s.startsWith("es-") || s.startsWith("es_")) return "es";
  return DEFAULT_LANG;
}

export function detectInitialLang({ search, settingsLanguage, storage } = {}) {
  let rawSearch = "";
  try {
    rawSearch = search !== undefined
      ? search
      : (typeof globalThis.location?.search === "string" ? globalThis.location.search : "");
  } catch { rawSearch = ""; }
  if (rawSearch) {
    try {
      const params = new URLSearchParams(rawSearch);
      const q = params.get("lang");
      if (q && /^(en|es)(?:[-_][a-z]+)?$/i.test(q.trim())) {
        return normalizeLang(q);
      }
    } catch { /* ignore malformed query */ }
  }
  if (settingsLanguage != null && String(settingsLanguage).trim() !== "") {
    return normalizeLang(settingsLanguage);
  }
  try {
    const store = storage !== undefined
      ? storage
      : (typeof globalThis.localStorage !== "undefined" ? globalThis.localStorage : null);
    if (store && typeof store.getItem === "function") {
      const saved = store.getItem(LANG_STORAGE_KEY);
      if (saved) return normalizeLang(saved);
    }
  } catch { /* storage unavailable */ }
  return DEFAULT_LANG;
}

export function persistLang(lang, storage) {
  const next = normalizeLang(lang);
  try {
    const store = storage !== undefined
      ? storage
      : (typeof globalThis.localStorage !== "undefined" ? globalThis.localStorage : null);
    if (store && typeof store.setItem === "function") {
      store.setItem(LANG_STORAGE_KEY, next);
    }
  } catch { /* storage unavailable */ }
  return next;
}

export function t(lang, key, vars) {
  const l = normalizeLang(lang);
  let out = DICTIONARIES[l]?.[key] ?? DICTIONARIES[DEFAULT_LANG]?.[key] ?? String(key);
  if (vars && typeof vars === "object") {
    for (const [k, v] of Object.entries(vars)) {
      out = out.replaceAll(`{${k}}`, String(v ?? ""));
    }
  }
  return out;
}

export function translateVerdict(lang, rawLabel, short = false, reviewed = false) {
  if (short && reviewed) return t(lang, "verdictShort.reviewed");
  const upper = String(rawLabel || "INDETERMINATE").toUpperCase();
  if (short) {
    const sk = `verdictShort.${upper}`;
    if (DICTIONARIES.en[sk]) return t(lang, sk);
    return t(lang, "verdictShort.INDETERMINATE");
  }
  const fk = `verdict.${upper}`;
  return DICTIONARIES.en[fk] ? t(lang, fk) : upper;
}

const MD5_KEYS = {
  match: "axis.md5Match",
  mismatch: "axis.md5Mismatch",
  absent: "axis.md5Absent",
  unverifiable: "axis.md5Unverifiable",
  not_supported: "axis.md5NotSupported",
};

export function translateMd5Status(lang, md5Status) {
  const raw = String(md5Status || "");
  const key = MD5_KEYS[raw];
  return key ? t(lang, key) : (raw || "-");
}

export function translateAxis(lang, kind, value) {
  if (kind === "integrity") {
    return translateMd5Status(lang, value);
  }
  if (kind === "caveat") {
    const base = t(lang, "axis.baseCaveat");
    return value ? `${t(lang, "axis.contrastCaveat")} ${base}` : base;
  }
  const v = String(value || "").toUpperCase();
  if (v === "GENUINE LOSSLESS" || v === "PROBABLY LOSSLESS") {
    return t(lang, "axis.originClean");
  }
  if (v === "PROBABLE UPSCALE") {
    return t(lang, "axis.originUpscale");
  }
  if (v === "SUSPICIOUS") {
    return t(lang, "axis.originSuspicious");
  }
  return t(lang, "axis.originInconclusive");
}

const TECH_GLOSSARY_I18N = {
  en: {
    "DR": "Dynamic Range: windowed mono peak-to-RMS crest factor (loudest 20% of 3 s blocks; informational, differs from TT-DR / EBU R128 LRA).",
    "MDCT-2048": "WMAv2 2048-point Modified Discrete Cosine Transform quantization lattice.",
    "MDCT-1024": "AAC / Vorbis 1024-point lapped transform quantization lattice.",
    "MDCT-512": "AC-3 / E-AC-3 512-point Kaiser-Bessel Derived transform lattice.",
    "CELT-960": "Opus 20 ms low-overlap MDCT frame boundary lattice (960 samples at 48 kHz).",
    "PQMF-576": "MP3 32-band polyphase filterbank + 18-point MDCT quantization grid.",
    "PQMF-32": "Musepack 32-band subband filterbank 36-sample frame lattice.",
    "SBR": "Spectral Band Replication (HE-AAC): synthesizes upper frequencies from lower bands.",
    "EnCodec": "Neural audio codec leaving exact 1,200 Hz transposed-convolution comb harmonics.",
    "sfb21": "MP3 scalefactor band 21 (>16 kHz) producing intermittent high-frequency spectral islands.",
    "AccurateRip": "Offline Red Book CDDA frame CRC (computed locally when CDDA sector-aligned; not queried against the online AccurateRip database).",
    "DoP": "DSD over PCM (DoP 1.0): 1-bit DSD stream framed inside a 24-bit PCM container.",
    "Nyquist": "Half the sample rate (e.g. 22.05 kHz for 44.1 kHz CD, 24 kHz for 48 kHz, 48 kHz for 96 kHz).",
    "Brickwall": "Abrupt vertical low-pass cut-off into digital silence typical of sample-rate upscaling or lossy codecs.",
    "LSB": "Least Significant Bits: the lowest bits beyond 16-bit precision in 24/32-bit PCM samples, audited for 16-bit zero-padding, boundary micro-dither, or comb scaling.",
    "DSD": "Direct Stream Digital (SACD 1-bit delta-sigma audio) with characteristic rising noise-shaping above 24 kHz.",
    "MD5": "STREAMINFO PCM MD5 checksum proving the decoded audio stream is bit-exact and uncorrupted.",
    "Spectral folding": "Mirrored high-frequency reflection produced by time-domain AI bandwidth extension or unfiltered low-rate samplers.",
  },
  es: {
    "DR": "Rango Dinámico: factor de cresta mono pico/RMS por ventanas (20% más fuerte de bloques de 3 s; informativo, difiere de TT-DR / EBU R128 LRA).",
    "MDCT-2048": "Rejilla de cuantización de transformada coseno discreta modificada (MDCT) de 2048 puntos de WMAv2.",
    "MDCT-1024": "Rejilla de cuantización de transformada solapada de 1024 puntos (AAC / Vorbis).",
    "MDCT-512": "Rejilla de transformada Kaiser-Bessel derivada de 512 puntos (AC-3 / E-AC-3).",
    "CELT-960": "Rejilla de fronteras de trama MDCT de bajo solapamiento de 20 ms en Opus (960 muestras a 48 kHz).",
    "PQMF-576": "Banco de filtros polifásicos de 32 bandas + rejilla de cuantización MDCT de 18 puntos (MP3).",
    "PQMF-32": "Rejilla de trama de 36 muestras del banco de subbandas de 32 bandas (Musepack).",
    "SBR": "Replicación de banda espectral (HE-AAC): sintetiza frecuencias altas a partir de bandas inferiores.",
    "EnCodec": "Códec de audio neuronal que deja armónicos en peine exactos de 1,200 Hz por convolución transpuesta.",
    "sfb21": "Banda de factor de escala 21 de MP3 (>16 kHz) que produce islas espectrales intermitentes.",
    "AccurateRip": "CRC offline de trama CDDA Red Book (calculado en local cuando está alineado a sector; no consulta la base online de AccurateRip).",
    "DoP": "DSD sobre PCM (DoP 1.0): flujo DSD de 1 bit encapsulado dentro de un contenedor PCM de 24 bits.",
    "Nyquist": "La mitad de la frecuencia de muestreo (p. ej. 22.05 kHz para CD 44.1 kHz, 24 kHz para 48 kHz, 48 kHz para 96 kHz).",
    "Brickwall": "Corte vertical abrupto de paso bajo hacia silencio digital típico de reescalados de muestreo o códecs lossy.",
    "LSB": "Bits menos significativos: los bits inferiores más allá de 16 bits en PCM de 24/32 bits, auditados frente a relleno con ceros, micro-dither de frontera o peine de ganancia.",
    "DSD": "Direct Stream Digital (audio delta-sigma de 1 bit SACD) con perfil ascendente característico de noise-shaping sobre 24 kHz.",
    "MD5": "Suma de comprobación STREAMINFO PCM MD5 que demuestra que el flujo decodificado es bit-exacto y no está corrupto.",
    "Spectral folding": "Reflexión especular en alta frecuencia producida por extensión de banda con IA en dominio temporal o remuestreadores sin filtro.",
  },
};

export function translateTechGlossaryTerm(lang, term) {
  const l = normalizeLang(lang);
  return TECH_GLOSSARY_I18N[l]?.[term] ?? TECH_GLOSSARY_I18N.en[term] ?? "";
}

const EXACT_FINDING_ES = {
  "Corrupt MD5": "MD5 corrupto",
  "Digital silence": "Silencio digital",
  "Lossy AAC (.m4a)": "AAC lossy (.m4a)",
  "WavPack hybrid (no .wvc)": "WavPack híbrido (sin .wvc)",
  "Decode error": "Error de decodificación",
  "AI · Neural vocoder": "IA · Vocoder neuronal",
  "Spectral folding BWE": "Plegado espectral BWE",
  "HE-AAC SBR": "HE-AAC SBR",
  "Harmonic exciter / SBR": "Excitador armónico / SBR",
  "Nyquist brickwall": "Muro Nyquist",
  "Aliasing mirror": "Espejo de aliasing",
  "16-in-24 padded": "16-en-24 con ceros",
  "16-in-24 dither": "16-en-24 con dither",
  "24-bit gain comb": "Peine de ganancia 24 bits",
  "Empty LSBs": "LSB vacíos",
  "16-in-24 shaped": "16-en-24 noise-shaped",
  "MP3 sfb21": "MP3 sfb21",
  "20 kHz shelf": "Escalón en 20 kHz",
  "Source Nyquist": "Nyquist de origen",
  "Codec cut-off": "Corte de códec",
  "Stereo collapse": "Colapso estéreo",
  "No ultrasonic": "Sin ultrasónicos",
  "Band-limited container": "Contenedor de banda limitada",
  "Low ceiling": "Techo bajo",
  "Cut-off jitter": "Oscilación de corte",
  "Partial LSBs": "LSB parciales",
  "Album Hi-Res upscale": "Reescalado Hi-Res por álbum",
  "Album lossy match": "Coincidencia lossy por álbum",
  "Album-verified": "Verificado por álbum",
  "Acoustic / archival": "Acústico / archivo",
  "Likely lossless": "Probablemente lossless",
  "DSD transfer": "Transferencia DSD",
  "Clean CD": "CD limpio",
  "Clean": "Limpio",
  "Indeterminate": "Indeterminado",
  "Check evidence": "Revisar evidencia",
};

const FINDING_REGEX_ES = [
  [/^AI · ([\d.]+k|[\d]+ Hz) comb$/, (_, sp) => `IA · peine ${sp}`],
  [/^Brickwall ([\d.]+ kHz)$/, (_, hz) => `Muro ${hz}`],
  [/^Source Nyquist ([\d.]+k)$/, (_, hz) => `Nyquist origen ${hz}`],
  [/^Cut-off ([\d.]+ kHz)$/, (_, hz) => `Corte ${hz}`],
  [/^No ultrasonic \(([\d.]+k)\)$/, (_, hz) => `Sin ultrasónicos (${hz})`],
  [/^Native (\d+\/[\d.]+k?)$/, (_, fmt) => `Nativo ${fmt}`],
];

export function translatePrimaryFinding(lang, text) {
  const s = String(text ?? "");
  if (!s || normalizeLang(lang) !== "es") return s;
  if (EXACT_FINDING_ES[s]) return EXACT_FINDING_ES[s];
  for (const [re, fmt] of FINDING_REGEX_ES) {
    const m = s.match(re);
    if (m) return fmt(...m);
  }
  return s;
}

const EXACT_COHERENCE_ES = {
  "Album coherence applied": "Coherencia de álbum aplicada",
  "Verified by album coherence": "Verificado por coherencia de álbum",
  "Track indeterminate (not verified)": "Pista indeterminada (sin verificar)",
  "Track verified lossless": "Pista verificada lossless",
  "Track probably lossless": "Pista probablemente lossless",
  "All tracks verified lossless": "Todas las pistas verificadas lossless",
  "All tracks lossless or probably lossless": "Todas las pistas lossless o probablemente lossless",
  "CDDA sector-aligned (offline AccurateRip CRC computed)":
    "CDDA alineado a sector (CRC AccurateRip offline calculado)",
  "Mixed provenance": "Procedencia mixta",
  "Lossy album quorum": "Quórum lossy del álbum",
  "Upscaled Hi-Res album quorum": "Quórum Hi-Res reescalado del álbum",
  "Album verified": "Álbum verificado",
  "CDDA sector-aligned (offline AccurateRip CRC computed) · track verified lossless":
    "CDDA alineado a sector (CRC AccurateRip offline calculado) · pista verificada lossless",
  "CDDA sector-aligned (offline AccurateRip CRC computed) · track probably lossless":
    "CDDA alineado a sector (CRC AccurateRip offline calculado) · pista probablemente lossless",
  "CDDA sector-aligned (offline AccurateRip CRC computed) · all tracks verified lossless":
    "CDDA alineado a sector (CRC AccurateRip offline calculado) · todas las pistas verificadas lossless",
  "CDDA sector-aligned (offline AccurateRip CRC computed) · all tracks lossless or probably lossless":
    "CDDA alineado a sector (CRC AccurateRip offline calculado) · todas las pistas lossless o probablemente lossless",
};

const COHERENCE_REGEX_ES = [
  [/^All (\d+) track\(s\) indeterminate \(not verified\)$/, (_, n) => `Las ${n} pistas son indeterminadas (sin verificar)`],
  [/^(\d+) of (\d+) track\(s\) indeterminate \(not verified\)$/, (_, a, b) => `${a} de ${b} pistas indeterminadas (sin verificar)`],
  [/^Album verified · (\d+) acoustic track\(s\) confirmed by coherence$/, (_, n) => `Álbum verificado · ${n} pista(s) acústica(s) confirmada(s) por coherencia`],
  [/^Lossy album quorum · (\d+) of (\d+) track\(s\) flagged$/, (_, a, b) => `Quórum lossy del álbum · ${a} de ${b} pista(s) marcada(s)`],
  [/^Upscaled Hi-Res album quorum · (\d+) of (\d+) track\(s\) flagged$/, (_, a, b) => `Quórum Hi-Res reescalado del álbum · ${a} de ${b} pista(s) marcada(s)`],
  [/^Mixed provenance · (\d+) of (\d+) track\(s\) flagged$/, (_, a, b) => `Procedencia mixta · ${a} de ${b} pista(s) marcada(s)`],
  [/^(\d+) of (\d+) track\(s\) marked suspicious$/, (_, a, b) => `${a} de ${b} pista(s) marcadas como sospechosas`],
];

export function translateCoherenceSummary(lang, text) {
  const s = String(text ?? "").trim();
  if (!s || normalizeLang(lang) !== "es") return s;
  if (EXACT_COHERENCE_ES[s]) return EXACT_COHERENCE_ES[s];
  for (const [re, fmt] of COHERENCE_REGEX_ES) {
    const m = s.match(re);
    if (m) return fmt(...m);
  }
  return translateCoreEvidence(lang, s);
}

function translateCombDetailEs(detail) {
  let out = detail;
  if (out === "periodic LSB quantisation grid") {
    return "rejilla periódica de cuantización LSB";
  }
  out = out
    .replace(/global lattice step ([^,]+) integers/g, "paso global de rejilla de $1 enteros")
    .replace(/lattice step ([^,]+)/g, "paso de rejilla $1")
    .replace(/entropy ([^,]+) bits/g, "entropía de $1 bits")
    .replace(/(\d+)\/256 bins occupied/g, "$1/256 cajones ocupados");
  return out;
}

const EXACT_CORE_ES = {
  "Acoustic/low-HF track validated by album-level master consistency":
    "Pista acústica o de bajas altas frecuencias validada por consistencia de máster del álbum",
  "DSD over PCM (DoP 1.0) stream: 0x05/0xFA framing markers detected in top byte":
    "Flujo DSD sobre PCM (DoP 1.0): marcadores de trama 0x05/0xFA detectados en el byte superior",
  "Stationary harmonic/tonal programme: sustained drone/synth guard active":
    "Programa armónico/tonal estacionario: protección activa para drones o sintetizadores sostenidos",
  "Genuine analogue high-res master: smooth ultrasonic roll-off with a continuous floor":
    "Máster Hi-Res analógico genuino: caída ultrasónica suave con piso de ruido continuo",
  "Dual-mono programme: left and right channels carry the same audio, so stereo separation is not informative":
    "Programa dual-mono: los canales izquierdo y derecho contienen el mismo audio, por lo que la separación estéreo no es informativa",
  "Inconclusive 20.00 kHz shelf: consistent with both a libopus fullband encode and a mastering low-pass filter (no other codec signature found)":
    "Escalón de 20.00 kHz no concluyente: compatible tanto con una codificación libopus fullband como con un filtro paso bajo de masterización (sin otra firma de códec)",
  "Mastering brickwall limiter peaks: 4+ consecutive clipped samples with full-bandwidth content up to Nyquist (loudness mastering observation, not an authenticity defect)":
    "Picos de limitador brickwall de masterización: 4 o más muestras recortadas consecutivas con contenido de ancho de banda completo hasta Nyquist (observación de sonoridad, no un defecto de autenticidad)",
  "Pre-coherence spectral/container observation cleared by lossless album quorum":
    "Observación previa espectral o de contenedor descartada por quórum lossless del álbum",
  "Digital silence: no analyzable audio":
    "Silencio digital: no hay audio analizable",
  "Corrupt MD5":
    "MD5 corrupto",
  "Album coherence applied":
    "Coherencia de álbum aplicada",
  "Analysis cancelled":
    "Análisis cancelado",
  "STREAMINFO MD5 verified (match)":
    "STREAMINFO MD5 verificado (coincide)",
  "WavPack MD5 verified (match)":
    "MD5 de WavPack verificado (coincide)",
  "WavPack stream has no MD5 checksum sub-block recorded":
    "El flujo WavPack no tiene sub-bloque de suma MD5 registrado",
  "WavPack MD5 does not match the decoded audio - file corrupt or modified":
    "El MD5 de WavPack no coincide con el audio decodificado - archivo corrupto o modificado",
  "Lossy AAC inside .m4a container (not ALAC lossless)":
    "AAC con pérdida dentro de contenedor .m4a (no es ALAC lossless)",
  "WavPack hybrid lossy stream (missing .wvc correction file)":
    "Flujo híbrido lossy de WavPack (falta archivo de corrección .wvc)",
  "Not a valid FLAC, WAV, AIFF, ALAC, or WavPack signature":
    "No es una firma válida de FLAC, WAV, AIFF, ALAC o WavPack",
  "WavPack DSD streams are not supported (PCM only)":
    "Los flujos WavPack DSD no son compatibles (solo PCM)",
  "Not supported by container (ALAC)":
    "No soportado por el contenedor (ALAC)",
  "32-bit float PCM container: integer bit-depth padding check skipped":
    "Contenedor PCM flotante de 32 bits: comprobación de relleno entero omitida",
  "Analogue high-res roll-off with a continuous ultrasonic floor":
    "Caída Hi-Res analógica con piso ultrasónico continuo",
  "Genuine analogue/archival high-frequency roll-off":
    "Caída analógica o de archivo genuina en altas frecuencias",
  "Stationary harmonic/tonal programme (sustained drone/synth guard)":
    "Programa armónico/tonal estacionario (protección para drones o sintetizadores)",
  "Dual-mono: left and right carry the same programme":
    "Dual-mono: los canales izquierdo y derecho llevan el mismo programa",
  "Clipping: isolated 1-2 sample Gibbs overshoot":
    "Clipping: sobreimpulso de Gibbs aislado de 1-2 muestras",
  "Clipping: 4+ sample mastering limiter plateaus":
    "Clipping: mesetas de limitador de masterización de 4 o más muestras",
  "DoP 1.0 framing markers (0x05/0xFA) detected in top byte":
    "Marcadores de trama DoP 1.0 (0x05/0xFA) detectados en el byte superior",
};

const CORE_REGEX_ES = [
  [
    /^Borderline high-res bandwidth: spectral ceiling at ([\d.]+ kHz) sits just above the 22\.05 kHz CD limit with limited ultrasonic extension$/,
    (_, c) => `Ancho de banda Hi-Res en el límite: el techo espectral en ${c} queda justo por encima del límite CD de 22.05 kHz con extensión ultrasónica limitada`,
  ],
  [
    /^Audible band truncated inside a ([\d.]+ kHz) high-res container: spectral ceiling sits at ([\d.]+ kHz) \(well below the CD band\)$/,
    (_, sr, c) => `Banda audible truncada dentro de un contenedor Hi-Res de ${sr}: el techo espectral queda en ${c} (muy por debajo de la banda CD)`,
  ],
  [
    /^No ultrasonic content for ([\d.]+ kHz) (high-res|container): spectral ceiling is ([\d.]+ kHz) \(below the ([\d.]+ kHz) CD limit, so the declared ([\d.]+ kHz) band is not backed by content\)$/,
    (_, sr, kind, c, cd) => `Sin contenido ultrasónico para ${kind === "high-res" ? "Hi-Res" : "contenedor"} de ${sr}: el techo espectral es ${c} (por debajo del límite CD de ${cd}, por lo que la banda declarada de ${sr} no está respaldada por contenido)`,
  ],
  [
    /^No verified ultrasonic content for ([\d.]+ kHz) (high-res|container): spectral ceiling sits at ([\d.]+ kHz) \(below the ([\d.]+ kHz) CD limit, so the declared ([\d.]+ kHz) band is not backed by content; no brickwall or lossy codec signature detected\)$/,
    (_, sr, kind, c, cd) => `Sin contenido ultrasónico verificado para ${kind === "high-res" ? "Hi-Res" : "contenedor"} de ${sr}: el techo espectral queda en ${c} (por debajo del límite CD de ${cd}, por lo que la banda declarada de ${sr} no está respaldada; no se detecta muro brickwall ni firma de códec lossy)`,
  ],
  [
    /^Acoustic or low-brightness mix: spectral ceiling at ([\d.]+ kHz) \((\d+%) of Nyquist of ([\d.]+ kHz)\), consistent with solo acoustic\/low-centroid instrumentation$/,
    (_, c, pct, nyq) => `Mezcla acústica o cálida: techo espectral en ${c} (${pct} del Nyquist de ${nyq}), coherente con instrumentación acústica solista o de centroide bajo`,
  ],
  [
    /^Acoustic or low-brightness mix: low spectral ceiling at ([\d.]+ kHz) \((\d+%) of Nyquist of ([\d.]+ kHz)\), consistent with solo acoustic\/low-centroid instrumentation$/,
    (_, c, pct, nyq) => `Mezcla acústica o cálida: techo espectral bajo en ${c} (${pct} del Nyquist de ${nyq}), coherente con instrumentación acústica solista o de centroide bajo`,
  ],
  [
    /^Reduced high-frequency band: spectral ceiling at ([\d.]+ kHz) \((\d+%) of Nyquist of ([\d.]+ kHz)\)$/,
    (_, c, pct, nyq) => `Banda alta reducida: techo espectral en ${c} (${pct} del Nyquist de ${nyq})`,
  ],
  [
    /^Genuine analogue\/archival transfer: smooth high-frequency roll-off with no codec signature \(spectral ceiling ([\d.]+ kHz), (\d+%) of Nyquist of ([\d.]+ kHz)\)$/,
    (_, c, pct, nyq) => `Transferencia analógica o de archivo genuina: caída suave en altas frecuencias sin firma de códec (techo espectral ${c}, ${pct} del Nyquist de ${nyq})`,
  ],
  [
    /^Unexplained low spectral ceiling: upper band drops off at ([\d.]+ kHz) \((\d+%) of Nyquist of ([\d.]+ kHz)\) with no acoustic roll-off profile$/,
    (_, c, pct, nyq) => `Techo espectral bajo sin explicación: la banda superior cae en ${c} (${pct} del Nyquist de ${nyq}) sin perfil de decaimiento acústico`,
  ],
  [
    /^Upscaled from (a 44\.1\/48 kHz lossy source|a 44\.1\/48 kHz lossless master \(no lossy codec signature detected\)) into a high-res container: abrupt brickwall drop at the CD\/DAT Nyquist \(([^)]+)\)$/,
    (_, src, stats) => {
      const srcEs = src.includes("lossy")
        ? "una fuente lossy de 44.1/48 kHz"
        : "un máster lossless de 44.1/48 kHz (sin firma de códec lossy detectada)";
      const statsEs = stats.replace("step into silence", "escalón hacia el silencio");
      return `Reescalado desde ${srcEs} a un contenedor Hi-Res: caída abrupta tipo brickwall en el Nyquist CD/DAT (${statsEs})`;
    },
  ],
  [
    /^Unfiltered-interpolator upscale \(spectral aliasing\): ultrasonic band mirrors content below 22\.05 kHz \(r = ([^)]+)\)$/,
    (_, r) => `Reescalado con interpolador sin filtro (aliasing espectral): la banda ultrasónica refleja el contenido por debajo de 22.05 kHz (r = ${r})`,
  ],
  [
    /^Genuine DSD\/SACD transfer: characteristic ultrasonic noise-shaping profile detected in (.+)$/,
    (_, band) => `Transferencia DSD/SACD genuina: perfil característico de noise-shaping ultrasónico detectado en ${band}`,
  ],
  [
    /^Genuine (DSD\/SACD transfer|analogue high-res master) roll-off: musical band ends naturally at ([\d.]+ kHz) \((\d+%) of Nyquist\)$/,
    (_, kind, fc, pct) => `Caída natural de ${kind === "DSD/SACD transfer" ? "transferencia DSD/SACD" : "máster Hi-Res analógico"} genuina: la banda musical termina de forma natural en ${fc} (${pct} de Nyquist)`,
  ],
  [
    /^Source sample-rate Nyquist limit \(artificial cut-off at ([\d.]+ kHz), (\d+%) of Nyquist of ([\d.]+ kHz)\): high frequencies stop at a 44\.1\/48 kHz master boundary \(no lossy codec signature detected\)$/,
    (_, fc, pct, nyq) => `Límite Nyquist de la frecuencia de muestreo de origen (corte artificial en ${fc}, ${pct} del Nyquist de ${nyq}): las altas frecuencias terminan en la frontera de un máster 44.1/48 kHz (sin firma de códec lossy detectada)`,
  ],
  [
    /^Upscaled lower-rate source \(artificial cut-off at ([\d.]+ kHz), (\d+%) of Nyquist of ([\d.]+ kHz)\): high frequencies stop at the source Nyquist$/,
    (_, fc, pct, nyq) => `Fuente de menor muestreo reescalada (corte artificial en ${fc}, ${pct} del Nyquist de ${nyq}): las altas frecuencias se detienen en el Nyquist de origen`,
  ],
  [
    /^Lossy codec signature \(artificial cut-off at ([\d.]+ kHz), (\d+%) of Nyquist of ([\d.]+ kHz)\): high frequencies are sharply cut off$/,
    (_, fc, pct, nyq) => `Firma de códec lossy (corte artificial en ${fc}, ${pct} del Nyquist de ${nyq}): las altas frecuencias están bruscamente recortadas`,
  ],
  [
    /^Ambiguous near-Nyquist transition at ([\d.]+ kHz) \((\d+%) of Nyquist\): consistent with the anti-alias filter of a legitimate master AND with a high-rate codec . inconclusive$/,
    (_, fc, pct) => `Transición ambigua cerca de Nyquist en ${fc} (${pct} de Nyquist): compatible tanto con el filtro anti-aliasing de un máster legítimo como con un códec de alto bitrate (no concluyente)`,
  ],
  [
    /^Very low high-to-mid energy balance \(high\/mid ratio ([^)]+)\)$/,
    (_, ratio) => `Balance energético agudos/medios muy bajo (relación agudos/medios ${ratio})`,
  ],
  [
    /^Lossy joint-stereo signature \(e\.g\. MP3\/AAC\/Vorbis\): Side channel \(L-R\) collapses at high frequencies \(Mid-Side drop ([\d.]+ dB)(?:, cut-off delta (\d+ Hz))?\)$/,
    (_, drop, delta) => `Firma joint-stereo lossy (p. ej. MP3/AAC/Vorbis): el canal Side (L-R) colapsa en altas frecuencias (caída Mid-Side ${drop}${delta ? `, delta de corte ${delta}` : ""})`,
  ],
  [
    /^Lossy intensity-stereo \/ channel-coupling signature: inter-channel coherence snaps from ([\d.]+) to ([\d.]+) \(step \+([\d.]+)\) with (\d+%) IPD phase lock$/,
    (_, lo, hi, step, ipd) => `Firma lossy de intensity-stereo / acoplamiento de canales: la coherencia intercanal salta de ${lo} a ${hi} (salto +${step}) con ${ipd} de bloqueo de fase IPD`,
  ],
  [
    /^Severe frame-adaptive lossy codec signature: instantaneous cut-off jitters strongly across frames \(IQR ([\d.]+ Hz)\)$/,
    (_, iqr) => `Firma severa de códec lossy adaptativo por tramas: el corte instantáneo oscila fuertemente entre tramas (IQR ${iqr})`,
  ],
  [
    /^Mild frame-to-frame cut-off variation \(advisory\): instantaneous cut-off shifts across frames \(IQR ([\d.]+ Hz)\)$/,
    (_, iqr) => `Variación leve de corte entre tramas (aviso): el corte instantáneo se desplaza entre tramas (IQR ${iqr})`,
  ],
  [
    /^Lossy codec MDCT spectral holes: zeroed-out high-frequency subbands in (\d+%) of loud frames$/,
    (_, pct) => `Huecos espectrales MDCT de códec lossy: subbandas de alta frecuencia puestas a cero en el ${pct} de las tramas con señal`,
  ],
  [
    /^Intermittent high-frequency spectral islands \(16-20\.5 kHz, typical of lowpass-disabled MP3 sfb21\): P90-P10 gap ([\d.]+ dB), (\d+%) of frames zeroed$/,
    (_, gap, pct) => `Islas espectrales intermitentes en alta frecuencia (16-20.5 kHz, típicas de MP3 sfb21 sin paso bajo): brecha P90-P10 de ${gap}, ${pct} de tramas a cero`,
  ],
  [
    /^Artificial high-frequency reconstruction \(harmonic exciter \/ SBR\): synthetic upper band tracks lower-band envelope \(r = ([\d.]+), ([\d.]+ dB) notch\)$/,
    (_, r, notch) => `Reconstrucción artificial de altas frecuencias (excitador armónico / SBR): la banda superior sintética sigue la envolvente inferior (r = ${r}, muesca de ${notch})`,
  ],
  [
    /^HE-AAC \/ SBR bandwidth extension transcode: seamless QMF subband replication detected \(patch correlation r = ([\d.]+), Z = ([\d.]+ sigma)\)$/,
    (_, r, z) => `Transcodificación HE-AAC / SBR por extensión de ancho de banda: replicación QMF continua de subbandas detectada (correlación de parche r = ${r}, Z = ${z})`,
  ],
  [
    /^Frame-adaptive lossy codec modulation above 20 kHz: upper band pumps with signal frames \(median drop ([\d.]+ dB), P95-P05 spread ([\d.]+ dB)\)$/,
    (_, drop, spread) => `Modulación de códec lossy adaptativo por tramas sobre 20 kHz: la banda superior bombea con las tramas de señal (caída mediana ${drop}, amplitud P95-P05 ${spread})`,
  ],
  [
    /^Full-bandwidth lossy transcode signature: phase-locked lapped transform quantization lattice detected \(([^,]+), Z = ([\d.]+ sigma)\)$/,
    (_, fam, z) => `Firma de transcodificación lossy de ancho de banda completo: rejilla de cuantización en transformada solapada detectada (${fam}, Z = ${z})`,
  ],
  [
    /^AI super-resolution \/ neural vocoder synthesis signature: periodic high-frequency spectral comb \(([\d.]+ Hz) spacing, Z = ([\d.]+ sigma)\) with phase-locked upper band \(phase coherence delta \+([\d.]+)\)$/,
    (_, sp, z, ph) => `Firma de superresolución por IA / vocoder neuronal: peine espectral periódico en alta frecuencia (espaciado ${sp}, Z = ${z}) con banda superior bloqueada en fase (delta de coherencia de fase +${ph})`,
  ],
  [
    /^Neural audio codec synthesis signature: periodic high-frequency harmonic comb \(([\d.]+ Hz) spacing, Z = ([\d.]+ sigma)\)$/,
    (_, sp, z) => `Firma de síntesis de códec de audio neuronal: peine armónico periódico en alta frecuencia (espaciado ${sp}, Z = ${z})`,
  ],
  [
    /^Time-domain spectral folding \/ aliasing \(AI bandwidth extension or unfiltered low-rate sampler\): upper band mirrors lower-band trajectories around ([\d.]+ kHz) \(r = ([\d.]+), Z = ([\d.]+ sigma)\)$/,
    (_, piv, r, z) => `Plegado espectral / aliasing en dominio temporal (extensión de banda por IA o remuestreador sin filtro): la banda superior refleja trayectorias inferiores alrededor de ${piv} (r = ${r}, Z = ${z})`,
  ],
  [
    /^Sub-ceiling spectral mirroring around ([\d.]+ kHz) \(r = ([\d.]+), Z = ([\d.]+ sigma)\) on an acoustic roll-off track: consistent with a band-limited studio effect or reverb \(no lossy codec signature detected\)$/,
    (_, piv, r, z) => `Reflexión espectral bajo el techo alrededor de ${piv} (r = ${r}, Z = ${z}) en una pista acústica: compatible con efecto de estudio o reverberación de banda limitada (sin firma de códec lossy)`,
  ],
  [
    /^Steep 20\.00 kHz codec low-pass shelf \(([^)]+)\) corroborated by filterbank evidence$/,
    (_, drop) => `Escalón abrupto de paso bajo de códec en 20.00 kHz (${drop}) corroborado por evidencia de banco de filtros`,
  ],
  [
    /^Opus \(libopus\) fullband transcode signature: steep 20\.00 kHz shelf \(([^)]+)\) corroborated by CELT\/codec evidence$/,
    (_, drop) => `Firma de transcodificación Opus (libopus) fullband: escalón abrupto en 20.00 kHz (${drop}) corroborado por evidencia CELT/códec`,
  ],
  [
    /^Steep 20\.00 kHz codec low-pass shelf \(([^,]+), consistent with fullband Opus\/high-rate codec\) corroborated by codec evidence$/,
    (_, drop) => `Escalón abrupto de paso bajo de códec en 20.00 kHz (${drop}, compatible con Opus fullband o códec de alto bitrate) corroborado por evidencia de códec`,
  ],
  [
    /^Lossy decoding overshoot \(Gibbs ringing\): (\d+%) of clipping events are isolated 1-2 sample spikes under a <20\.5 kHz band limit$/,
    (_, pct) => `Sobreimpulso de decodificación lossy (oscilación de Gibbs): el ${pct} de los eventos de clipping son picos aislados de 1-2 muestras bajo un límite de banda <20.5 kHz`,
  ],
  [
    /^Genuine (\d+)-bit high-headroom master: continuous sub-ceiling converter roll-off up to Nyquist backs the declared \1-bit\/([\d.]+ kHz) format$/,
    (_, bits, sr) => `Máster genuino de ${bits} bits de alto margen dinámico: caída continua del convertidor hasta Nyquist respalda el formato declarado de ${bits} bits/${sr}`,
  ],
  [
    /^Genuine (\d+)-bit analogue\/tape master: continuous broadband floor up to Nyquist backs the declared \1-bit\/([\d.]+ kHz) format$/,
    (_, bits, sr) => `Máster analógico/cinta genuino de ${bits} bits: piso de banda ancha continuo hasta Nyquist respalda el formato declarado de ${bits} bits/${sr}`,
  ],
  [
    /^Band-limited audio inside a (\d+)-bit\/([\d.]+ kHz) container: high frequencies are (cut at [\d.]+ kHz|limited to \d+% of Nyquist \([\d.]+ kHz\)) \(declared format is not backed by spectral bandwidth\)$/,
    (_, bits, sr, cut) => {
      const cutEs = cut.startsWith("cut at ")
        ? `recortadas en ${cut.slice(7)}`
        : cut.replace("limited to ", "limitadas al ").replace(" of Nyquist ", " de Nyquist ");
      return `Audio de banda limitada dentro de un contenedor de ${bits} bits/${sr}: las altas frecuencias están ${cutEs} (el formato declarado no está respaldado por el ancho de banda espectral)`;
    },
  ],
  [
    /^Genuine (\d+)-bit master with studio anti-aliasing filter: smooth transition band \((\d+%) of Nyquist, active LSB lattice and no lossy signature\)$/,
    (_, bits, pct) => `Máster genuino de ${bits} bits con filtro anti-aliasing de estudio: banda de transición suave (${pct} de Nyquist, rejilla LSB activa y sin firma lossy)`,
  ],
  [
    /^(Lower-bit-depth audio|16-bit audio) zero-padded inside a (\d+)-bit container \(LSBs are empty: ([^%]+%) of samples on the 16-bit grid, (\d+) trailing zero bits; effective resolution ([^)]+) bits\)$/,
    (_, src, bits, frac, tz, eff) => {
      const srcEs = src.startsWith("Lower") ? "Audio de menor profundidad de bits" : "Audio de 16 bits";
      return `${srcEs} rellenado con ceros dentro de un contenedor de ${bits} bits (los LSB están vacíos: ${frac} de las muestras en la rejilla de 16 bits, ${tz} bits finales en cero; resolución efectiva de ${eff} bits)`;
    },
  ],
  [
    /^(Lower-bit-depth audio|16-bit audio) zero-padded inside a (\d+)-bit container \(the lowest (\d+) bits are always zero across the whole file\)$/,
    (_, src, bits, tz) => {
      const srcEs = src.startsWith("Lower") ? "Audio de menor profundidad de bits" : "Audio de 16 bits";
      return `${srcEs} rellenado con ceros dentro de un contenedor de ${bits} bits (los ${tz} bits inferiores son siempre cero en todo el archivo)`;
    },
  ],
  [
    /^16-bit source padded with synthetic boundary micro-dither inside a (\d+)-bit container \(([^%]+%) of samples hug the 16-bit grid, interior LSB8 occupancy ([^%]+%); effective resolution ~16 bits\)$/,
    (_, bits, frac, occ) => `Fuente de 16 bits rellenada con micro-dither sintético de frontera dentro de un contenedor de ${bits} bits (${frac} de las muestras se ciñen a la rejilla de 16 bits, ocupación interior LSB8 del ${occ}; resolución efectiva ~16 bits)`,
  ],
  [
    /^16-bit source padded with synthetic boundary micro-dither inside a (\d+)-bit container \(interior LSB8 occupancy ([^%]+%)\)$/,
    (_, bits, occ) => `Fuente de 16 bits rellenada con micro-dither sintético de frontera dentro de un contenedor de ${bits} bits (ocupación interior LSB8 del ${occ})`,
  ],
  [
    /^Bit-depth upscale from a 16-bit source \(LSBs are empty: ([^%]+%) of samples on the 16-bit grid; effective resolution ([^ ]+) bits in a (\d+)-bit container\)$/,
    (_, frac, eff, bits) => `Reescalado de profundidad de bits desde una fuente de 16 bits (los LSB están vacíos: ${frac} de las muestras en la rejilla de 16 bits; resolución efectiva de ${eff} bits en un contenedor de ${bits} bits)`,
  ],
  [
    /^Partially inactive LSBs \(advisory\): ([^%]+%) of samples align with the 16-bit grid \(effective resolution ~([^ ]+) bits in a (\d+)-bit container\)$/,
    (_, frac, eff, bits) => `LSBs parcialmente inactivos (aviso): ${frac} de las muestras se alinean con la rejilla de 16 bits (resolución efectiva ~${eff} bits en un contenedor de ${bits} bits)`,
  ],
  [
    /^16-bit source gain-scaled into a (\d+)-bit container \(quantisation comb in the lowest 8 bits: (.+)\)$/,
    (_, bits, detail) => `Fuente de 16 bits escalada por ganancia a un contenedor de ${bits} bits (peine de cuantización en los 8 bits inferiores: ${translateCombDetailEs(detail)})`,
  ],
  [
    /^Noise-shaped 16-bit dither floor inside a (\d+)-bit container \(quiet 19-21\.5 kHz floor ([^,]+), \+([\d.]+ dB) upper-band rise, flatness ([\d.]+)\)$/,
    (_, bits, floor, rise, flat) => {
      const floorEs = floor === "elevated" ? "elevado" : floor;
      return `Piso de dither de 16 bits con noise-shaping dentro de un contenedor de ${bits} bits (piso en reposo 19-21.5 kHz ${floorEs}, subida en banda alta +${rise}, planitud ${flat})`;
    },
  ],
  [
    /^Pre-coherence observation: low spectral ceiling at ([\d.]+ kHz)( \((\d+%) of Nyquist\))? . cleared by lossless album quorum$/,
    (_, c, _grp, pct) => `Observación previa a coherencia: techo espectral bajo en ${c}${pct ? ` (${pct} de Nyquist)` : ""} - descartado por quórum lossless del álbum`,
  ],
  [
    /^Likely 44\.1\/48 kHz master upscaled into high-res by album consistency: borderline ([\d.]+ kHz) ceiling \(([\d.]+ dB) ultrasonic drop\) in a brickwall-upscaled album \(no lossy codec signature detected\)$/,
    (_, c, drop) => `Probable máster 44.1/48 kHz reescalado a Hi-Res por consistencia de álbum: techo límite en ${c} (caída ultrasónica de ${drop}) en un álbum con corte brickwall (sin firma de códec lossy detectada)`,
  ],
  [
    /^Likely (.+) transcode by album consistency: 20\.00 kHz shelf track in a confirmed lossy batch \(upper-band spread ([\d.]+ dB)\)$/,
    (_, fam, sp) => `Probable transcodificación ${fam === "20 kHz lossy codec" ? "de códec lossy de 20 kHz" : fam === "neural vocoder/BWE" ? "de vocoder neuronal/BWE" : fam} por consistencia de álbum: pista con escalón en 20.00 kHz en un lote lossy confirmado (amplitud en banda superior ${sp})`,
  ],
  [
    /^Likely (.+) transcode by album consistency: low-ceiling track in a confirmed lossy batch \(sub-threshold lattice Z = ([\d.]+ sigma)\)$/,
    (_, fam, z) => `Probable transcodificación ${fam === "20 kHz lossy codec" ? "de códec lossy de 20 kHz" : fam === "neural vocoder/BWE" ? "de vocoder neuronal/BWE" : fam} por consistencia de álbum: pista de techo bajo en un lote lossy confirmado (rejilla subumbral Z = ${z})`,
  ],
  [
    /^Spectral analysis skipped: (.+) \(no authenticity verdict can be issued\)$/,
    (_, err) => `Análisis espectral omitido: ${err} (no se puede emitir un veredicto de autenticidad)`,
  ],
  [
    /^Bit-depth LSB check skipped: (.+)$/,
    (_, err) => `Comprobación LSB de profundidad omitida: ${err}`,
  ],
  [
    /^ID3v2\/ID3v1 wrapper detected \(([^)]+)\)$/,
    (_, detail) => `Envoltorio ID3v2/ID3v1 detectado (${detail})`,
  ],
  [
    /^Could not read (FLAC|WAV|AIFF|ALAC|WavPack) metadata: (.+)$/,
    (_, fmt, err) => `No se pudieron leer los metadatos ${fmt}: ${err}`,
  ],
  [
    /^Could not decode the audio: truncated (FLAC|WAV|AIFF|ALAC|WavPack) stream: (.+); file ended before completing declared audio frames$/,
    (_, fmt, detail) => `No se pudo decodificar el audio: flujo ${fmt} truncado (${detail}); el archivo terminó antes de completar las tramas de audio declaradas`,
  ],
  [
    /^Could not decode the audio: truncated (FLAC|WAV|AIFF|ALAC|WavPack) stream: (.+)$/,
    (_, fmt, detail) => `No se pudo decodificar el audio: flujo ${fmt} truncado (${detail})`,
  ],
  [
    /^(?:Could not decode the audio: )?(FLAC|WAV|AIFF|ALAC|WavPack) decode error: (.+)$/,
    (_, fmt, msg) => `Error de decodificación ${fmt}: ${msg}`,
  ],
  [
    /^Unsupported non-ALAC codec inside \.m4a container \(([^)]+)\)$/,
    (_, codec) => `Códec no ALAC no compatible dentro del contenedor .m4a (${codec})`,
  ],
  [
    /^Spectral ceiling ([\d.]+ kHz)(?: \((\d+%) of Nyquist\))?$/,
    (_, c, pct) => `Techo espectral ${c}${pct ? ` (${pct} de Nyquist)` : ""}`,
  ],
  [
    /^Hi-Res brickwall at the 44\.1\/48 kHz source Nyquist \(([\d.]+ dB\/kHz)\)$/,
    (_, grad) => `Muro brickwall Hi-Res en el Nyquist de origen 44.1/48 kHz (${grad})`,
  ],
  [
    /^Spectral mirror around 22\.05 kHz \(r = ([^)]+)\)$/,
    (_, r) => `Espejo espectral alrededor de 22.05 kHz (r = ${r})`,
  ],
  [
    /^DSD\/SACD noise-shaping profile in (.+)$/,
    (_, band) => `Perfil de noise-shaping DSD/SACD en ${band}`,
  ],
  [
    /^Side channel \(L-R\) collapse: ([\d.]+ dB)(?:, cut-off delta (\d+ Hz))?$/,
    (_, drop, delta) => `Colapso del canal Side (L-R): ${drop}${delta ? `, delta de corte ${delta}` : ""}`,
  ],
  [
    /^Inter-channel stereo coupling \(MSC ([\d.]+) -> ([\d.]+), IPD lock (\d+%)\)$/,
    (_, lo, hi, ipd) => `Acoplamiento estéreo intercanal (MSC ${lo} -> ${hi}, bloqueo IPD ${ipd})`,
  ],
  [
    /^Instantaneous cut-off jitter: IQR (\d+ Hz)$/,
    (_, iqr) => `Oscilación de corte instantáneo: IQR ${iqr}`,
  ],
  [
    /^MDCT spectral holes in (\d+%) of the frames$/,
    (_, pct) => `Huecos espectrales MDCT en el ${pct} de las tramas`,
  ],
  [
    /^20\.00 kHz shelf \((\d+ dB)\): inconclusive \(consistent with libopus or mastering low-pass\)$/,
    (_, drop) => `Escalón en 20.00 kHz (${drop}): no concluyente (compatible con libopus o paso bajo de masterización)`,
  ],
  [
    /^20\.00 kHz cliff \((\d+ dB)\): steep codec low-pass shelf$/,
    (_, drop) => `Caída en 20.00 kHz (${drop}): escalón abrupto de paso bajo de códec`,
  ],
  [
    /^20\.00 kHz cliff \((\d+ dB)\): libopus fullband signature$/,
    (_, drop) => `Caída en 20.00 kHz (${drop}): firma de libopus fullband`,
  ],
  [
    /^20\.00 kHz cliff \((\d+ dB)\): steep codec low-pass shelf \(consistent with fullband Opus\/high-rate codec\)$/,
    (_, drop) => `Caída en 20.00 kHz (${drop}): escalón abrupto de paso bajo de códec (compatible con Opus fullband o códec de alto bitrate)`,
  ],
  [
    /^Intermittent sfb21 MDCT islands: ([\d.]+ dB) P90-P10 gap$/,
    (_, gap) => `Islas MDCT sfb21 intermitentes: brecha P90-P10 de ${gap}`,
  ],
  [
    /^Harmonic exciter \/ SBR signature: r = ([\d.]+), ([\d.]+ dB) notch$/,
    (_, r, notch) => `Firma de excitador armónico / SBR: r = ${r}, muesca de ${notch}`,
  ],
  [
    /^Seamless QMF subband replication \(HE-AAC SBR\): r = ([\d.]+), Z = ([\d.]+ sigma)$/,
    (_, r, z) => `Replicación continua de subbandas QMF (HE-AAC SBR): r = ${r}, Z = ${z}`,
  ],
  [
    /^Upper-band psychoacoustic modulation \(>20 kHz\): ([\d.]+ dB) median drop, ([\d.]+ dB) P95-P05 spread$/,
    (_, drop, spread) => `Modulación psicoacústica en banda superior (>20 kHz): caída mediana ${drop}, amplitud P95-P05 ${spread}`,
  ],
  [
    /^Lapped transform quantization lattice \(([^)]+)\): Z = ([\d.]+ sigma)$/,
    (_, fam, z) => `Rejilla de cuantización en transformada solapada (${fam}): Z = ${z}`,
  ],
  [
    /^Neural vocoder synthesis comb \(([\d.]+ Hz), Z = ([\d.]+ sigma), phase coherence \+([\d.]+)\)$/,
    (_, sp, z, ph) => `Peine de síntesis de vocoder neuronal (${sp}, Z = ${z}, coherencia de fase +${ph})`,
  ],
  [
    /^Neural audio codec harmonic comb \(([\d.]+ Hz), Z = ([\d.]+ sigma)\)$/,
    (_, sp, z) => `Peine armónico de códec de audio neuronal (${sp}, Z = ${z})`,
  ],
  [
    /^Time-domain spectral folding BWE around ([\d.]+ kHz) \(r = ([\d.]+), Z = ([\d.]+ sigma)\)$/,
    (_, piv, r, z) => `Plegado espectral BWE en dominio temporal alrededor de ${piv} (r = ${r}, Z = ${z})`,
  ],
  [
    /^Sub-ceiling spectral mirroring around ([\d.]+ kHz) \(r = ([\d.]+), Z = ([\d.]+ sigma); studio effect on acoustic roll-off\)$/,
    (_, piv, r, z) => `Reflexión espectral bajo el techo alrededor de ${piv} (r = ${r}, Z = ${z}; efecto de estudio en caída acústica)`,
  ],
  [
    /^(Lower-bit-depth content|16-bit content) zero-padded into a (\d+)-bit container$/,
    (_, src, bits) => `${src.startsWith("Lower") ? "Contenido de menor profundidad" : "Contenido de 16 bits"} rellenado con ceros en un contenedor de ${bits} bits`,
  ],
  [
    /^(\d+)-bit quantisation comb: (.+)$/,
    (_, bits, detail) => `Peine de cuantización de ${bits} bits: ${translateCombDetailEs(detail)}`,
  ],
  [
    /^16-bit grid with boundary micro-dither in (\d+)-bit \(interior LSB8 occupancy ([^%]+%)\)$/,
    (_, bits, occ) => `Rejilla de 16 bits con micro-dither de frontera en ${bits} bits (ocupación interior LSB8 ${occ})`,
  ],
  [
    /^Noise-shaped 16-bit dither floor in (\d+)-bit \(([^,]+), \+([\d.]+ dB) rise\)$/,
    (_, bits, floor, rise) => `Piso de dither de 16 bits con noise-shaping en ${bits} bits (${floor === "elevated" ? "elevado" : floor}, subida +${rise})`,
  ],
  [
    /^Multi-family corroboration \((\d+) families: (.+)\)$/,
    (_, n, list) => `Corroboración multifamilia (${n} familias: ${list})`,
  ],
  [
    /^Not supported by container \(([^)]+)\)$/,
    (_, fmt) => `No soportado por el contenedor (${fmt})`,
  ],
];

const SPEC_MARKER_REGEX_ES = [
  [/^Source Nyquist cut-off ([\d.]+ kHz)$/, (_, hz) => `Corte Nyquist de origen ${hz}`],
  [/^Codec cut-off ([\d.]+ kHz)$/, (_, hz) => `Corte de códec ${hz}`],
  [/^Brickwall ([\d.]+ kHz)(.*)$/, (_, hz, tail) => `Muro ${hz}${tail}`],
  [/^HE-AAC SBR replication$/, () => "Replicación HE-AAC SBR"],
  [/^20\.0 kHz shelf \(([^,]+), inconclusive\)$/, (_, drop) => `Escalón 20.0 kHz (${drop}, no concluyente)`],
  [/^20\.0 kHz shelf \(inconclusive\)$/, () => "Escalón 20.0 kHz (no concluyente)"],
  [/^20\.0 kHz shelf \(([^)]+)\)$/, (_, drop) => `Escalón 20.0 kHz (${drop})`],
  [/^20\.0 kHz codec shelf$/, () => "Escalón de códec 20.0 kHz"],
  [/^Neural comb (\d+ Hz)(.*)$/, (_, hz, tail) => `Peine neuronal ${hz}${tail}`],
  [/^Spectral folding pivot ([\d.]+ kHz)$/, (_, hz) => `Pivote plegado espectral ${hz}`],
  [/^Inflated (\d+)-bit container \(16-bit core\)$/, (_, bits) => `Contenedor ${bits} bits inflado (núcleo 16 bits)`],
  [/^DSD noise shaping$/, () => "Noise-shaping DSD"],
  [/^Ceiling ([\d.]+ kHz) \(below 22\.05 kHz CD limit\)$/, (_, hz) => `Techo ${hz} (bajo límite CD 22.05 kHz)`],
  [/^Ceiling ([\d.]+ kHz) \(no ultrasonic content\)$/, (_, hz) => `Techo ${hz} (sin ultrasónicos)`],
  [/^CD Nyquist \(22\.05 kHz\)$/, () => "Nyquist CD (22.05 kHz)"],
  [/^Low spectral ceiling \(([\d.]+ kHz)\)$/, (_, hz) => `Techo espectral bajo (${hz})`],
];

export function translateSpecMarkerLabel(lang, label) {
  const s = String(label ?? "");
  if (!s || normalizeLang(lang) !== "es") return s;
  for (const [re, fmt] of SPEC_MARKER_REGEX_ES) {
    const m = s.match(re);
    if (m) return fmt(...m);
  }
  return s;
}

export function translateCoreEvidence(lang, text) {
  const s = String(text ?? "");
  if (!s || normalizeLang(lang) !== "es") return s;
  if (EXACT_CORE_ES[s]) return EXACT_CORE_ES[s];
  for (const [re, fmt] of CORE_REGEX_ES) {
    const m = s.match(re);
    if (m) return fmt(...m);
  }
  return s;
}
