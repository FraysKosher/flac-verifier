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
