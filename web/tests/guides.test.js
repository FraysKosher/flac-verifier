// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
// Structural, technical SEO, link-integrity, and static-assembly tests for web/guides/.

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(__dirname, '..');
const guidesDir = path.join(webDir, 'guides');
const siteDir = path.join(webDir, '_site');

const SITE_ORIGIN = 'https://frayskosher.github.io/flac-verifier';
const EN_FILE = 'how-to-tell-if-a-flac-is-fake.html';
const ES_FILE = 'como-saber-si-un-flac-viene-de-un-mp3.html';
const EN_URL = `${SITE_ORIGIN}/guides/${EN_FILE}`;
const ES_URL = `${SITE_ORIGIN}/guides/${ES_FILE}`;
const SOCIAL_IMAGE_URL = `${SITE_ORIGIN}/social-preview.png`;

const GUIDES = [
  { file: EN_FILE, lang: 'en', ogLocale: 'en_US', canonical: EN_URL },
  { file: ES_FILE, lang: 'es', ogLocale: 'es_ES', canonical: ES_URL },
];

function readText(filePath) {
  return fs.readFileSync(filePath, 'utf8');
}

function parseAttributes(tag) {
  const attrs = {};
  const attrRe = /([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
  for (const match of tag.matchAll(attrRe)) {
    attrs[match[1].toLowerCase()] = match[2] ?? match[3] ?? '';
  }
  return attrs;
}

function findTagAttrs(html, tagName) {
  const results = [];
  const tagRe = new RegExp(`<${tagName}\\b[^>]*>`, 'gi');
  for (const match of html.matchAll(tagRe)) {
    results.push(parseAttributes(match[0]));
  }
  return results;
}

function expandUrlTokens(rawUrl) {
  const cleaned = rawUrl.trim().replace(/^['"]|['"]$/g, '');
  if (!cleaned.includes('${')) {
    return [cleaned];
  }
  const ternaryMatch = cleaned.match(/^(.*)\$\{[^?}]+\?\s*['"]([^'"]+)['"]\s*:\s*['"]([^'"]+)['"]\s*\}(.*)$/);
  assert.ok(ternaryMatch, `Unsupported template URL expression in guide: ${cleaned}`);
  const [, prefix, branchA, branchB, suffix] = ternaryMatch;
  return [`${prefix}${branchA}${suffix}`, `${prefix}${branchB}${suffix}`];
}

function assertLocalTargetExists(target, baseDir, contextLabel) {
  if (
    !target ||
    target.startsWith('http://') ||
    target.startsWith('https://') ||
    target.startsWith('#') ||
    target.startsWith('mailto:') ||
    target.startsWith('data:')
  ) {
    return;
  }
  const withoutFragment = target.split('#')[0].split('?')[0];
  if (!withoutFragment) {
    return;
  }
  const resolved = path.resolve(baseDir, withoutFragment);
  assert.equal(
    resolved === webDir || resolved.startsWith(webDir + path.sep),
    true,
    `${contextLabel}: local target "${target}" escapes web/ (${resolved})`,
  );
  assert.equal(
    fs.existsSync(resolved),
    true,
    `${contextLabel}: local target "${target}" does not exist at ${resolved}`,
  );
}

test('1. both guides exist and guides, sitemap.xml, and .guide-* CSS contain zero U+2014 em dashes', () => {
  for (const guide of GUIDES) {
    const filePath = path.join(guidesDir, guide.file);
    assert.equal(fs.existsSync(filePath), true, `Missing guide file: ${filePath}`);
    const html = readText(filePath);
    assert.equal(html.includes('\u2014'), false, `${guide.file} must contain zero U+2014 em dashes`);
  }

  const sitemap = readText(path.join(webDir, 'sitemap.xml'));
  assert.equal(sitemap.includes('\u2014'), false, 'web/sitemap.xml must contain zero U+2014 em dashes');

  const styleCss = readText(path.join(webDir, 'style.css'));
  const guideCssIdx = styleCss.indexOf('html:has(body.guide-page)');
  assert.notEqual(guideCssIdx, -1, 'Expected .guide-* styles section in web/style.css');
  const guideCssSlice = styleCss.slice(guideCssIdx);
  assert.equal(guideCssSlice.includes('.guide-hero'), true, 'Expected .guide-hero in .guide-* CSS section');
  assert.equal(guideCssSlice.includes('\u2014'), false, '.guide-* section of web/style.css must contain zero U+2014 em dashes');
});

test('2. both guides declare canonical, bilateral hreflang, OpenGraph, and Twitter meta tags', () => {
  for (const guide of GUIDES) {
    const html = readText(path.join(guidesDir, guide.file));
    assert.match(html, new RegExp(`<html\\b[^>]*\\blang="${guide.lang}"`, 'i'), `${guide.file} must set lang="${guide.lang}"`);

    const links = findTagAttrs(html, 'link');
    const canonical = links.find((a) => a.rel === 'canonical');
    assert.equal(canonical?.href, guide.canonical, `${guide.file} canonical mismatch`);

    const alternates = links.filter((a) => a.rel === 'alternate');
    const altEn = alternates.find((a) => a.hreflang === 'en');
    const altEs = alternates.find((a) => a.hreflang === 'es');
    const altDefault = alternates.find((a) => a.hreflang === 'x-default');
    assert.equal(altEn?.href, EN_URL, `${guide.file} hreflang="en" mismatch`);
    assert.equal(altEs?.href, ES_URL, `${guide.file} hreflang="es" mismatch`);
    assert.equal(altDefault?.href, EN_URL, `${guide.file} hreflang="x-default" mismatch`);

    const metas = findTagAttrs(html, 'meta');
    const og = (prop) => metas.find((m) => m.property === prop)?.content;
    const tw = (name) => metas.find((m) => m.name === name)?.content;

    assert.equal(og('og:type'), 'article', `${guide.file} og:type must be article`);
    assert.ok(og('og:title')?.trim(), `${guide.file} missing og:title`);
    assert.ok(og('og:description')?.trim(), `${guide.file} missing og:description`);
    assert.equal(og('og:url'), guide.canonical, `${guide.file} og:url mismatch`);
    assert.equal(og('og:image'), SOCIAL_IMAGE_URL, `${guide.file} og:image mismatch`);
    assert.equal(og('og:locale'), guide.ogLocale, `${guide.file} og:locale mismatch`);

    assert.equal(tw('twitter:card'), 'summary_large_image', `${guide.file} twitter:card mismatch`);
    assert.ok(tw('twitter:title')?.trim(), `${guide.file} missing twitter:title`);
    assert.ok(tw('twitter:description')?.trim(), `${guide.file} missing twitter:description`);
    assert.equal(tw('twitter:image'), SOCIAL_IMAGE_URL, `${guide.file} twitter:image mismatch`);
  }
});

test('3. both guides embed parseable JSON-LD @graph containing Article and non-empty FAQPage', () => {
  for (const guide of GUIDES) {
    const html = readText(path.join(guidesDir, guide.file));
    const ldMatches = [...html.matchAll(/<script\s+type="application\/ld\+json">([\s\S]*?)<\/script>/gi)];
    assert.ok(ldMatches.length >= 1, `${guide.file} must embed JSON-LD script`);

    const parsed = JSON.parse(ldMatches[0][1]);
    assert.equal(Array.isArray(parsed['@graph']), true, `${guide.file} JSON-LD must include @graph array`);

    const article = parsed['@graph'].find((node) => node['@type'] === 'Article');
    assert.ok(article, `${guide.file} JSON-LD @graph missing Article node`);
    assert.ok(typeof article.headline === 'string' && article.headline.trim().length > 0, `${guide.file} Article headline empty`);
    assert.equal(article.mainEntityOfPage, guide.canonical, `${guide.file} Article mainEntityOfPage mismatch`);

    const faqPage = parsed['@graph'].find((node) => node['@type'] === 'FAQPage');
    assert.ok(faqPage, `${guide.file} JSON-LD @graph missing FAQPage node`);
    assert.equal(Array.isArray(faqPage.mainEntity) && faqPage.mainEntity.length > 0, true, `${guide.file} FAQPage mainEntity must be non-empty`);
    for (const item of faqPage.mainEntity) {
      assert.equal(item['@type'], 'Question');
      assert.ok(typeof item.name === 'string' && item.name.trim().length > 0);
      assert.equal(item.acceptedAnswer?.['@type'], 'Answer');
      assert.ok(typeof item.acceptedAnswer?.text === 'string' && item.acceptedAnswer.text.trim().length > 0);
    }
  }
});

test('4. all local relative href, src, and url(...) references in both guides resolve inside web/', () => {
  for (const guide of GUIDES) {
    const html = readText(path.join(guidesDir, guide.file));

    for (const match of html.matchAll(/\b(?:href|src)\s*=\s*(?:"([^"]*)"|'([^']*)')/gi)) {
      const target = match[1] ?? match[2] ?? '';
      assertLocalTargetExists(target, guidesDir, guide.file);
    }

    for (const match of html.matchAll(/url\(([^)]+)\)/gi)) {
      const candidates = expandUrlTokens(match[1]);
      for (const candidate of candidates) {
        assertLocalTargetExists(candidate, guidesDir, `${guide.file} url(...)`);
      }
    }
  }
});

test('5. web/index.html links to both guides and web/sitemap.xml includes both canonical URLs', () => {
  const indexHtml = readText(path.join(webDir, 'index.html'));
  assert.equal(
    indexHtml.includes(`href="guides/${EN_FILE}"`),
    true,
    `web/index.html must link to guides/${EN_FILE}`,
  );
  assert.equal(
    indexHtml.includes(`href="guides/${ES_FILE}"`),
    true,
    `web/index.html must link to guides/${ES_FILE}`,
  );

  const sitemap = readText(path.join(webDir, 'sitemap.xml'));
  assert.equal(
    sitemap.includes(`<loc>${EN_URL}</loc>`),
    true,
    `web/sitemap.xml must include ${EN_URL}`,
  );
  assert.equal(
    sitemap.includes(`<loc>${ES_URL}</loc>`),
    true,
    `web/sitemap.xml must include ${ES_URL}`,
  );
});

test('6. web/tools/assemble.sh copies web/guides and web/_site/guides matches web/guides byte-for-byte', () => {
  const assembleSh = readText(path.join(webDir, 'tools', 'assemble.sh'));
  assert.match(
    assembleSh,
    /\[ -d "\$web\/guides" \] && cp -r "\$web\/guides" "\$site\/guides"/,
    'web/tools/assemble.sh must copy "$web/guides" to "$site/guides"',
  );

  if (fs.existsSync(siteDir)) {
    for (const guide of GUIDES) {
      const srcPath = path.join(guidesDir, guide.file);
      const assembledPath = path.join(siteDir, 'guides', guide.file);
      assert.equal(
        fs.existsSync(assembledPath),
        true,
        `Missing assembled guide in web/_site/guides/: ${assembledPath}`,
      );
      const srcBytes = fs.readFileSync(srcPath);
      const assembledBytes = fs.readFileSync(assembledPath);
      assert.equal(
        assembledBytes.equals(srcBytes),
        true,
        `Assembled guide ${guide.file} in web/_site/guides/ does not match web/guides/ byte-for-byte`,
      );
    }
  }
});
