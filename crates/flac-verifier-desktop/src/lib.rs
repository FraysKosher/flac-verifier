// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Library target for `flac-verifier-desktop` exposing persistence, artwork,
//! interactive spectrogram caching, background scan orchestration, and the
//! secure GitHub Releases updater to both the Tauri binary and native
//! integration tests.

pub mod covers;
pub mod library_db;
pub mod paths;
pub mod scan_manager;
pub mod settings;
pub mod spectrogram_bridge;
pub mod updater;

/// Environment variable that disables the WebKitGTK 2.42+ DMA-BUF renderer on
/// Linux to prevent blank/black windows on affected GPU drivers and compositors.
pub const WEBKIT_DISABLE_DMABUF_ENV: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";

/// Returns `true` when `WEBKIT_DISABLE_DMABUF_RENDERER` should default to `"1"`
/// on Linux (unset or empty), and `false` when the user already specified a
/// non-empty value (such as `"0"` or `"1"`).
pub fn should_default_disable_dmabuf_renderer(existing: Option<&std::ffi::OsStr>) -> bool {
    existing.is_none_or(|v| v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn linux_webkit_dmabuf_default_respects_user_overrides() {
        assert_eq!(WEBKIT_DISABLE_DMABUF_ENV, "WEBKIT_DISABLE_DMABUF_RENDERER");
        assert!(should_default_disable_dmabuf_renderer(None));
        assert!(should_default_disable_dmabuf_renderer(Some(OsStr::new(""))));
        assert!(!should_default_disable_dmabuf_renderer(Some(OsStr::new("0"))));
        assert!(!should_default_disable_dmabuf_renderer(Some(OsStr::new("1"))));
        assert!(!should_default_disable_dmabuf_renderer(Some(OsStr::new("custom"))));
    }

    #[test]
    fn tauri_context_embeds_all_ui_v3_assets_including_i18n() {
        let ctx: tauri::Context<tauri::Wry> = tauri::generate_context!();
        for asset_name in [
            "index.html",
            "styles.css",
            "app.js",
            "i18n.js",
            "covers.js",
            "spectrogram.js",
            "tauri-bridge.js",
        ] {
            let bytes = ctx
                .assets()
                .get(&asset_name.into())
                .unwrap_or_else(|| panic!("{asset_name} must be embedded in Tauri context"));
            assert!(!bytes.is_empty(), "{asset_name} asset must not be empty");
        }
    }
}
