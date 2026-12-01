// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Repository-wide architectural and language hygiene guards (native Rust
//! equivalents of Python `test_idioma.py` and `test_estructura.py`).

use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    // crates/flac-verifier-core -> crates -> workspace root
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn walk_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if matches!(name.as_str(), "target" | ".git" | "node_modules" | "dist") {
                continue;
            }
            walk_rs_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

#[test]
fn production_rust_sources_contain_no_spanish_accents_or_spanish_comment_prose() {
    let root = workspace_root();
    let crates_dir = root.join("crates");
    let mut src_files = Vec::new();
    for entry in fs::read_dir(&crates_dir).expect("read crates dir").flatten() {
        let src = entry.path().join("src");
        if src.is_dir() {
            walk_rs_files(&src, &mut src_files);
        }
    }
    assert!(
        src_files.len() >= 15,
        "expected >= 15 production .rs files across workspace crates, found {}",
        src_files.len()
    );

    const SPANISH_ACCENTS: &[char] = &[
        'á', 'é', 'í', 'ó', 'ú', 'ñ', 'Á', 'É', 'Í', 'Ó', 'Ú', 'Ñ', '¿', '¡',
    ];
    const SPANISH_PROSE_WORDS: &[&str] = &[
        "archivo ", "veredicto ", "carpeta ", "espectrograma ", "análisis",
        "señal ", "pista ", "álbum ", "cálculo", "detección", "resolución",
        "duración", "versión", "método", "función", "también", "según",
    ];

    let mut violations = Vec::new();
    for file in &src_files {
        let content = fs::read_to_string(file).expect("read rs source");
        let rel = file.strip_prefix(&root).unwrap_or(file).display().to_string();

        // Track `#[cfg(test)]` sections where test fixtures intentionally exercise Unicode strings
        // (e.g., testing PDF WinAnsi sanitization or Unicode path normalization).
        let mut in_cfg_test = false;
        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("#[cfg(test)]") {
                in_cfg_test = true;
            }
            if in_cfg_test {
                continue;
            }
            // Skip WinAnsi encoding lookup table in report_pdf.rs which explicitly maps
            // ISO-8859-1 / Windows-1252 code points (including accented Latin characters).
            if rel.ends_with("report_pdf.rs")
                && (trimmed.starts_with('\'') || trimmed.contains("=> Some(0x"))
            {
                continue;
            }
            if line.chars().any(|c| SPANISH_ACCENTS.contains(&c)) {
                violations.push(format!("{rel}:{}: Spanish accent/punctuation: {trimmed}", idx + 1));
            }
            if let Some(comment_pos) = trimmed.find("//") {
                let comment_low = trimmed[comment_pos..].to_ascii_lowercase();
                for &word in SPANISH_PROSE_WORDS {
                    if comment_low.contains(word) {
                        violations.push(format!(
                            "{rel}:{}: Spanish prose `{}` in comment: {trimmed}",
                            idx + 1,
                            word.trim()
                        ));
                    }
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "English-only Rust source hygiene guard failed:\n{}",
        violations.join("\n")
    );
}

#[test]
fn frontend_ui_v3_contains_no_dsp_or_scoring_logic() {
    let ui_dir = workspace_root()
        .join("crates")
        .join("flac-verifier-desktop")
        .join("ui_v3");
    assert!(ui_dir.is_dir(), "expected ui_v3 directory at {}", ui_dir.display());

    // Frontend JS must stay presentation-only: zero DSP/scoring formulas or thresholds.
    let forbidden_tokens = [
        "calculate_score",
        "apply_album_coherence",
        "muro_brickwall_nyquist &&",
        "round_half_even",
        "detect_sbr_qmf",
        "detect_neural_vocoder",
        "detect_spectral_folding",
        "RealFftPlan",
        "mdct_dct4",
    ];

    let mut js_count = 0usize;
    let mut violations = Vec::new();
    for entry in fs::read_dir(&ui_dir).expect("read ui_v3").flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("js") {
            continue;
        }
        js_count += 1;
        let content = fs::read_to_string(&p).expect("read js");
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        for &tok in &forbidden_tokens {
            if content.contains(tok) {
                violations.push(format!("{name}: forbidden analysis token `{tok}`"));
            }
        }
    }

    assert!(js_count >= 3, "expected >= 3 JS files in ui_v3, found {js_count}");
    assert!(
        violations.is_empty(),
        "UI separation guard failed:\n{}",
        violations.join("\n")
    );
}
