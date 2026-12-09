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

#[cfg(test)]
mod tests {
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
