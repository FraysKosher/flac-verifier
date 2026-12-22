// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Atomic `settings.json` persistence 100% compatible with `gui_v3.py`.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use flac_verifier_core::report_pdf::PathPrivacyOptions;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::paths::settings_file_path;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const VALID_ALBUM_SORTS: &[&str] = &[
    "artist",
    "title",
    "flagged",
    "issue_pct",
    "year",
    "format",
    "tracks",
    "recent",
];
const VALID_STARTUP_VIEWS: &[&str] = &["auto", "drop", "albums"];

fn default_true() -> bool {
    true
}

fn default_language() -> String {
    "en".to_string()
}

pub fn normalize_language(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "es" => "es".to_string(),
        _ => "en".to_string(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct V3Settings {
    pub theme: String,
    pub startup_view: String,
    pub workers: u32,
    pub pdf_dest_mode: String,
    pub custom_pdf_dir: String,
    pub quick_drop_pdf: bool,
    pub offline_mode: bool,
    pub albums_view: String,
    pub albums_sort: String,
    pub albums_sort_desc: bool,
    pub library_pdf: bool,
    pub library_no_cache: bool,
    #[serde(default)]
    pub report_include_drive_path: bool,
    #[serde(default = "default_true")]
    pub report_include_folder_names: bool,
    #[serde(default = "default_language")]
    pub language: String,
}

impl Default for V3Settings {
    fn default() -> Self {
        Self {
            theme: "dark".to_string(),
            startup_view: "auto".to_string(),
            workers: 0,
            pdf_dest_mode: "album".to_string(),
            custom_pdf_dir: String::new(),
            quick_drop_pdf: false,
            offline_mode: false,
            albums_view: "grid".to_string(),
            albums_sort: "artist".to_string(),
            albums_sort_desc: false,
            library_pdf: false,
            library_no_cache: false,
            report_include_drive_path: false,
            report_include_folder_names: true,
            language: default_language(),
        }
    }
}

impl V3Settings {
    pub fn path_privacy_options(&self) -> PathPrivacyOptions {
        PathPrivacyOptions {
            include_drive_path: self.report_include_drive_path,
            include_folder_names: self.report_include_folder_names,
        }
    }

    pub fn merge_json(&mut self, obj: &serde_json::Map<String, Value>) {
        if let Some(v) = obj.get("theme").and_then(|v| v.as_str()) {
            if matches!(v, "dark" | "light") {
                self.theme = v.to_string();
            }
        }
        if let Some(v) = obj.get("startup_view").and_then(|v| v.as_str()) {
            if VALID_STARTUP_VIEWS.contains(&v) {
                self.startup_view = v.to_string();
            }
        }
        if let Some(v) = obj.get("workers").and_then(|v| v.as_u64()) {
            if v <= 32 {
                self.workers = v as u32;
            }
        }
        if let Some(v) = obj.get("pdf_dest_mode").and_then(|v| v.as_str()) {
            if matches!(v, "album" | "custom") {
                self.pdf_dest_mode = v.to_string();
            }
        }
        if let Some(v) = obj.get("custom_pdf_dir").and_then(|v| v.as_str()) {
            self.custom_pdf_dir = v.trim().to_string();
        }
        if let Some(v) = obj.get("quick_drop_pdf").and_then(|v| v.as_bool()) {
            self.quick_drop_pdf = v;
        }
        if let Some(v) = obj.get("offline_mode").and_then(|v| v.as_bool()) {
            self.offline_mode = v;
        }
        if let Some(v) = obj.get("albums_view").and_then(|v| v.as_str()) {
            if matches!(v, "grid" | "list") {
                self.albums_view = v.to_string();
            }
        }
        if let Some(v) = obj.get("albums_sort").and_then(|v| v.as_str()) {
            if VALID_ALBUM_SORTS.contains(&v) {
                self.albums_sort = v.to_string();
            }
        }
        if let Some(v) = obj.get("albums_sort_desc").and_then(|v| v.as_bool()) {
            self.albums_sort_desc = v;
        }
        if let Some(v) = obj.get("library_pdf").and_then(|v| v.as_bool()) {
            self.library_pdf = v;
        }
        if let Some(v) = obj.get("library_no_cache").and_then(|v| v.as_bool()) {
            self.library_no_cache = v;
        }
        if let Some(v) = obj.get("report_include_drive_path").and_then(|v| v.as_bool()) {
            self.report_include_drive_path = v;
        }
        if let Some(v) = obj.get("report_include_folder_names").and_then(|v| v.as_bool()) {
            self.report_include_folder_names = v;
        }
        if let Some(v) = obj.get("language").and_then(|v| v.as_str()) {
            self.language = normalize_language(v);
        }
    }
}

pub fn load_v3_settings(data_dir: Option<&str>) -> V3Settings {
    let mut settings = V3Settings::default();
    let path = settings_file_path(data_dir);
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
            settings.merge_json(&map);
        }
    }
    settings
}

pub fn save_v3_settings(updates: &Value, data_dir: Option<&str>) -> V3Settings {
    let mut current = load_v3_settings(data_dir);
    if let Some(map) = updates.as_object() {
        current.merge_json(map);
    }
    let path = settings_file_path(data_dir);
    let dest = Path::new(&path);
    if let Some(folder) = dest.parent() {
        let _ = fs::create_dir_all(folder);
        let id = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = folder.join(format!(".settings-{}-{id}.json", std::process::id()));
        if let Ok(json_str) = serde_json::to_string_pretty(&current) {
            let write_ok = File::create(&tmp).and_then(|mut f| {
                f.write_all(json_str.as_bytes())?;
                f.sync_all()
            });
            if write_ok.is_ok() && fs::rename(&tmp, dest).is_err() {
                let _ = fs::remove_file(dest);
                let _ = fs::rename(&tmp, dest);
            }
            if tmp.exists() {
                let _ = fs::remove_file(&tmp);
            }
        }
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_language_is_en() {
        let settings = V3Settings::default();
        assert_eq!(settings.language, "en");
    }

    #[test]
    fn normalize_language_handles_supported_and_unknown_values() {
        assert_eq!(normalize_language("en"), "en");
        assert_eq!(normalize_language("EN"), "en");
        assert_eq!(normalize_language("  En "), "en");
        assert_eq!(normalize_language("es"), "es");
        assert_eq!(normalize_language("ES"), "es");
        assert_eq!(normalize_language(" es\t"), "es");
        assert_eq!(normalize_language("fr"), "en");
        assert_eq!(normalize_language(""), "en");
    }

    #[test]
    fn deserialize_without_language_defaults_to_en() {
        let legacy_json = r#"{
            "theme": "light",
            "startup_view": "albums",
            "workers": 4,
            "pdf_dest_mode": "album",
            "custom_pdf_dir": "",
            "quick_drop_pdf": false,
            "offline_mode": true,
            "albums_view": "list",
            "albums_sort": "title",
            "albums_sort_desc": true,
            "library_pdf": false,
            "library_no_cache": false
        }"#;

        let settings: V3Settings =
            serde_json::from_str(legacy_json).expect("legacy settings.json should deserialize");
        assert_eq!(settings.theme, "light");
        assert_eq!(settings.language, "en");
        assert!(!settings.report_include_drive_path);
        assert!(settings.report_include_folder_names);
    }

    #[test]
    fn merge_json_normalizes_language_values() {
        let mut settings = V3Settings::default();

        if let Some(map) = json!({ "language": "es" }).as_object() {
            settings.merge_json(map);
        }
        assert_eq!(settings.language, "es");

        if let Some(map) = json!({ "language": "  en " }).as_object() {
            settings.merge_json(map);
        }
        assert_eq!(settings.language, "en");

        if let Some(map) = json!({ "language": "ES" }).as_object() {
            settings.merge_json(map);
        }
        assert_eq!(settings.language, "es");

        if let Some(map) = json!({ "language": "de" }).as_object() {
            settings.merge_json(map);
        }
        assert_eq!(settings.language, "en");
    }
}
