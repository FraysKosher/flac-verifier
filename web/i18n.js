// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Client-side EN / ES i18n dictionary and deterministic presentation translators.
// Zero DSP, scoring, or threshold logic; Engine 18.0 protocol keys stay untouched.

export const SUPPORTED_LANGS = ['en', 'es'];
export const DEFAULT_LANG = 'en';
export const LANG_STORAGE_KEY = 'fv_lang';

const EN = {
  'doc.title': 'FLAC Verifier - Free Online Fake FLAC Detector & Lossless Audio Checker',

  'topbar.brandVer': 'v4.4.0 · Engine 18.0 · Rust/WASM',
  'topbar.chooseFolder': 'Choose folder',
  'topbar.chooseFiles': 'Choose files',
  'topbar.analyze': 'Analyze',
  'topbar.stop': 'Stop',
  'topbar.desktopLink': 'Desktop v4.4.0',
  'topbar.desktopLinkTitle': 'Download FLAC Verifier v4.4.0 Desktop App (Windows, macOS, Linux)',
  'topbar.langAria': 'Language',
  'topbar.themeAria': 'Toggle theme',

  'status.idle': 'Idle',
  'status.loading': 'Loading engine…',
  'status.analyzing': 'Analyzing',
  'status.stopped': 'Stopped',

  'rail.analysis': 'Analysis',
  'rail.workers': 'Workers',
  'rail.workerOne': '{n} worker',
  'rail.workerMany': '{n} workers',
  'rail.ignoreCache': 'Ignore cache',
  'rail.engineKicker': 'Forensic Engine 18.0 · Rust/WASM',
  'rail.specMd5': 'STREAMINFO MD5 check',
  'rail.specCodecs': 'MP3 · AAC · Opus · WMA · AC-3',
  'rail.specAi': 'AI / neural upscale detection',
  'rail.specHires': 'Hi-Res 96/192 kHz & 24/32-bit LSB',
  'rail.specLocal': '100% local Rust/WASM SIMD128',
  'rail.desktopTitle': 'Desktop Studio v4.4.0',
  'rail.desktopSub': 'Windows, macOS & Linux · SQLite library, PDF reports & interactive Canvas spectrograms.',
  'rail.source': 'GitHub Source',

  'drop.heading': 'Quick Drop',
  'drop.subheading': 'Drop a lossless album folder or individual audio tracks to audit authenticity locally in your browser.',
  'drop.zoneAria': 'Drop a lossless audio folder or click to choose files',
  'drop.title': 'Drop a lossless folder or audio files here',
  'drop.sub': 'Runs v4.4.0 · Engine 18.0 locally via Rust/WASM SIMD128 · Supports FLAC, WAV, AIFF, ALAC (.m4a), WavPack (.wv)',
  'drop.chooseFolder': 'Choose folder',
  'drop.chooseFiles': 'Choose audio files',
  'drop.tryDemo': 'Try an example',
  'drop.loadingDemo': 'Loading demo tracks...',
  'drop.demoSub': '1-click Lossless vs MP3 320k comparison · 12s CC0 audio · runs locally in WASM',

  'seo.title': 'Free Online Fake FLAC Detector & Lossless Audio Verifier',
  'seo.lead': 'Check whether your FLAC, WAV, AIFF, ALAC, or WavPack files are <strong>genuinely lossless</strong> or lossy transcodes (MP3 128-320k fullband, AAC, Vorbis, Opus, WMA, AC-3, Musepack, HE-AAC SBR), AI/neural upscales, upsampled 96/192&nbsp;kHz Hi-Res, or fake 16-in-24/32-bit containers. Runs <strong>Engine 18.0</strong> 100% locally in your browser via WebAssembly - nothing is uploaded.',
  'seo.faq1Q': 'How does it catch fullband MP3 320, Opus, AAC, or AI upscales?',
  'seo.faq1A': 'Beyond frequency cut-offs, FLAC Verifier runs orthogonal lapped-transform lattice inversion (<code>PQMF-576</code>, <code>MDCT-1024</code>, <code>MDCT-2048</code>, <code>CELT-960</code>, <code>MDCT-512</code>, <code>PQMF-32</code>), seamless QMF SBR, 24-bit algebraic LSB/dither checks, and neural vocoder / 2D spectral-folding detectors - plus album-level coherence and <code>STREAMINFO MD5</code> integrity.',
  'seo.faq2Q': 'How does it handle acoustic recordings, vinyl rips, and Hi-Res 96/192 kHz?',
  'seo.faq2A': 'Acoustic, classical, vintage tape, and genuine analogue/DSD Hi-Res masters have dedicated exemptions and continuous roll-off modeling so warm mixes are not confused with lossy codecs, while lossless 44.1/48&nbsp;kHz masters upscaled into 96&nbsp;kHz are attributed honestly without false MP3 labels.',
  'seo.faq3Q': 'What is the difference between Stream Integrity (MD5) and Origin Analysis?',
  'seo.faq3A': '<code>STREAMINFO MD5</code> checks whether the decoded audio matches the checksum stored when the FLAC file was encoded: a match proves the FLAC container is uncorrupted, even if the source audio came from an MP3 or lossy transcode. Origin Analysis inspects spectral and transform-lattice evidence to detect lossy or upscaled masters; a valid MD5 proves stream integrity rather than lossless provenance, and no detected artifacts is not absolute proof against every transparent lossy master.',
  'seo.faq4Q': 'Scanning a large library or need PDF reports?',
  'seo.faq4A': 'Download the free, open-source <a href="https://github.com/FraysKosher/flac-verifier/releases/latest" target="_blank" rel="noopener">FLAC Verifier v4.4.0 Desktop App</a> for Windows, macOS Universal, and Linux (plus multi-OS CLI) with a persistent SQLite library, offline covers, interactive Lightbox spectrograms, and per-album pure-Rust PDF reports.',
  'seo.guidesLabel': 'Guides:',

  'results.saveAlbumDiag': 'Save Album Diagnostic JSON',
  'results.reportAlbumIssue': 'Report Album Issue...',
  'results.empty': 'No results',

  'demo.calloutText': 'Demo comparison: both tracks pass STREAMINFO MD5 integrity (identical lossless container check), while only <code>demo_mp3_320_transcode.flac</code> triggers <strong>PROBABLE UPSCALE</strong> due to PQMF-576 (MP3) lattice quantization and a 20 kHz shelf.',
  'demo.ctaOwn': 'Analyze your own file',
  'demo.ctaDesktop': 'Download Desktop for full library',

  'filter.all': 'All',
  'filter.flagged': 'Flagged',
  'filter.suspicious': 'Suspicious',
  'filter.errors': 'Errors',

  'table.album': 'Album',
  'table.track': 'Track',
  'table.verdict': 'Verdict',
  'table.score': 'Score',
  'table.issues': 'Issues',

  'verdict.genuineLossless': 'GENUINE LOSSLESS',
  'verdict.probablyLossless': 'PROBABLY LOSSLESS',
  'verdict.suspicious': 'SUSPICIOUS',
  'verdict.probableUpscale': 'PROBABLE UPSCALE',
  'verdict.corruptMd5': 'CORRUPT MD5',
  'verdict.indeterminate': 'INDETERMINATE',
  'verdict.error': 'ERROR',
  'verdictTip.probablyLossless': 'Pass (not a warning): clean lossless audio with a warm or darker mix, natural roll-off, or verified by album coherence.',

  'axis.originTitle': 'Origin Analysis',
  'axis.integrityTitle': 'Stream Integrity (MD5)',
  'axis.originClean': 'No lossy evidence detected',
  'axis.originUpscale': 'Lossy or upscale evidence detected',
  'axis.originSuspicious': 'Review recommended',
  'axis.originInconclusive': 'Inconclusive',
  'axis.md5Match': 'Verified (MD5 match)',
  'axis.md5Mismatch': 'Corrupt (MD5 mismatch)',
  'axis.md5Absent': 'Not embedded (no MD5)',
  'axis.md5Unverifiable': 'Not verifiable at bit depth',
  'axis.md5NotSupported': 'Not supported by container',
  'axis.baseCaveat': 'A valid MD5 proves stream integrity rather than lossless provenance; no detected artifacts does not constitute absolute proof against every transparent lossy master.',
  'axis.contrastCaveat': 'Stream integrity is intact (MD5 verified), meaning the FLAC container is uncorrupted, while origin analysis detected lossy or upscaled evidence inside.',

  'inspector.originAxis': 'Origin Analysis',
  'inspector.streamIntegrity': 'Stream Integrity (MD5)',
  'inspector.depth': 'Depth',
  'inspector.rate': 'Rate',
  'inspector.channels': 'Channels',
  'inspector.dr': 'DR (peak/RMS)',
  'inspector.drTitle': 'Windowed mono peak-to-RMS crest factor (loudest 20% of 3 s blocks; informational, differs from TT-DR / EBU R128 LRA)',
  'inspector.container': 'Container',
  'inspector.spectrogramAria': 'Spectrogram',
  'inspector.dbTo': 'to',
  'inspector.noSpectrogram': 'No spectrogram',
  'inspector.evidence': 'Forensic Evidence',
  'inspector.evidenceHelp': 'Combines STREAMINFO MD5 integrity, bit-depth analysis, spectral modeling, and codec lattices (not just a simple kHz cutoff). Authentic masters can still include individual tracks with studio filters or band-limited stems.',
  'inspector.truncatedNote': 'This file ended before reaching the total samples declared in STREAMINFO. Players and tools such as Spek or FFmpeg often still open truncated FLAC files by tolerating early EOF. Verify stream integrity with \'flac -t\' or foobar2000\'s Verify Integrity.',
  'inspector.telemetry': 'Telemetry',
  'inspector.copyDiag': 'Copy Diagnostic JSON',
  'inspector.reportIssue': 'Report Verdict Issue...',
  'inspector.emptyIndeterminate': 'Indeterminate: insufficient analyzable audio to issue a verdict.',
  'inspector.emptyFailed': 'Track could not be verified.',
  'inspector.emptyClean': 'No anomalies detected',

  'telemetry.ceiling': 'Ceiling',
  'telemetry.cutoff': 'Cut-off',
  'telemetry.lsb': 'LSB',
  'telemetry.clipping': 'Clipping',
  'telemetry.coherence': 'Coherence',
  'telemetry.encoder': 'Encoder',
  'telemetry.notAnalyzed': 'not analyzed',
  'telemetry.mono': 'Mono',
  'telemetry.stereo': 'Stereo',
  'telemetry.channelsUnit': 'ch',
  'telemetry.bitUnit': 'bit',
  'telemetry.bitsUnit': 'bits',
  'telemetry.nyqAbbr': 'Nyq',
  'telemetry.cutoffNone': 'no cut-off',
  'telemetry.cutoffNearNyquist': 'near Nyquist (inconclusive)',
  'telemetry.cutoffFar': 'artificial cut-off',
  'telemetry.cutoffGeneric': 'cut-off',
  'telemetry.cutoffDsd': 'DSD/SACD passband',
  'telemetry.cutoffNatural': 'natural analogue roll-off',
  'telemetry.cutoffSourceNyquist': 'source Nyquist limit',
  'telemetry.lsbNotApplicable': 'not applicable',
  'telemetry.lsbIndeterminate': 'indeterminate (insufficient signal)',
  'telemetry.lsbActive': 'active',
  'telemetry.lsbPartial': 'partial',
  'telemetry.lsbEmpty': 'empty',
  'telemetry.clippingRuns': '{runs} run(s) at full scale',
  'telemetry.clippingNone': 'no clipping',
  'telemetry.md5Verified': 'verified',
  'telemetry.md5Mismatch': 'mismatch',
  'telemetry.md5Absent': 'absent',
  'telemetry.md5Unverifiable': 'unverifiable',
  'telemetry.md5NotSupported': 'not supported',
  'telemetry.coherenceRescued': 'Verified by album coherence',
  'telemetry.coherenceHires': 'Flagged by Hi-Res album quorum',
  'telemetry.coherenceLossy': 'Flagged by lossy album quorum',
  'telemetry.coherenceApplied': 'Applied',

  'modal.titleTrack': 'Report Verdict Issue',
  'modal.titleAlbum': 'Report Album Issue',
  'modal.close': 'Close',
  'modal.privacyNotice': 'Sanitized forensic telemetry only: no audio files or local drive paths included.',
  'modal.step1TitleTrack': 'Copy Track Diagnostic JSON',
  'modal.step1DescPrefilled': 'The GitHub form will auto-fill this track JSON. You can also copy it now as a backup.',
  'modal.step1DescCap': 'This track JSON exceeds the URL prefill cap. Copy it now so you can paste it into the GitHub form.',
  'modal.step1BtnTrack': 'Copy Diagnostic JSON',
  'modal.step1TitleAlbum': 'Save Album Diagnostic JSON',
  'modal.step1DescAlbum': 'Download "{filename}" and drag and drop it directly into the GitHub issue.',
  'modal.step1BtnAlbum': 'Save Album Diagnostic JSON',
  'modal.statusDownloaded': 'Downloaded {filename}',
  'modal.statusCopied': 'Copied to clipboard',
  'modal.step2Title': 'Optional: attach visual context',
  'modal.step2Desc': 'Attaching a PDF report or a screenshot of the spectrogram helps verify visual roll-offs and spectral shelves alongside the JSON metrics. Never upload copyrighted .flac files.',
  'modal.step3Title': 'Submit on GitHub Issue Form',
  'modal.step3DescAlbum': 'Opens the pre-filled GitHub Issue Form. Drag and drop "{filename}" into the form.',
  'modal.step3DescPrefilled': 'Copies Track Diagnostic JSON to your clipboard as backup and opens the pre-filled GitHub Issue Form.',
  'modal.step3DescManual': 'Copies Track Diagnostic JSON to your clipboard and opens the GitHub Issue Form so you can paste it.',
  'modal.openGithub': 'Open GitHub Issue Form',
  'modal.privateFoot': 'No GitHub account or prefer private reporting? Email your diagnostic JSON to <strong>flac-verifier@pm.me</strong>.',
  'modal.copyEmail': 'Copy email',
  'modal.done': 'Done',

  'toast.downloaded': 'Downloaded {filename}',
  'toast.albumDiagFailed': 'Album Diagnostic export failed: {msg}',
  'toast.copiedEmail': 'Copied flac-verifier@pm.me',
  'toast.copyEmailFailed': 'Could not copy email',
  'toast.buildDiagFailed': 'Could not build diagnostic JSON',
  'toast.copiedTrackDiag': 'Copied sanitized Track Diagnostic JSON',
  'toast.copyDiagFailed': 'Could not copy Diagnostic JSON',
  'toast.diagFailed': 'Diagnostic JSON failed: {msg}',
  'toast.openedGithub': 'Opened GitHub Issue Form in a new tab',
  'toast.copiedAndOpenedGithub': 'Diagnostic JSON copied and GitHub Issue Form opened',
  'toast.diagExportFailed': 'Diagnostic export failed: {msg}',

  'error.noFlacFiles': 'No supported audio files found. Choose a folder or .flac, .wav, .aif, .aiff, .m4a, or .wv files.',
  'error.demoLoadFailed': 'Could not load the demo tracks ({msg}). If you are offline, choose your own local FLAC files.',
  'error.dropReadFailed': 'Could not read the dropped items: {msg}. Try Choose folder.',
  'error.simdUnsupported': 'Your browser does not support WebAssembly SIMD128, which is required by FLAC Verifier Web (v4.4.0 · Engine 18.0). Update to a modern Chrome, Edge, Firefox, or Safari release, or download the native Desktop app from GitHub Releases.',
};

const ES = {
  'doc.title': 'FLAC Verifier - Detector Online Gratuito de FLAC Falsos y Verificador Lossless',

  'topbar.brandVer': 'v4.4.0 · Engine 18.0 · Rust/WASM',
  'topbar.chooseFolder': 'Elegir carpeta',
  'topbar.chooseFiles': 'Elegir archivos',
  'topbar.analyze': 'Analizar',
  'topbar.stop': 'Detener',
  'topbar.desktopLink': 'Desktop v4.4.0',
  'topbar.desktopLinkTitle': 'Descargar la app Desktop FLAC Verifier v4.4.0 (Windows, macOS, Linux)',
  'topbar.langAria': 'Idioma',
  'topbar.themeAria': 'Cambiar tema',

  'status.idle': 'En espera',
  'status.loading': 'Cargando motor…',
  'status.analyzing': 'Analizando',
  'status.stopped': 'Detenido',

  'rail.analysis': 'Análisis',
  'rail.workers': 'Hilos',
  'rail.workerOne': '{n} hilo',
  'rail.workerMany': '{n} hilos',
  'rail.ignoreCache': 'Ignorar caché',
  'rail.engineKicker': 'Motor Forense 18.0 · Rust/WASM',
  'rail.specMd5': 'Comprobación STREAMINFO MD5',
  'rail.specCodecs': 'MP3 · AAC · Opus · WMA · AC-3',
  'rail.specAi': 'Detección de escalado por IA / neuronal',
  'rail.specHires': 'Hi-Res 96/192 kHz y LSB 24/32 bits',
  'rail.specLocal': '100% local en Rust/WASM SIMD128',
  'rail.desktopTitle': 'Desktop Studio v4.4.0',
  'rail.desktopSub': 'Windows, macOS y Linux · Biblioteca SQLite, informes PDF y espectrogramas Canvas interactivos.',
  'rail.source': 'Código en GitHub',

  'drop.heading': 'Análisis rápido',
  'drop.subheading': 'Suelta una carpeta de álbum lossless o pistas de audio sueltas para auditar su autenticidad en local desde tu navegador.',
  'drop.zoneAria': 'Suelta una carpeta de audio lossless o haz clic para elegir archivos',
  'drop.title': 'Suelta aquí una carpeta o archivos lossless',
  'drop.sub': 'Ejecuta v4.4.0 · Engine 18.0 en local vía Rust/WASM SIMD128 · Admite FLAC, WAV, AIFF, ALAC (.m4a) y WavPack (.wv)',
  'drop.chooseFolder': 'Elegir carpeta',
  'drop.chooseFiles': 'Elegir archivos de audio',
  'drop.tryDemo': 'Probar un ejemplo',
  'drop.loadingDemo': 'Cargando pistas de demostración...',
  'drop.demoSub': 'Comparación en 1 clic: Lossless vs MP3 320k · audio CC0 de 12 s · ejecución local en WASM',

  'seo.title': 'Detector Online Gratuito de FLAC Falsos y Verificador Lossless',
  'seo.lead': 'Comprueba si tus archivos FLAC, WAV, AIFF, ALAC o WavPack son <strong>lossless auténticos</strong> o transcodificaciones con pérdida (MP3 128-320k fullband, AAC, Vorbis, Opus, WMA, AC-3, Musepack, HE-AAC SBR), escalados con IA/vocoder neuronal, Hi-Res 96/192&nbsp;kHz reescalados o falsos contenedores 16-en-24/32 bits. Ejecuta <strong>Engine 18.0</strong> 100% en local mediante WebAssembly sin subir nada.',
  'seo.faq1Q': '¿Cómo detecta MP3 320 fullband, Opus, AAC o escalados con IA?',
  'seo.faq1A': 'Más allá de los cortes de frecuencia, FLAC Verifier aplica inversión ortogonal de rejillas de transformada solapada (<code>PQMF-576</code>, <code>MDCT-1024</code>, <code>MDCT-2048</code>, <code>CELT-960</code>, <code>MDCT-512</code>, <code>PQMF-32</code>), detección de costuras QMF SBR, auditoría algebraica LSB/dither de 24 bits y detectores de vocoder neuronal / plegado espectral 2D, además de coherencia por álbum e integridad <code>STREAMINFO MD5</code>.',
  'seo.faq2Q': '¿Cómo trata grabaciones acústicas, vinilos y Hi-Res 96/192 kHz?',
  'seo.faq2A': 'Las grabaciones acústicas, música clásica, cintas vintage y másteres Hi-Res analógicos o DSD auténticos cuentan con exenciones dedicadas y modelado continuo de caída espectral para no confundir mezclas cálidas con códecs lossy, mientras que los másteres 44.1/48&nbsp;kHz reescalados limpiamente a 96&nbsp;kHz se atribuyen con honestidad sin falsas etiquetas de MP3.',
  'seo.faq3Q': '¿Qué diferencia hay entre Integridad del flujo (MD5) y Análisis de origen?',
  'seo.faq3A': '<code>STREAMINFO MD5</code> verifica si el audio decodificado coincide con la suma de comprobación guardada al codificar el FLAC: una coincidencia demuestra que el contenedor FLAC no está corrupto, incluso si el audio procede de un MP3 o transcodificación con pérdida. El Análisis de origen inspecciona evidencia espectral y de rejillas de transformada para detectar másteres lossy o reescalados; un MD5 válido prueba integridad del flujo y no procedencia lossless, y la ausencia de artefactos no constituye prueba absoluta frente a todo máster lossy transparente.',
  'seo.faq4Q': '¿Necesitas analizar una biblioteca grande o generar informes PDF?',
  'seo.faq4A': 'Descarga gratis y en código abierto <a href="https://github.com/FraysKosher/flac-verifier/releases/latest" target="_blank" rel="noopener">FLAC Verifier v4.4.0 Desktop App</a> para Windows, macOS Universal y Linux (además de CLI multi-OS) con biblioteca persistente SQLite, carátulas offline, espectrogramas interactivos en Lightbox e informes PDF por álbum generados en Rust puro.',
  'seo.guidesLabel': 'Guías:',

  'results.saveAlbumDiag': 'Guardar JSON diagnóstico del álbum',
  'results.reportAlbumIssue': 'Reportar fallo del álbum...',
  'results.empty': 'Sin resultados',

  'demo.calloutText': 'Comparación de demostración: ambas pistas superan la integridad STREAMINFO MD5 (misma verificación del contenedor lossless), mientras que solo <code>demo_mp3_320_transcode.flac</code> activa <strong>PROBABLE REESCALADO</strong> por cuantización en rejilla PQMF-576 (MP3) y un escalón en 20 kHz.',
  'demo.ctaOwn': 'Analizar tu propio archivo',
  'demo.ctaDesktop': 'Descargar Desktop para biblioteca completa',

  'filter.all': 'Todas',
  'filter.flagged': 'Marcadas',
  'filter.suspicious': 'Sospechosas',
  'filter.errors': 'Errores',

  'table.album': 'Álbum',
  'table.track': 'Pista',
  'table.verdict': 'Veredicto',
  'table.score': 'Puntuación',
  'table.issues': 'Hallazgos',

  'verdict.genuineLossless': 'LOSSLESS GENUINO',
  'verdict.probablyLossless': 'PROBABLEMENTE LOSSLESS',
  'verdict.suspicious': 'SOSPECHOSO',
  'verdict.probableUpscale': 'PROBABLE REESCALADO',
  'verdict.corruptMd5': 'MD5 CORRUPTO',
  'verdict.indeterminate': 'INDETERMINADO',
  'verdict.error': 'ERROR',
  'verdictTip.probablyLossless': 'Aprobado (no es una alerta): audio lossless limpio con mezcla cálida u oscura, techo natural más bajo o respaldado por coherencia de álbum.',

  'axis.originTitle': 'Análisis de origen',
  'axis.integrityTitle': 'Integridad del flujo (MD5)',
  'axis.originClean': 'Sin evidencia lossy detectada',
  'axis.originUpscale': 'Evidencia lossy o de reescalado detectada',
  'axis.originSuspicious': 'Revisión recomendada',
  'axis.originInconclusive': 'No concluyente',
  'axis.md5Match': 'Verificado (MD5 coincide)',
  'axis.md5Mismatch': 'Corrupto (MD5 no coincide)',
  'axis.md5Absent': 'No incrustado (sin MD5)',
  'axis.md5Unverifiable': 'No verificable en esta profundidad',
  'axis.md5NotSupported': 'No soportado por el contenedor',
  'axis.baseCaveat': 'Un MD5 válido demuestra integridad del flujo, nunca procedencia lossless; no detectar artefactos no constituye prueba absoluta frente a todo máster lossy transparente.',
  'axis.contrastCaveat': 'La integridad del flujo está intacta (MD5 verificado), es decir, el contenedor FLAC no está corrupto, pero el análisis de origen detectó evidencia lossy o de reescalado en su interior.',

  'inspector.originAxis': 'Análisis de origen',
  'inspector.streamIntegrity': 'Integridad del flujo (MD5)',
  'inspector.depth': 'Profundidad',
  'inspector.rate': 'Muestreo',
  'inspector.channels': 'Canales',
  'inspector.dr': 'DR (pico/RMS)',
  'inspector.drTitle': 'Factor de cresta mono pico/RMS por ventanas (20% más fuerte de bloques de 3 s; informativo, difiere de TT-DR / EBU R128 LRA)',
  'inspector.container': 'Contenedor',
  'inspector.spectrogramAria': 'Espectrograma',
  'inspector.dbTo': 'a',
  'inspector.noSpectrogram': 'Sin espectrograma',
  'inspector.evidence': 'Evidencia forense',
  'inspector.evidenceHelp': 'Combina integridad STREAMINFO MD5, análisis de profundidad de bits, modelado espectral y rejillas de códec (no solo un corte simple en kHz). Un máster auténtico puede incluir pistas puntuales con filtros de estudio o stems de banda limitada.',
  'inspector.truncatedNote': 'Este archivo terminó antes de alcanzar el total de muestras declaradas en STREAMINFO. Reproductores o herramientas como Spek o FFmpeg suelen abrirlo igual al tolerar cortes finales. Verifica su integridad con \'flac -t\' o Verify Integrity en foobar2000.',
  'inspector.telemetry': 'Telemetría',
  'inspector.copyDiag': 'Copiar JSON diagnóstico',
  'inspector.reportIssue': 'Reportar veredicto...',
  'inspector.emptyIndeterminate': 'Indeterminado: audio analizable insuficiente para emitir un veredicto.',
  'inspector.emptyFailed': 'No se pudo verificar la pista.',
  'inspector.emptyClean': 'No se detectaron anomalías',

  'telemetry.ceiling': 'Techo',
  'telemetry.cutoff': 'Corte',
  'telemetry.lsb': 'LSB',
  'telemetry.clipping': 'Clipping',
  'telemetry.coherence': 'Coherencia',
  'telemetry.encoder': 'Codificador',
  'telemetry.notAnalyzed': 'no analizado',
  'telemetry.mono': 'Mono',
  'telemetry.stereo': 'Estéreo',
  'telemetry.channelsUnit': 'can.',
  'telemetry.bitUnit': 'bits',
  'telemetry.bitsUnit': 'bits',
  'telemetry.nyqAbbr': 'Nyq',
  'telemetry.cutoffNone': 'sin corte',
  'telemetry.cutoffNearNyquist': 'cerca de Nyquist (no concluyente)',
  'telemetry.cutoffFar': 'corte artificial',
  'telemetry.cutoffGeneric': 'corte',
  'telemetry.cutoffDsd': 'banda pasante DSD/SACD',
  'telemetry.cutoffNatural': 'caída analógica natural',
  'telemetry.cutoffSourceNyquist': 'límite Nyquist de origen',
  'telemetry.lsbNotApplicable': 'no aplica',
  'telemetry.lsbIndeterminate': 'indeterminado (señal insuficiente)',
  'telemetry.lsbActive': 'activos',
  'telemetry.lsbPartial': 'parciales',
  'telemetry.lsbEmpty': 'vacíos',
  'telemetry.clippingRuns': '{runs} ráfaga(s) a escala completa',
  'telemetry.clippingNone': 'sin clipping',
  'telemetry.md5Verified': 'verificado',
  'telemetry.md5Mismatch': 'no coincide',
  'telemetry.md5Absent': 'ausente',
  'telemetry.md5Unverifiable': 'no verificable',
  'telemetry.md5NotSupported': 'no soportado',
  'telemetry.coherenceRescued': 'Verificado por coherencia de álbum',
  'telemetry.coherenceHires': 'Marcado por quórum Hi-Res de álbum',
  'telemetry.coherenceLossy': 'Marcado por quórum lossy de álbum',
  'telemetry.coherenceApplied': 'Aplicada',

  'modal.titleTrack': 'Reportar fallo de veredicto',
  'modal.titleAlbum': 'Reportar fallo del álbum',
  'modal.close': 'Cerrar',
  'modal.privacyNotice': 'Solo telemetría forense sanitizada: no se incluyen archivos de audio ni rutas locales.',
  'modal.step1TitleTrack': 'Copiar JSON diagnóstico de la pista',
  'modal.step1DescPrefilled': 'El formulario de GitHub rellenará este JSON automáticamente. También puedes copiarlo ahora como respaldo.',
  'modal.step1DescCap': 'El JSON de esta pista supera el límite de prellenado por URL. Cópialo ahora para pegarlo en el formulario de GitHub.',
  'modal.step1BtnTrack': 'Copiar JSON diagnóstico',
  'modal.step1TitleAlbum': 'Guardar JSON diagnóstico del álbum',
  'modal.step1DescAlbum': 'Descarga "{filename}" y arrástralo directamente dentro del issue en GitHub.',
  'modal.step1BtnAlbum': 'Guardar JSON diagnóstico del álbum',
  'modal.statusDownloaded': 'Descargado {filename}',
  'modal.statusCopied': 'Copiado al portapapeles',
  'modal.step2Title': 'Opcional: adjuntar contexto visual',
  'modal.step2Desc': 'Adjuntar un informe PDF o una captura del espectrograma ayuda a verificar caídas visuales y escalones espectrales junto a las métricas JSON. Nunca subas archivos .flac con copyright.',
  'modal.step3Title': 'Enviar en el formulario de GitHub',
  'modal.step3DescAlbum': 'Abre el formulario prellenado en GitHub. Arrastra y suelta "{filename}" dentro del formulario.',
  'modal.step3DescPrefilled': 'Copia el JSON diagnóstico de la pista al portapapeles como respaldo y abre el formulario prellenado en GitHub.',
  'modal.step3DescManual': 'Copia el JSON diagnóstico de la pista al portapapeles y abre el formulario de GitHub para que puedas pegarlo.',
  'modal.openGithub': 'Abrir formulario en GitHub',
  'modal.privateFoot': '¿No tienes cuenta en GitHub o prefieres reportar en privado? Envía tu JSON diagnóstico a <strong>flac-verifier@pm.me</strong>.',
  'modal.copyEmail': 'Copiar correo',
  'modal.done': 'Listo',

  'toast.downloaded': 'Descargado {filename}',
  'toast.albumDiagFailed': 'Error al exportar el diagnóstico del álbum: {msg}',
  'toast.copiedEmail': 'Copiado flac-verifier@pm.me',
  'toast.copyEmailFailed': 'No se pudo copiar el correo',
  'toast.buildDiagFailed': 'No se pudo generar el JSON diagnóstico',
  'toast.copiedTrackDiag': 'JSON diagnóstico de pista sanitizado copiado',
  'toast.copyDiagFailed': 'No se pudo copiar el JSON diagnóstico',
  'toast.diagFailed': 'Error en el JSON diagnóstico: {msg}',
  'toast.openedGithub': 'Formulario de GitHub abierto en una nueva pestaña',
  'toast.copiedAndOpenedGithub': 'JSON diagnóstico copiado y formulario de GitHub abierto',
  'toast.diagExportFailed': 'Error al exportar el diagnóstico: {msg}',

  'error.noFlacFiles': 'No se encontraron archivos de audio compatibles. Elige una carpeta o archivos .flac, .wav, .aif, .aiff, .m4a o .wv.',
  'error.demoLoadFailed': 'No se pudieron cargar las pistas de demostración ({msg}). Si estás sin conexión, elige tus propios archivos FLAC locales.',
  'error.dropReadFailed': 'No se pudieron leer los elementos soltados: {msg}. Prueba con Elegir carpeta.',
  'error.simdUnsupported': 'Tu navegador no admite WebAssembly SIMD128, necesario para FLAC Verifier Web (v4.4.0 · Engine 18.0). Actualiza a una versión moderna de Chrome, Edge, Firefox o Safari, o descarga la app Desktop nativa desde GitHub Releases.',
};

export const DICTIONARIES = { en: EN, es: ES };

export function normalizeLang(raw) {
  const s = String(raw ?? '').trim().toLowerCase();
  if (s === 'es' || s.startsWith('es-') || s.startsWith('es_')) return 'es';
  return DEFAULT_LANG;
}

export function detectInitialLang({ search, storage } = {}) {
  let rawSearch = '';
  try {
    rawSearch = search !== undefined
      ? search
      : (typeof globalThis.location?.search === 'string' ? globalThis.location.search : '');
  } catch {
    rawSearch = '';
  }
  if (rawSearch) {
    try {
      const params = new URLSearchParams(rawSearch);
      const q = params.get('lang');
      if (q && /^(en|es)(?:[-_][a-z]+)?$/i.test(q.trim())) {
        return normalizeLang(q);
      }
    } catch { /* ignore malformed query */ }
  }
  let store = null;
  try {
    store = storage !== undefined
      ? storage
      : (typeof globalThis.localStorage !== 'undefined' ? globalThis.localStorage : null);
  } catch {
    store = null;
  }
  if (store && typeof store.getItem === 'function') {
    try {
      const saved = store.getItem(LANG_STORAGE_KEY);
      if (saved) return normalizeLang(saved);
    } catch { /* storage unavailable */ }
  }
  return DEFAULT_LANG;
}

export function persistLang(lang, storage) {
  const next = normalizeLang(lang);
  let store = null;
  try {
    store = storage !== undefined
      ? storage
      : (typeof globalThis.localStorage !== 'undefined' ? globalThis.localStorage : null);
  } catch {
    store = null;
  }
  if (store && typeof store.setItem === 'function') {
    try {
      store.setItem(LANG_STORAGE_KEY, next);
    } catch { /* storage unavailable */ }
  }
  return next;
}

export function t(lang, key, vars) {
  const l = normalizeLang(lang);
  let out = DICTIONARIES[l]?.[key] ?? DICTIONARIES[DEFAULT_LANG]?.[key] ?? String(key);
  if (vars && typeof vars === 'object') {
    for (const [k, v] of Object.entries(vars)) {
      out = out.replaceAll(`{${k}}`, String(v ?? ''));
    }
  }
  return out;
}

const STATUS_KEYS = {
  idle: 'status.idle',
  loading: 'status.loading',
  analyzing: 'status.analyzing',
  stopped: 'status.stopped',
};

export function translateStatus(lang, statusKey) {
  const key = STATUS_KEYS[statusKey] || STATUS_KEYS.idle;
  return t(lang, key);
}

const VERDICT_KEYS = {
  'GENUINE LOSSLESS': 'verdict.genuineLossless',
  'PROBABLY LOSSLESS': 'verdict.probablyLossless',
  SUSPICIOUS: 'verdict.suspicious',
  'PROBABLE UPSCALE': 'verdict.probableUpscale',
  'CORRUPT MD5': 'verdict.corruptMd5',
  INDETERMINATE: 'verdict.indeterminate',
  ERROR: 'verdict.error',
};

export function translateVerdict(lang, rawLabel) {
  const upper = String(rawLabel || '').toUpperCase();
  const key = VERDICT_KEYS[upper];
  return key ? t(lang, key) : upper;
}

const FILTER_KEYS = {
  all: 'filter.all',
  flagged: 'filter.flagged',
  suspicious: 'filter.suspicious',
  errors: 'filter.errors',
};

export function translateFilter(lang, filterKey) {
  const key = FILTER_KEYS[filterKey];
  return key ? t(lang, key) : String(filterKey);
}

const CUTOFF_KEY_MAP = {
  no_cutoff: 'telemetry.cutoffNone',
  near_nyquist_cutoff: 'telemetry.cutoffNearNyquist',
  far_cutoff: 'telemetry.cutoffFar',
  dsd_passband: 'telemetry.cutoffDsd',
  natural_analogue: 'telemetry.cutoffNatural',
  hires_upscale_cutoff: 'telemetry.cutoffSourceNyquist',
  generic_cutoff: 'telemetry.cutoffGeneric',
};

export function translateCutoffLabel(lang, cutoffKey) {
  const key = CUTOFF_KEY_MAP[cutoffKey] || 'telemetry.cutoffGeneric';
  return t(lang, key);
}

const MD5_SHORT_KEYS = {
  match: 'telemetry.md5Verified',
  mismatch: 'telemetry.md5Mismatch',
  absent: 'telemetry.md5Absent',
  unverifiable: 'telemetry.md5Unverifiable',
  not_supported: 'telemetry.md5NotSupported',
};

export function translateMd5Short(lang, estado) {
  const key = MD5_SHORT_KEYS[estado];
  return key ? t(lang, key) : null;
}

const INTEGRITY_AXIS_KEYS = {
  match: 'axis.md5Match',
  mismatch: 'axis.md5Mismatch',
  absent: 'axis.md5Absent',
  unverifiable: 'axis.md5Unverifiable',
  not_supported: 'axis.md5NotSupported',
};

export function translateIntegrityAxis(lang, estado) {
  const key = INTEGRITY_AXIS_KEYS[estado];
  return key ? t(lang, key) : '-';
}

export function translateOriginAxis(lang, canonicalVerdictLabel) {
  if (canonicalVerdictLabel === 'GENUINE LOSSLESS' || canonicalVerdictLabel === 'PROBABLY LOSSLESS') {
    return t(lang, 'axis.originClean');
  }
  if (canonicalVerdictLabel === 'PROBABLE UPSCALE') {
    return t(lang, 'axis.originUpscale');
  }
  if (canonicalVerdictLabel === 'SUSPICIOUS') {
    return t(lang, 'axis.originSuspicious');
  }
  return t(lang, 'axis.originInconclusive');
}

export function translateAxisCaveat(lang, isContrast) {
  const base = t(lang, 'axis.baseCaveat');
  if (isContrast) {
    return `${t(lang, 'axis.contrastCaveat')} ${base}`;
  }
  return base;
}

const LSB_KEYS = {
  active: 'telemetry.lsbActive',
  partial: 'telemetry.lsbPartial',
  empty: 'telemetry.lsbEmpty',
};

export function translateLsbState(lang, lsbs) {
  const key = LSB_KEYS[lsbs];
  return key ? t(lang, key) : String(lsbs || '');
}

function translateCombDetailEs(detail) {
  let out = detail;
  if (out === 'periodic LSB quantisation grid') {
    return 'rejilla periódica de cuantización LSB';
  }
  out = out
    .replace(/global lattice step ([^,]+) integers/g, 'paso global de rejilla de $1 enteros')
    .replace(/lattice step ([^,]+)/g, 'paso de rejilla $1')
    .replace(/entropy ([^,]+) bits/g, 'entropía de $1 bits')
    .replace(/(\d+)\/256 bins occupied/g, '$1/256 cajones ocupados');
  return out;
}

const EXACT_CORE_ES = {
  'Acoustic/low-HF track validated by album-level master consistency':
    'Pista acústica o de bajas altas frecuencias validada por consistencia de máster del álbum',
  'DSD over PCM (DoP 1.0) stream: 0x05/0xFA framing markers detected in top byte':
    'Flujo DSD sobre PCM (DoP 1.0): marcadores de trama 0x05/0xFA detectados en el byte superior',
  'Stationary harmonic/tonal programme: sustained drone/synth guard active':
    'Programa armónico/tonal estacionario: protección activa para drones o sintetizadores sostenidos',
  'Genuine analogue high-res master: smooth ultrasonic roll-off with a continuous floor':
    'Máster Hi-Res analógico genuino: caída ultrasónica suave con piso de ruido continuo',
  'Dual-mono programme: left and right channels carry the same audio, so stereo separation is not informative':
    'Programa dual-mono: los canales izquierdo y derecho contienen el mismo audio, por lo que la separación estéreo no es informativa',
  'Inconclusive 20.00 kHz shelf: consistent with both a libopus fullband encode and a mastering low-pass filter (no other codec signature found)':
    'Escalón de 20.00 kHz no concluyente: compatible tanto con una codificación libopus fullband como con un filtro paso bajo de masterización (sin otra firma de códec)',
  'Mastering brickwall limiter peaks: 4+ consecutive clipped samples with full-bandwidth content up to Nyquist (loudness mastering observation, not an authenticity defect)':
    'Picos de limitador brickwall de masterización: 4 o más muestras recortadas consecutivas con contenido de ancho de banda completo hasta Nyquist (observación de sonoridad, no un defecto de autenticidad)',
  'Pre-coherence spectral/container observation cleared by lossless album quorum':
    'Observación previa espectral o de contenedor descartada por quórum lossless del álbum',
  'Digital silence: no analyzable audio':
    'Silencio digital: no hay audio analizable',
  'Corrupt MD5':
    'MD5 corrupto',
  'Album consistency check failed. Re-analyze this album.':
    'Falló la comprobación de coherencia del álbum. Vuelve a analizar este álbum.',
  'File took too long to analyze. Re-analyze it, or use the desktop app.':
    'El archivo tardó demasiado en analizarse. Vuelve a analizarlo o utiliza la aplicación de escritorio.',
  'Analysis cancelled':
    'Análisis cancelado',
  'STREAMINFO MD5 verified (match)':
    'STREAMINFO MD5 verificado (coincide)',
  'WavPack MD5 verified (match)':
    'MD5 de WavPack verificado (coincide)',
  'WavPack stream has no MD5 checksum sub-block recorded':
    'El flujo WavPack no tiene sub-bloque de suma MD5 registrado',
  'WavPack MD5 does not match the decoded audio - file corrupt or modified':
    'El MD5 de WavPack no coincide con el audio decodificado - archivo corrupto o modificado',
  'Lossy AAC inside .m4a container (not ALAC lossless)':
    'AAC con pérdida dentro de contenedor .m4a (no es ALAC lossless)',
  'WavPack hybrid lossy stream (missing .wvc correction file)':
    'Flujo híbrido lossy de WavPack (falta archivo de corrección .wvc)',
  'Not a valid FLAC, WAV, AIFF, ALAC, or WavPack signature':
    'No es una firma válida de FLAC, WAV, AIFF, ALAC o WavPack',
  'WavPack DSD streams are not supported (PCM only)':
    'Los flujos WavPack DSD no son compatibles (solo PCM)',
  'Not supported by container (ALAC)':
    'No soportado por el contenedor (ALAC)',
  '32-bit float PCM container: integer bit-depth padding check skipped':
    'Contenedor PCM flotante de 32 bits: comprobación de relleno entero omitida',
  'Analogue high-res roll-off with a continuous ultrasonic floor':
    'Caída Hi-Res analógica con piso ultrasónico continuo',
  'Genuine analogue/archival high-frequency roll-off':
    'Caída analógica o de archivo genuina en altas frecuencias',
  'Stationary harmonic/tonal programme (sustained drone/synth guard)':
    'Programa armónico/tonal estacionario (protección para drones o sintetizadores)',
  'Dual-mono: left and right carry the same programme':
    'Dual-mono: los canales izquierdo y derecho llevan el mismo programa',
  'Clipping: isolated 1-2 sample Gibbs overshoot':
    'Clipping: sobreimpulso de Gibbs aislado de 1-2 muestras',
  'Clipping: 4+ sample mastering limiter plateaus':
    'Clipping: mesetas de limitador de masterización de 4 o más muestras',
  'DoP 1.0 framing markers (0x05/0xFA) detected in top byte':
    'Marcadores de trama DoP 1.0 (0x05/0xFA) detectados en el byte superior',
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
    (_, sr, kind, c, cd) => `Sin contenido ultrasónico para ${kind === 'high-res' ? 'Hi-Res' : 'contenedor'} de ${sr}: el techo espectral es ${c} (por debajo del límite CD de ${cd}, por lo que la banda declarada de ${sr} no está respaldada por contenido)`,
  ],
  [
    /^No verified ultrasonic content for ([\d.]+ kHz) (high-res|container): spectral ceiling sits at ([\d.]+ kHz) \(below the ([\d.]+ kHz) CD limit, so the declared ([\d.]+ kHz) band is not backed by content; no brickwall or lossy codec signature detected\)$/,
    (_, sr, kind, c, cd) => `Sin contenido ultrasónico verificado para ${kind === 'high-res' ? 'Hi-Res' : 'contenedor'} de ${sr}: el techo espectral queda en ${c} (por debajo del límite CD de ${cd}, por lo que la banda declarada de ${sr} no está respaldada; no se detecta muro brickwall ni firma de códec lossy)`,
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
      const srcEs = src.includes('lossy')
        ? 'una fuente lossy de 44.1/48 kHz'
        : 'un máster lossless de 44.1/48 kHz (sin firma de códec lossy detectada)';
      const statsEs = stats.replace('step into silence', 'escalón hacia el silencio');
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
    (_, kind, fc, pct) => `Caída natural de ${kind === 'DSD/SACD transfer' ? 'transferencia DSD/SACD' : 'máster Hi-Res analógico'} genuina: la banda musical termina de forma natural en ${fc} (${pct} de Nyquist)`,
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
    (_, drop, delta) => `Firma joint-stereo lossy (p. ej. MP3/AAC/Vorbis): el canal Side (L-R) colapsa en altas frecuencias (caída Mid-Side ${drop}${delta ? `, delta de corte ${delta}` : ''})`,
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
      const cutEs = cut.startsWith('cut at ')
        ? `recortadas en ${cut.slice(7)}`
        : cut.replace('limited to ', 'limitadas al ').replace(' of Nyquist ', ' de Nyquist ');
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
      const srcEs = src.startsWith('Lower') ? 'Audio de menor profundidad de bits' : 'Audio de 16 bits';
      return `${srcEs} rellenado con ceros dentro de un contenedor de ${bits} bits (los LSB están vacíos: ${frac} de las muestras en la rejilla de 16 bits, ${tz} bits finales en cero; resolución efectiva de ${eff} bits)`;
    },
  ],
  [
    /^(Lower-bit-depth audio|16-bit audio) zero-padded inside a (\d+)-bit container \(the lowest (\d+) bits are always zero across the whole file\)$/,
    (_, src, bits, tz) => {
      const srcEs = src.startsWith('Lower') ? 'Audio de menor profundidad de bits' : 'Audio de 16 bits';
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
      const floorEs = floor === 'elevated' ? 'elevado' : floor;
      return `Piso de dither de 16 bits con noise-shaping dentro de un contenedor de ${bits} bits (piso en reposo 19-21.5 kHz ${floorEs}, subida en banda alta +${rise}, planitud ${flat})`;
    },
  ],
  [
    /^Pre-coherence observation: low spectral ceiling at ([\d.]+ kHz)( \((\d+%) of Nyquist\))? . cleared by lossless album quorum$/,
    (_, c, _grp, pct) => `Observación previa a coherencia: techo espectral bajo en ${c}${pct ? ` (${pct} de Nyquist)` : ''} - descartado por quórum lossless del álbum`,
  ],
  [
    /^Likely 44\.1\/48 kHz master upscaled into high-res by album consistency: borderline ([\d.]+ kHz) ceiling \(([\d.]+ dB) ultrasonic drop\) in a brickwall-upscaled album \(no lossy codec signature detected\)$/,
    (_, c, drop) => `Probable máster 44.1/48 kHz reescalado a Hi-Res por consistencia de álbum: techo límite en ${c} (caída ultrasónica de ${drop}) en un álbum con corte brickwall (sin firma de códec lossy detectada)`,
  ],
  [
    /^Likely (.+) transcode by album consistency: 20\.00 kHz shelf track in a confirmed lossy batch \(upper-band spread ([\d.]+ dB)\)$/,
    (_, fam, sp) => `Probable transcodificación ${fam === '20 kHz lossy codec' ? 'de códec lossy de 20 kHz' : fam === 'neural vocoder/BWE' ? 'de vocoder neuronal/BWE' : fam} por consistencia de álbum: pista con escalón en 20.00 kHz en un lote lossy confirmado (amplitud en banda superior ${sp})`,
  ],
  [
    /^Likely (.+) transcode by album consistency: low-ceiling track in a confirmed lossy batch \(sub-threshold lattice Z = ([\d.]+ sigma)\)$/,
    (_, fam, z) => `Probable transcodificación ${fam === '20 kHz lossy codec' ? 'de códec lossy de 20 kHz' : fam === 'neural vocoder/BWE' ? 'de vocoder neuronal/BWE' : fam} por consistencia de álbum: pista de techo bajo en un lote lossy confirmado (rejilla subumbral Z = ${z})`,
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
    (_, c, pct) => `Techo espectral ${c}${pct ? ` (${pct} de Nyquist)` : ''}`,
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
    (_, drop, delta) => `Colapso del canal Side (L-R): ${drop}${delta ? `, delta de corte ${delta}` : ''}`,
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
    (_, src, bits) => `${src.startsWith('Lower') ? 'Contenido de menor profundidad' : 'Contenido de 16 bits'} rellenado con ceros en un contenedor de ${bits} bits`,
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
    (_, bits, floor, rise) => `Piso de dither de 16 bits con noise-shaping en ${bits} bits (${floor === 'elevated' ? 'elevado' : floor}, subida +${rise})`,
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

export function translateCoreMessage(lang, text) {
  const s = String(text ?? '');
  if (!s || normalizeLang(lang) !== 'es') return s;
  if (EXACT_CORE_ES[s]) return EXACT_CORE_ES[s];
  for (const [re, fmt] of CORE_REGEX_ES) {
    const m = s.match(re);
    if (m) return fmt(...m);
  }
  return s;
}
