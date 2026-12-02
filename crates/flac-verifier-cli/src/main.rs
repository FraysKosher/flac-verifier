// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Thin CLI binary for the isolated Rust port (`flac-verifier-rs`).
//!
//! Modes:
//! - `--path <file_or_dir>` Full `motor_flac.py`-compatible two-phase NDJSON protocol
//!   (`inicio` -> `resultado`... -> `fin` / `error`), with LPT worker pool
//!   (`--workers`), cache (`--no-cache`), and album coherence.
//! - `--analyze <f1.flac> ...`    Full Engine 17.5 analysis (NDJSON, supports `--workers N`).
//! - `--batch <f1.flac> ...`      Full Engine 17.5 analysis + album coherence (`{updated, results}`).
//! - `--phase1 <f1.flac> ...`     Stream-decode FLAC files and emit Phase 1 JSON lines.
//! - `--phase3a|--phase3b|--phase3c1` Pre-verdict metrics (for phase parity scripts).
//! - `--phase2-score`             Finalize verdict on stdin JSON lines.
//! - `--phase2-coherence`         Apply album coherence to a stdin JSON array.

use std::env;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use flac_verifier_core::batch::{
    analyze_files_parallel, collect_flac_files, run_batch_two_phase,
};
use flac_verifier_core::cache::to_json_line;
use flac_verifier_core::report_pdf::{generate_pdf_report_with_options, PathPrivacyOptions};
use flac_verifier_core::report_png::save_spectrogram_png;
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_core::spectrogram::{
    compute_spectrogram_grid_file, SpectrogramGrid, DEFAULT_GRID_HEIGHT, DEFAULT_GRID_WIDTH,
};
use flac_verifier_core::verdict::{apply_album_coherence, finalize_track_verdict};
use flac_verifier_core::{
    analyze_file_phase1, analyze_file_phase3a, RUST_PORT_PHASE,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CliMode {
    Phase1,
    Phase3Metrics,
    FullTrack,
    FullBatch,
    NdjsonPath,
    Phase2Score,
    Phase2Coherence,
}

#[derive(Debug, Clone)]
struct ParsedArgs {
    cli_mode: CliMode,
    mode: SpectralMode,
    seconds: Option<f64>,
    workers: usize,
    workers_explicit: bool,
    use_cache: bool,
    save_png: bool,
    generate_pdf: bool,
    pdf_privacy: PathPrivacyOptions,
    output_dir: Option<PathBuf>,
    target_path: Option<PathBuf>,
    files: Vec<PathBuf>,
    show_help: bool,
    show_version: bool,
}

fn parse_spectral_mode_strict(raw: &str) -> Result<SpectralMode, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "full" => Ok(SpectralMode::Full),
        "center" => Ok(SpectralMode::Center),
        "seconds" => Ok(SpectralMode::Seconds),
        other => Err(format!(
            "invalid --mode value {other:?} (expected: full, center, seconds)"
        )),
    }
}

fn parse_cli_args(args: &[String]) -> Result<ParsedArgs, String> {
    if args.is_empty() {
        return Err("missing arguments (use --help for usage)".to_string());
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(ParsedArgs {
            cli_mode: CliMode::FullTrack,
            mode: SpectralMode::Full,
            seconds: None,
            workers: 0,
            workers_explicit: false,
            use_cache: true,
            save_png: false,
            generate_pdf: false,
            pdf_privacy: PathPrivacyOptions::default(),
            output_dir: None,
            target_path: None,
            files: Vec::new(),
            show_help: true,
            show_version: false,
        });
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        return Ok(ParsedArgs {
            cli_mode: CliMode::FullTrack,
            mode: SpectralMode::Full,
            seconds: None,
            workers: 0,
            workers_explicit: false,
            use_cache: true,
            save_png: false,
            generate_pdf: false,
            pdf_privacy: PathPrivacyOptions::default(),
            output_dir: None,
            target_path: None,
            files: Vec::new(),
            show_help: false,
            show_version: true,
        });
    }

    let mut cli_mode = CliMode::FullTrack;
    let mut mode = SpectralMode::Full;
    let mut mode_explicit = false;
    let mut seconds: Option<f64> = None;
    let mut workers: usize = 0;
    let mut workers_explicit = false;
    let mut use_cache = true;
    let mut save_png = false;
    let mut generate_pdf = false;
    let mut pdf_privacy = PathPrivacyOptions::default();
    let mut output_dir: Option<PathBuf> = None;
    let mut target_path: Option<PathBuf> = None;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut positional_only = false;

    let mut idx = 0usize;
    while idx < args.len() {
        let arg = &args[idx];
        if positional_only {
            files.push(PathBuf::from(arg));
            idx += 1;
            continue;
        }
        if arg == "--" {
            positional_only = true;
            idx += 1;
            continue;
        }

        let (flag, inline_val) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k, Some(v)),
            _ => (arg.as_str(), None),
        };

        let take_value = |flag_name: &str, inline: Option<&str>, i: &mut usize| -> Result<String, String> {
            if let Some(v) = inline {
                if v.is_empty() {
                    return Err(format!("empty value for {flag_name}"));
                }
                return Ok(v.to_string());
            }
            *i += 1;
            let Some(next) = args.get(*i) else {
                return Err(format!("missing value for {flag_name}"));
            };
            if next.starts_with("--") {
                return Err(format!("missing value for {flag_name} (found flag {next:?})"));
            }
            Ok(next.clone())
        };

        match flag {
            "--phase2-score" => cli_mode = CliMode::Phase2Score,
            "--phase2-coherence" => cli_mode = CliMode::Phase2Coherence,
            "--path" => {
                cli_mode = CliMode::NdjsonPath;
                let p = take_value("--path", inline_val, &mut idx)?;
                let clean = p.trim().trim_matches('"');
                if clean.is_empty() {
                    return Err("empty value for --path".to_string());
                }
                target_path = Some(PathBuf::from(clean));
            }
            "--phase1" => cli_mode = CliMode::Phase1,
            "--phase3a" | "--phase3b" | "--phase3c1" => {
                cli_mode = CliMode::Phase3Metrics;
                if !mode_explicit {
                    mode = SpectralMode::Center;
                }
            }
            "--analyze" | "--full" => cli_mode = CliMode::FullTrack,
            "--batch" => cli_mode = CliMode::FullBatch,
            "--mode" => {
                let m = take_value("--mode", inline_val, &mut idx)?;
                mode = parse_spectral_mode_strict(&m)?;
                mode_explicit = true;
            }
            "--seconds" => {
                let s = take_value("--seconds", inline_val, &mut idx)?;
                let parsed: f64 = s
                    .parse()
                    .map_err(|_| format!("invalid --seconds value {s:?}"))?;
                if !parsed.is_finite() || parsed <= 0.0 {
                    return Err(format!("--seconds must be positive (got {s:?})"));
                }
                seconds = Some(parsed);
            }
            "--workers" => {
                let w = take_value("--workers", inline_val, &mut idx)?;
                let parsed: usize = w
                    .parse()
                    .map_err(|_| format!("invalid --workers value {w:?}"))?;
                workers = parsed;
                workers_explicit = true;
            }
            "--no-cache" => use_cache = false,
            "--png" => save_png = true,
            "--pdf" => generate_pdf = true,
            "--include-drive-path" => pdf_privacy.include_drive_path = true,
            "--hide-folder-names" => pdf_privacy.include_folder_names = false,
            "--output-dir" => {
                let d = take_value("--output-dir", inline_val, &mut idx)?;
                let clean = d.trim().trim_matches('"');
                if clean.is_empty() {
                    return Err("empty value for --output-dir".to_string());
                }
                output_dir = Some(PathBuf::from(clean));
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option {other:?} (use --help for usage)"));
            }
            other => files.push(PathBuf::from(other)),
        }
        idx += 1;
    }

    let eff_seconds = if mode == SpectralMode::Seconds {
        Some(seconds.unwrap_or(15.0))
    } else {
        None
    };

    Ok(ParsedArgs {
        cli_mode,
        mode,
        seconds: eff_seconds,
        workers,
        workers_explicit,
        use_cache,
        save_png,
        generate_pdf,
        pdf_privacy,
        output_dir,
        target_path,
        files,
        show_help: false,
        show_version: false,
    })
}

fn emit_line(val: Value) {
    let line = to_json_line(val);
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn run_phase2_score() -> ExitCode {
    let stdin = io::stdin();
    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            eprintln!("error reading stdin");
            return ExitCode::FAILURE;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut val: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("invalid JSON input: {e}");
                return ExitCode::FAILURE;
            }
        };
        let Some(obj) = val.as_object_mut() else {
            eprintln!("expected JSON object per line");
            return ExitCode::FAILURE;
        };
        finalize_track_verdict(obj);
        emit_line(val);
    }
    ExitCode::SUCCESS
}

fn run_phase2_coherence() -> ExitCode {
    let mut raw = String::new();
    if let Err(e) = io::stdin().read_to_string(&mut raw) {
        eprintln!("error reading stdin: {e}");
        return ExitCode::FAILURE;
    }
    let mut val: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("invalid JSON input: {e}");
            return ExitCode::FAILURE;
        }
    };
    let Some(arr) = val.as_array_mut() else {
        eprintln!("expected JSON array of track results");
        return ExitCode::FAILURE;
    };
    let updated = apply_album_coherence(arr);
    emit_line(json!({
        "updated": updated,
        "results": arr,
    }));
    ExitCode::SUCCESS
}

#[allow(clippy::too_many_arguments)]
fn run_ndjson_path(
    target: PathBuf,
    mode: SpectralMode,
    seconds: Option<f64>,
    workers: usize,
    use_cache: bool,
    save_png: bool,
    generate_pdf: bool,
    pdf_privacy: PathPrivacyOptions,
    output_dir: Option<PathBuf>,
) -> ExitCode {
    let files = match collect_flac_files(&target) {
        Ok(f) => f,
        Err(msg) => {
            emit_line(json!({
                "tipo": "error",
                "mensaje": msg,
            }));
            return ExitCode::FAILURE;
        }
    };

    let total = files.len();
    let mut emitted = 0usize;
    let mut cached_grids: HashMap<String, SpectrogramGrid> = HashMap::new();

    let summary = run_batch_two_phase(
        &files,
        mode,
        seconds,
        workers,
        use_cache,
        |n_total, eff_workers, cache_enabled| {
            emit_line(json!({
                "tipo": "inicio",
                "total": n_total,
                "workers": eff_workers,
                "paralelo": eff_workers > 1,
                "cache": cache_enabled,
            }));
        },
        |res| {
            emitted += 1;
            let mut item = res.clone();
            if save_png && item.get("error").is_none_or(|v| v.is_null()) {
                if let Some(ruta) = item.get("ruta").and_then(|v| v.as_str()).map(str::to_string) {
                    let p = Path::new(&ruta);
                    match compute_spectrogram_grid_file(
                        p,
                        DEFAULT_GRID_WIDTH,
                        DEFAULT_GRID_HEIGHT,
                        None,
                    ) {
                        Ok(Some(grid)) => {
                            match save_spectrogram_png(p, Some(&item), Some(&grid)) {
                                Ok(png_path) => {
                                    if let Some(esp) =
                                        item.get_mut("esp").and_then(|v| v.as_object_mut())
                                    {
                                        esp.insert(
                                            "espectrograma".into(),
                                            json!(png_path.to_string_lossy()),
                                        );
                                    }
                                }
                                Err(err) => {
                                    emit_line(json!({
                                        "tipo": "aviso",
                                        "mensaje": format!(
                                            "could not save PNG spectrogram for {}: {err}",
                                            item.get("archivo").and_then(|v| v.as_str()).unwrap_or(&ruta)
                                        ),
                                    }));
                                }
                            }
                            // Cap in-memory grid reuse at 64 tracks (~15 MB) so huge batches stay bounded.
                            if generate_pdf && cached_grids.len() < 64 {
                                cached_grids.insert(ruta, grid);
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            emit_line(json!({
                                "tipo": "aviso",
                                "mensaje": format!(
                                    "could not compute spectrogram for {}: {err}",
                                    item.get("archivo").and_then(|v| v.as_str()).unwrap_or(&ruta)
                                ),
                            }));
                        }
                    }
                }
            }
            if let Some(obj) = item.as_object_mut() {
                obj.insert("tipo".into(), json!("resultado"));
                obj.insert("indice".into(), json!(emitted));
                obj.insert("total".into(), json!(total));
            }
            emit_line(item);
        },
    );

    if generate_pdf {
        let from_cache = summary
            .results
            .iter()
            .filter(|r| r.get("desde_cache").and_then(|v| v.as_bool()).unwrap_or(false))
            .count();
        let report = generate_pdf_report_with_options(
            &target,
            &summary.results,
            output_dir.as_deref(),
            pdf_privacy,
            |r| {
                r.get("ruta")
                    .and_then(|v| v.as_str())
                    .and_then(|k| cached_grids.remove(k))
            },
        );
        if report.ok {
            emit_line(json!({
                "tipo": "informe",
                "ruta": report.ruta,
                "paginas": report.paginas,
                "total": total,
                "desde_cache": from_cache,
            }));
        } else {
            emit_line(json!({
                "tipo": "aviso",
                "mensaje": format!(
                    "could not generate the PDF report: {}",
                    report.error.unwrap_or_else(|| "unknown error".to_string())
                ),
            }));
        }
    }

    emit_line(json!({
        "tipo": "fin",
    }));
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let parsed = match parse_cli_args(&args) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };

    if parsed.show_help {
        eprintln!(
            "flac-verifier-rs ({RUST_PORT_PHASE})\n\
             Usage:\n  \
               flac-verifier-rs --path <file_or_dir> [--mode full|center|seconds] [--seconds N] [--workers N] [--no-cache] [--png] [--pdf] [--include-drive-path] [--hide-folder-names] [--output-dir <dir>]\n  \
               flac-verifier-rs --analyze [--mode full|center|seconds] [--seconds N] [--workers N] <path1.flac> ...\n  \
               flac-verifier-rs --batch [--mode full|center|seconds] [--seconds N] [--workers N] <path1.flac> ...\n  \
               flac-verifier-rs --phase1 <path1.flac> ...\n  \
               flac-verifier-rs --phase3a [--mode full|center|seconds] [--seconds N] <path1.flac> ...\n  \
               flac-verifier-rs --phase2-score < tracks.ndjson\n  \
               flac-verifier-rs --phase2-coherence < batch.json\n  \
               flac-verifier-rs --version"
        );
        return ExitCode::SUCCESS;
    }

    if parsed.show_version {
        println!(
            "flac-verifier-rs {} (engine {})",
            env!("CARGO_PKG_VERSION"),
            flac_verifier_core::ENGINE_VERSION
        );
        return ExitCode::SUCCESS;
    }

    if parsed.cli_mode == CliMode::Phase2Score {
        return run_phase2_score();
    }
    if parsed.cli_mode == CliMode::Phase2Coherence {
        return run_phase2_coherence();
    }

    if parsed.cli_mode == CliMode::NdjsonPath {
        let Some(tp) = parsed.target_path else {
            emit_line(json!({"tipo": "error", "mensaje": "Invalid path"}));
            return ExitCode::from(2);
        };
        return run_ndjson_path(
            tp,
            parsed.mode,
            parsed.seconds,
            parsed.workers,
            parsed.use_cache,
            parsed.save_png,
            parsed.generate_pdf,
            parsed.pdf_privacy,
            parsed.output_dir,
        );
    }

    if parsed.files.is_empty() {
        eprintln!("error: no FLAC paths provided");
        return ExitCode::from(2);
    }

    let req_workers = if parsed.workers_explicit { parsed.workers } else { 1 };

    match parsed.cli_mode {
        CliMode::FullBatch => {
            let mut results =
                analyze_files_parallel(&parsed.files, parsed.mode, parsed.seconds, req_workers);
            for (orig_idx, res) in results.iter_mut().enumerate() {
                if let Some(obj) = res.as_object_mut() {
                    obj.insert("indice_original".into(), json!(orig_idx));
                }
            }
            let updated = apply_album_coherence(&mut results);
            emit_line(json!({
                "updated": updated,
                "results": results,
            }));
        }
        CliMode::FullTrack => {
            let results =
                analyze_files_parallel(&parsed.files, parsed.mode, parsed.seconds, req_workers);
            for result in results {
                emit_line(result);
            }
        }
        CliMode::Phase3Metrics => {
            for path in parsed.files {
                let result = analyze_file_phase3a(&path, parsed.mode, parsed.seconds);
                emit_line(result);
            }
        }
        CliMode::Phase1 => {
            for path in parsed.files {
                let result = analyze_file_phase1(&path);
                match serde_json::to_string(&result) {
                    Ok(line) => println!("{line}"),
                    Err(err) => {
                        eprintln!("serialization error for {}: {err}", path.display());
                        return ExitCode::FAILURE;
                    }
                }
            }
        }
        CliMode::NdjsonPath | CliMode::Phase2Score | CliMode::Phase2Coherence => unreachable!(),
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_inline_equals_flags_and_path_options() {
        let p = parse_cli_args(&sv(&[
            "--path=/music/album",
            "--mode=seconds",
            "--seconds=12",
            "--workers=4",
            "--no-cache",
            "--png",
            "--pdf",
            "--output-dir=/tmp/out",
        ]))
        .unwrap();
        assert_eq!(p.cli_mode, CliMode::NdjsonPath);
        assert_eq!(p.mode, SpectralMode::Seconds);
        assert_eq!(p.seconds, Some(12.0));
        assert_eq!(p.workers, 4);
        assert!(!p.use_cache);
        assert!(p.save_png && p.generate_pdf);
        assert_eq!(p.output_dir.as_deref(), Some(Path::new("/tmp/out")));
    }

    #[test]
    fn rejects_unknown_flags_invalid_mode_and_swallowed_flag_values() {
        assert!(parse_cli_args(&sv(&[])).is_err());
        assert!(parse_cli_args(&sv(&["--bogus"])).is_err());
        assert!(parse_cli_args(&sv(&["--path", "a", "--mode", "invalid"])).is_err());
        assert!(parse_cli_args(&sv(&["--path", "a", "--output-dir", "--pdf"])).is_err());
        assert!(parse_cli_args(&sv(&["--path", "a", "--workers", "abc"])).is_err());
    }

    #[test]
    fn defaults_bare_files_to_full_track_and_supports_version() {
        let p = parse_cli_args(&sv(&["song.flac"])).unwrap();
        assert_eq!(p.cli_mode, CliMode::FullTrack);
        assert_eq!(p.files.len(), 1);

        let v = parse_cli_args(&sv(&["--version"])).unwrap();
        assert!(v.show_version);
    }

    #[test]
    fn pdf_privacy_flags_default_private_and_toggle_cleanly() {
        let def = parse_cli_args(&sv(&["--path", "/music/album", "--pdf"])).unwrap();
        assert!(!def.pdf_privacy.include_drive_path);
        assert!(def.pdf_privacy.include_folder_names);

        let custom = parse_cli_args(&sv(&[
            "--path",
            "/music/album",
            "--pdf",
            "--include-drive-path",
            "--hide-folder-names",
        ]))
        .unwrap();
        assert!(custom.pdf_privacy.include_drive_path);
        assert!(!custom.pdf_privacy.include_folder_names);
    }
}
