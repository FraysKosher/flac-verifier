#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright (C) 2026 FLAC VERIFIER Contributors
# Build web/_site: the 100% static Rust/WASM site ready for GitHub Pages.
set -euo pipefail
web="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
root="$(cd "$web/.." && pwd)"
site="$web/_site"
rm -rf "$site"
mkdir -p "$site"
shopt -s nullglob
for f in "$web"/*.html "$web"/*.js "$web"/*.css "$web"/*.wasm "$web"/*.txt "$web"/*.xml "$web"/*.png "$web"/*.ico "$web"/*.svg; do
  cp "$f" "$site/"
done
[ -d "$web/icons" ] && cp -r "$web/icons" "$site/icons"
[ -d "$web/fonts" ] && cp -r "$web/fonts" "$site/fonts"
[ -d "$web/samples" ] && cp -r "$web/samples" "$site/samples"
[ -d "$web/guides" ] && cp -r "$web/guides" "$site/guides"
cp "$root/LICENSE" "$site/LICENSE"
if [ ! -f "$site/flac_verifier_wasm.wasm" ]; then
  echo "error: missing $site/flac_verifier_wasm.wasm" >&2
  exit 1
fi
hash="$(sha256sum "$site/flac_verifier_wasm.wasm" | cut -c1-12)"
sed -i "s/__WASM_HASH__/$hash/" "$site/sw.js"
