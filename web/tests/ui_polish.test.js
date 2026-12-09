// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Structural regression tests for Web demo polish (R5) and Desktop track select mode (R3).

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(__dirname, '..');
const repoRoot = path.resolve(webDir, '..');
const uiV3Dir = path.join(repoRoot, 'crates', 'flac-verifier-desktop', 'ui_v3');

function readText(filePath) {
  return fs.readFileSync(filePath, 'utf8');
}

function extractElementOuterHtmlById(html, id) {
  const idIdx = html.indexOf(`id="${id}"`);
  assert.notEqual(idIdx, -1, `Expected id="${id}" in HTML`);
  const start = html.lastIndexOf('<div', idIdx);
  assert.notEqual(start, -1, `Expected <div for id="${id}" in HTML`);
  let depth = 0;
  let pos = start;
  while (pos < html.length) {
    const nextOpen = html.indexOf('<div', pos);
    const nextClose = html.indexOf('</div>', pos);
    assert.notEqual(nextClose, -1, `Unclosed <div> for #${id}`);
    if (nextOpen !== -1 && nextOpen < nextClose) {
      depth += 1;
      pos = nextOpen + 4;
    } else {
      depth -= 1;
      pos = nextClose + 6;
      if (depth === 0) {
        return html.slice(start, pos);
      }
    }
  }
  throw new Error(`Could not locate closing tag for #${id}`);
}

test('web/sw.js bumps BRAND_REV to v8 and includes ./i18n.js in SHELL_ASSETS', () => {
  const sw = readText(path.join(webDir, 'sw.js'));
  assert.match(sw, /const BRAND_REV = 'v8';/);
  assert.equal(sw.includes("'./i18n.js'"), true, 'web/sw.js must pre-cache ./i18n.js');
});

test('web/index.html places #try-demo inside #dropzone with zero U+2014 em dashes', () => {
  const html = readText(path.join(webDir, 'index.html'));
  assert.equal(html.includes('\u2014'), false, 'web/index.html must contain zero U+2014 em dashes');

  const dropzoneHtml = extractElementOuterHtmlById(html, 'dropzone');
  assert.equal(
    dropzoneHtml.includes('id="try-demo"'),
    true,
    '#try-demo must be placed inside #dropzone',
  );
  assert.equal(
    dropzoneHtml.includes('1-click Lossless vs MP3 320k comparison'),
    true,
    '#dropzone should include the 1-click demo subtitle',
  );
  assert.equal(
    html.includes('id="mode"') || html.includes('value="center"') || html.includes('value="seconds"'),
    false,
    'web/index.html must not expose legacy center/seconds mode selectors (full-track only)',
  );
});

test('web/app.js renders Verdict Hero Card and Spectrogram before Forensic Evidence and Telemetry', () => {
  const appJs = readText(path.join(webDir, 'app.js'));
  assert.equal(appJs.includes('\u2014'), false, 'web/app.js must contain zero U+2014 em dashes');

  const fnStart = appJs.indexOf('function renderInspector()');
  assert.notEqual(fnStart, -1, 'renderInspector() not found in web/app.js');
  const body = appJs.slice(fnStart);

  const heroIdx = body.indexOf("hero.className = 'verdict-card'");
  const specIdx = body.indexOf("specSection.className = 'spec-section'");
  const evidenceIdx = body.indexOf("evTitle.textContent = t(state.lang, 'inspector.evidence')");
  const telemetryIdx = body.indexOf("telTitle.textContent = t(state.lang, 'inspector.telemetry')");
  const caveatIdx = body.indexOf("caveat.className = 'axis-callout'");

  assert.ok(heroIdx > 0, 'Verdict Hero Card missing in renderInspector()');
  assert.ok(specIdx > heroIdx, 'Spectrogram must be rendered after Verdict Hero Card');
  assert.ok(evidenceIdx > specIdx, 'Forensic Evidence must be rendered after Spectrogram');
  assert.ok(telemetryIdx > evidenceIdx, 'Telemetry must be rendered after Forensic Evidence');
  assert.ok(caveatIdx > telemetryIdx, '2-axis caveat note must be rendered after Telemetry');
});

test('web/style.css has zero U+2014 and desktop ui_v3 includes trackSelectMode UI without U+2014 in new R3 sections', () => {
  const webCss = readText(path.join(webDir, 'style.css'));
  assert.equal(webCss.includes('\u2014'), false, 'web/style.css must contain zero U+2014 em dashes');

  const uiHtml = readText(path.join(uiV3Dir, 'index.html'));
  const uiAppJs = readText(path.join(uiV3Dir, 'app.js'));
  const uiI18nJs = readText(path.join(uiV3Dir, 'i18n.js'));
  const uiCss = readText(path.join(uiV3Dir, 'styles.css'));

  const tracksSelectBar = extractElementOuterHtmlById(uiHtml, 'tracks-select-bar');
  assert.equal(
    tracksSelectBar.includes('id="btn-sel-tracks-done"'),
    true,
    'ui_v3/index.html must include #btn-sel-tracks-done inside #tracks-select-bar',
  );
  assert.equal(
    tracksSelectBar.includes('\u2014'),
    false,
    'ui_v3/index.html #tracks-select-bar must contain zero U+2014 em dashes',
  );
  assert.equal(
    uiI18nJs.includes('Select multiple tracks') && uiAppJs.includes('ctx.selectMultipleTracks'),
    true,
    'ui_v3/i18n.js must include "Select multiple tracks" and ui_v3/app.js must reference ctx.selectMultipleTracks',
  );
  assert.equal(
    uiAppJs.includes('trackSelectMode'),
    true,
    'ui_v3/app.js must include trackSelectMode state/handling',
  );

  const enterIdx = uiAppJs.indexOf('function enterTrackSelectMode');
  const exitIdx = uiAppJs.indexOf('function exitTrackSelectMode');
  assert.ok(enterIdx !== -1 && exitIdx > enterIdx, 'enterTrackSelectMode/exitTrackSelectMode must exist');
  const r3HelperSlice = uiAppJs.slice(enterIdx, exitIdx + 200);
  assert.equal(
    r3HelperSlice.includes('\u2014'),
    false,
    'ui_v3/app.js R3 trackSelectMode helpers must contain zero U+2014 em dashes',
  );
  assert.equal(
    uiCss.includes('.btn-secondary:disabled'),
    true,
    'ui_v3/styles.css must include disabled secondary button styling for track select mode',
  );
});
