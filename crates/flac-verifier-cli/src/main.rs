// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Thin CLI binary for the isolated Rust port (`flac-verifier-rs`).
//!
//! Modes:
//! - `--path <file_or_dir>` Full `motor_flac.py`-compatible two-phase NDJSON protocol
//!   (`inicio` -> `resultado`... -> `fin` / `error`), with LPT worker pool
//!   (`--workers`), cache (`--no-cache`), and album coherence.
//! - `--analyze <f1.flac> ...`    Full Engine 17.6 analysis (NDJSON, supports `--workers N`).
//! - `--batch <f1.flac> ...`      Full Engine 17.6 analysis + album coherence (`{updated, results}`).
//! - `--phase1 <f1.flac> ...`     Stream-decode FLAC files and emit Phase 1 JSON lines.
//! - `--phase3a|--phase3b|--phase3c1` Pre-verdict metrics (for phase parity scripts).
//! - `--phase2-score`             Finalize verdict on stdin JSON lines.
//! - `--phase2-coherence`         Apply album coherence to a stdin JSON array.

use std::collections::HashMap;
use std::env;
use std::io::{self, BufRead, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{mpsc, Mutex};
use std::thread;

use flac_verifier_core::batch::{
    analyze_files_parallel, collect_flac_files, default_workers, run_batch_two_phase_with_options,
    BatchOptions,
};
#[cfg(feature = "lab-telemetry")]
use flac_verifier_core::batch::{
    analyze_files_parallel_lab, run_batch_two_phase_with_options_lab,
};
use flac_verifier_core::cache::to_json_line;
use flac_verifier_core::report_pdf::{generate_pdf_report_with_options, PathPrivacyOptions};
use flac_verifier_core::report_png::save_spectrogram_png;
use flac_verifier_core::spectral::SpectralMode;
use flac_verifier_core::spectrogram::{
    compute_spectrogram_grid_file, SpectrogramGrid, DEFAULT_GRID_HEIGHT, DEFAULT_GRID_WIDTH,
};
use flac_verifier_core::verdict::{apply_album_coherence, finalize_track_verdict};
#[cfg(feature = "lab-telemetry")]
use flac_verifier_core::analyze_file_phase3a_lab;
use flac_verifier_core::{
    analyze_file_phase1, analyze_file_phase3a, RUST_PORT_PHASE,
};
use serde_json::{json, Value};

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
    lab_telemetry: bool,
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
            lab_telemetry: false,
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
            lab_telemetry: false,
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
    let mut lab_telemetry = false;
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
            "--lab-telemetry" => {
                lab_telemetry = true;
                use_cache = false;
            }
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
        lab_telemetry,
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

#[inline]
fn write_line_buf(out: &mut impl Write, val: Value) {
    let line = to_json_line(val);
    let _ = out.write_all(line.as_bytes());
    let _ = out.write_all(b"\n");
}

fn emit_line(val: Value) {
    let line = to_json_line(val);
    let mut out = BufWriter::with_capacity(8 * 1024, io::stdout().lock());
    let _ = out.write_all(line.as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn run_phase2_score() -> ExitCode {
    let stdin = io::stdin();
    let mut out = BufWriter::with_capacity(64 * 1024, io::stdout().lock());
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
        write_line_buf(&mut out, val);
    }
    let _ = out.flush();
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

struct PngJob {
    orig_idx: usize,
    item: Value,
    grid: Option<SpectrogramGrid>,
}

struct NdjsonOutState {
    writer: BufWriter<io::Stdout>,
    emitted: usize,
}

impl NdjsonOutState {
    fn emit_immediate(&mut self, val: Value) {
        write_line_buf(&mut self.writer, val);
        let _ = self.writer.flush();
    }

    fn emit_result(&mut self, mut item: Value, total: usize) {
        self.emitted += 1;
        let idx_1based = self.emitted;
        if let Some(obj) = item.as_object_mut() {
            obj.insert("tipo".into(), json!("resultado"));
            obj.insert("indice".into(), json!(idx_1based));
            obj.insert("total".into(), json!(total));
        }
        write_line_buf(&mut self.writer, item);
        let _ = self.writer.flush();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_ndjson_path(
    target: PathBuf,
    mode: SpectralMode,
    seconds: Option<f64>,
    workers: usize,
    use_cache: bool,
    lab_telemetry: bool,
    save_png: bool,
    generate_pdf: bool,
    pdf_privacy: PathPrivacyOptions,
    output_dir: Option<PathBuf>,
) -> ExitCode {
    #[cfg(feature = "lab-telemetry")]
    let use_cache = if lab_telemetry { false } else { use_cache };
    #[cfg(not(feature = "lab-telemetry"))]
    let _ = lab_telemetry;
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
    let capture_spec = (save_png || generate_pdf).then_some((DEFAULT_GRID_WIDTH, DEFAULT_GRID_HEIGHT));
    let batch_opts = BatchOptions {
        capture_spectrogram: capture_spec,
        capture_header_bundle: false,
        capture_picture: false,
    };

    let out_state = Mutex::new(NdjsonOutState {
        writer: BufWriter::with_capacity(64 * 1024, io::stdout()),
        emitted: 0,
    });
    let cached_grids: Mutex<HashMap<usize, SpectrogramGrid>> = Mutex::new(HashMap::new());

    let summary = if save_png {
        let png_workers = if workers > 0 {
            workers.min(total).max(1)
        } else {
            default_workers(total)
        };
        let (png_tx, png_rx) = mpsc::channel::<PngJob>();
        let png_rx = Mutex::new(png_rx);
        let out_ref = &out_state;
        let grids_ref = &cached_grids;

        thread::scope(|scope| {
            for _ in 0..png_workers {
                let rx_ref = &png_rx;
                scope.spawn(move || loop {
                    let job = {
                        let guard = rx_ref.lock().unwrap();
                        guard.recv()
                    };
                    let Ok(PngJob {
                        orig_idx,
                        mut item,
                        grid,
                    }) = job
                    else {
                        break;
                    };

                    if item.get("error").is_none_or(|v| v.is_null()) {
                        if let Some(ruta) =
                            item.get("ruta").and_then(|v| v.as_str()).map(str::to_string)
                        {
                            let p = Path::new(&ruta);
                            let grid_res = match grid {
                                Some(g) => Ok(Some(g)),
                                None => compute_spectrogram_grid_file(
                                    p,
                                    DEFAULT_GRID_WIDTH,
                                    DEFAULT_GRID_HEIGHT,
                                    None,
                                ),
                            };
                            match grid_res {
                                Ok(Some(g)) => {
                                    match save_spectrogram_png(p, Some(&item), Some(&g)) {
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
                                            let msg = format!(
                                                "could not save PNG spectrogram for {}: {err}",
                                                item.get("archivo")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or(&ruta)
                                            );
                                            out_ref.lock().unwrap().emit_immediate(json!({
                                                "tipo": "aviso",
                                                "mensaje": msg,
                                            }));
                                        }
                                    }
                                    if generate_pdf {
                                        let mut g_map = grids_ref.lock().unwrap();
                                        if g_map.len() < 128 {
                                            g_map.insert(orig_idx, g);
                                        }
                                    }
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    let msg = format!(
                                        "could not compute spectrogram for {}: {err}",
                                        item.get("archivo")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or(&ruta)
                                    );
                                    out_ref.lock().unwrap().emit_immediate(json!({
                                        "tipo": "aviso",
                                        "mensaje": msg,
                                    }));
                                }
                            }
                        }
                    }

                    out_ref.lock().unwrap().emit_result(item, total);
                });
            }

            let pending_item: std::cell::RefCell<Option<Value>> = std::cell::RefCell::new(None);
            #[cfg(feature = "lab-telemetry")]
            let sum = if lab_telemetry {
                run_batch_two_phase_with_options_lab(
                    &files,
                    mode,
                    seconds,
                    workers,
                    false,
                    None,
                    &batch_opts,
                    |n_total, eff_workers, cache_enabled| {
                        out_ref.lock().unwrap().emit_immediate(json!({
                            "tipo": "inicio",
                            "total": n_total,
                            "workers": eff_workers,
                            "paralelo": eff_workers > 1,
                            "cache": cache_enabled,
                        }));
                    },
                    |res| {
                        *pending_item.borrow_mut() = Some(res.clone());
                    },
                    |orig_idx, extra| {
                        if let Some(item) = pending_item.borrow_mut().take() {
                            let _ = png_tx.send(PngJob {
                                orig_idx,
                                item,
                                grid: extra.spectrogram,
                            });
                        }
                    },
                )
            } else {
                run_batch_two_phase_with_options(
                    &files,
                    mode,
                    seconds,
                    workers,
                    use_cache,
                    None,
                    &batch_opts,
                    |n_total, eff_workers, cache_enabled| {
                        out_ref.lock().unwrap().emit_immediate(json!({
                            "tipo": "inicio",
                            "total": n_total,
                            "workers": eff_workers,
                            "paralelo": eff_workers > 1,
                            "cache": cache_enabled,
                        }));
                    },
                    |res| {
                        *pending_item.borrow_mut() = Some(res.clone());
                    },
                    |orig_idx, extra| {
                        if let Some(item) = pending_item.borrow_mut().take() {
                            let _ = png_tx.send(PngJob {
                                orig_idx,
                                item,
                                grid: extra.spectrogram,
                            });
                        }
                    },
                )
            };
            #[cfg(not(feature = "lab-telemetry"))]
            let sum = run_batch_two_phase_with_options(
                &files,
                mode,
                seconds,
                workers,
                use_cache,
                None,
                &batch_opts,
                |n_total, eff_workers, cache_enabled| {
                    out_ref.lock().unwrap().emit_immediate(json!({
                        "tipo": "inicio",
                        "total": n_total,
                        "workers": eff_workers,
                        "paralelo": eff_workers > 1,
                        "cache": cache_enabled,
                    }));
                },
                |res| {
                    *pending_item.borrow_mut() = Some(res.clone());
                },
                |orig_idx, extra| {
                    if let Some(item) = pending_item.borrow_mut().take() {
                        let _ = png_tx.send(PngJob {
                            orig_idx,
                            item,
                            grid: extra.spectrogram,
                        });
                    }
                },
            );
            drop(png_tx);
            sum
        })
    } else {
        #[cfg(feature = "lab-telemetry")]
        if lab_telemetry {
            run_batch_two_phase_with_options_lab(
                &files,
                mode,
                seconds,
                workers,
                false,
                None,
                &batch_opts,
                |n_total, eff_workers, cache_enabled| {
                    out_state.lock().unwrap().emit_immediate(json!({
                        "tipo": "inicio",
                        "total": n_total,
                        "workers": eff_workers,
                        "paralelo": eff_workers > 1,
                        "cache": cache_enabled,
                    }));
                },
                |res| {
                    out_state.lock().unwrap().emit_result(res.clone(), total);
                },
                |orig_idx, extra| {
                    if generate_pdf {
                        if let Some(grid) = extra.spectrogram {
                            let mut g_map = cached_grids.lock().unwrap();
                            if g_map.len() < 128 {
                                g_map.insert(orig_idx, grid);
                            }
                        }
                    }
                },
            )
        } else {
            run_batch_two_phase_with_options(
                &files,
                mode,
                seconds,
                workers,
                use_cache,
                None,
                &batch_opts,
                |n_total, eff_workers, cache_enabled| {
                    out_state.lock().unwrap().emit_immediate(json!({
                        "tipo": "inicio",
                        "total": n_total,
                        "workers": eff_workers,
                        "paralelo": eff_workers > 1,
                        "cache": cache_enabled,
                    }));
                },
                |res| {
                    out_state.lock().unwrap().emit_result(res.clone(), total);
                },
                |orig_idx, extra| {
                    if generate_pdf {
                        if let Some(grid) = extra.spectrogram {
                            let mut g_map = cached_grids.lock().unwrap();
                            if g_map.len() < 128 {
                                g_map.insert(orig_idx, grid);
                            }
                        }
                    }
                },
            )
        }
        #[cfg(not(feature = "lab-telemetry"))]
        run_batch_two_phase_with_options(
            &files,
            mode,
            seconds,
            workers,
            use_cache,
            None,
            &batch_opts,
            |n_total, eff_workers, cache_enabled| {
                out_state.lock().unwrap().emit_immediate(json!({
                    "tipo": "inicio",
                    "total": n_total,
                    "workers": eff_workers,
                    "paralelo": eff_workers > 1,
                    "cache": cache_enabled,
                }));
            },
            |res| {
                out_state.lock().unwrap().emit_result(res.clone(), total);
            },
            |orig_idx, extra| {
                if generate_pdf {
                    if let Some(grid) = extra.spectrogram {
                        let mut g_map = cached_grids.lock().unwrap();
                        if g_map.len() < 128 {
                            g_map.insert(orig_idx, grid);
                        }
                    }
                }
            },
        )
    };

    if generate_pdf {
        let from_cache = summary
            .results
            .iter()
            .filter(|r| r.get("desde_cache").and_then(|v| v.as_bool()).unwrap_or(false))
            .count();
        let mut grids_map = cached_grids.into_inner().unwrap();
        let report = generate_pdf_report_with_options(
            &target,
            &summary.results,
            output_dir.as_deref(),
            pdf_privacy,
            |r| {
                r.get("indice_original")
                    .and_then(|v| v.as_u64())
                    .and_then(|idx| grids_map.remove(&(idx as usize)))
            },
        );
        if report.ok {
            out_state.lock().unwrap().emit_immediate(json!({
                "tipo": "informe",
                "ruta": report.ruta,
                "paginas": report.paginas,
                "total": total,
                "desde_cache": from_cache,
            }));
        } else {
            out_state.lock().unwrap().emit_immediate(json!({
                "tipo": "aviso",
                "mensaje": format!(
                    "could not generate the PDF report: {}",
                    report.error.unwrap_or_else(|| "unknown error".to_string())
                ),
            }));
        }
    }

    out_state.lock().unwrap().emit_immediate(json!({
        "tipo": "fin",
    }));
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    run_cli(&args)
}

fn run_cli(args: &[String]) -> ExitCode {
    let parsed = match parse_cli_args(args) {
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
               flac-verifier-rs --analyze [--mode full|center|seconds] [--seconds N] [--workers N] <path1.flac|.wav|.aiff> ...\n  \
               flac-verifier-rs --batch [--mode full|center|seconds] [--seconds N] [--workers N] <path1.flac|.wav|.aiff> ...\n  \
               flac-verifier-rs --phase1 <path1.flac|.wav|.aiff> ...\n  \
               flac-verifier-rs --phase3a [--mode full|center|seconds] [--seconds N] <path1.flac|.wav|.aiff> ...\n  \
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

    #[cfg(not(feature = "lab-telemetry"))]
    if parsed.lab_telemetry {
        eprintln!(
            "error: --lab-telemetry is not enabled in this build (recompile with `--features lab-telemetry`)"
        );
        return ExitCode::from(2);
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
            parsed.lab_telemetry,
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
            #[cfg(feature = "lab-telemetry")]
            let mut results = if parsed.lab_telemetry {
                analyze_files_parallel_lab(&parsed.files, parsed.mode, parsed.seconds, req_workers)
            } else {
                analyze_files_parallel(&parsed.files, parsed.mode, parsed.seconds, req_workers)
            };
            #[cfg(not(feature = "lab-telemetry"))]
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
            #[cfg(feature = "lab-telemetry")]
            let results = if parsed.lab_telemetry {
                analyze_files_parallel_lab(&parsed.files, parsed.mode, parsed.seconds, req_workers)
            } else {
                analyze_files_parallel(&parsed.files, parsed.mode, parsed.seconds, req_workers)
            };
            #[cfg(not(feature = "lab-telemetry"))]
            let results =
                analyze_files_parallel(&parsed.files, parsed.mode, parsed.seconds, req_workers);
            let mut out = BufWriter::with_capacity(64 * 1024, io::stdout().lock());
            for result in results {
                write_line_buf(&mut out, result);
            }
            let _ = out.flush();
        }
        CliMode::Phase3Metrics => {
            let mut out = BufWriter::with_capacity(64 * 1024, io::stdout().lock());
            for path in parsed.files {
                #[cfg(feature = "lab-telemetry")]
                let result = if parsed.lab_telemetry {
                    analyze_file_phase3a_lab(&path, parsed.mode, parsed.seconds)
                } else {
                    analyze_file_phase3a(&path, parsed.mode, parsed.seconds)
                };
                #[cfg(not(feature = "lab-telemetry"))]
                let result = analyze_file_phase3a(&path, parsed.mode, parsed.seconds);
                write_line_buf(&mut out, result);
            }
            let _ = out.flush();
        }
        CliMode::Phase1 => {
            let mut out = BufWriter::with_capacity(64 * 1024, io::stdout().lock());
            for path in parsed.files {
                let result = analyze_file_phase1(&path);
                match serde_json::to_writer(&mut out, &result) {
                    Ok(()) => {
                        let _ = out.write_all(b"\n");
                    }
                    Err(err) => {
                        eprintln!("serialization error for {}: {err}", path.display());
                        return ExitCode::FAILURE;
                    }
                }
            }
            let _ = out.flush();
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

    #[test]
    fn lab_telemetry_flag_forces_no_cache_and_gates_on_feature() {
        let p = parse_cli_args(&sv(&["--path", "/music/album", "--lab-telemetry"])).unwrap();
        assert!(p.lab_telemetry);
        assert!(!p.use_cache);

        let p_def = parse_cli_args(&sv(&["--path", "/music/album"])).unwrap();
        assert!(!p_def.lab_telemetry);
        assert!(p_def.use_cache);

        #[cfg(not(feature = "lab-telemetry"))]
        {
            let code = run_cli(&sv(&["--lab-telemetry", "--analyze", "missing.flac"]));
            assert_eq!(code, ExitCode::from(2));
        }

        #[cfg(feature = "lab-telemetry")]
        {
            fn crc8(data: &[u8]) -> u8 {
                let mut c = 0u8;
                for &b in data {
                    c ^= b;
                    for _ in 0..8 {
                        c = if (c & 0x80) != 0 { (c << 1) ^ 0x07 } else { c << 1 };
                    }
                }
                c
            }
            fn crc16(data: &[u8]) -> u16 {
                let mut c = 0u16;
                for &b in data {
                    c ^= (b as u16) << 8;
                    for _ in 0..8 {
                        c = if (c & 0x8000) != 0 { (c << 1) ^ 0x8005 } else { c << 1 };
                    }
                }
                c
            }
            let sr = 44100u32;
            let n_frames = 4096usize;
            let mut out = Vec::new();
            out.extend_from_slice(b"fLaC");
            out.push(0x80); // last metadata block, STREAMINFO (0)
            out.extend_from_slice(&34u32.to_be_bytes()[1..4]);
            out.extend_from_slice(&4096u16.to_be_bytes());
            out.extend_from_slice(&4096u16.to_be_bytes());
            out.extend_from_slice(&[0u8; 6]);
            let packed: u64 = ((sr as u64) << 44) | ((2u64 - 1) << 41) | ((16u64 - 1) << 36) | (n_frames as u64);
            out.extend_from_slice(&packed.to_be_bytes());
            out.extend_from_slice(&[0u8; 16]); // unset MD5

            let f_start = out.len();
            out.extend_from_slice(&[0xFF, 0xF8, (7u8 << 4) | 9u8, (1u8 << 4) | (4u8 << 1), 0x00]);
            out.extend_from_slice(&((n_frames - 1) as u16).to_be_bytes());
            let c8 = crc8(&out[f_start..]);
            out.push(c8);
            for ch in 0..2usize {
                out.push(0x02); // verbatim subframe
                for i in 0..n_frames {
                    let t = (i as f64) / (sr as f64);
                    let v = (12000.0 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()).round() as i16;
                    let s = if ch == 0 { v } else { -v };
                    out.extend_from_slice(&s.to_be_bytes());
                }
            }
            let c16 = crc16(&out[f_start..]);
            out.extend_from_slice(&c16.to_be_bytes());

            let dir = std::env::temp_dir().join(format!("fv_cli_lab_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let flac_path = dir.join("tone.flac");
            std::fs::write(&flac_path, out).unwrap();
            let s_path = flac_path.to_string_lossy().into_owned();
            assert_eq!(run_cli(&sv(&["--analyze", "--no-cache", &s_path])), ExitCode::SUCCESS);
            assert_eq!(run_cli(&sv(&["--analyze", "--lab-telemetry", &s_path])), ExitCode::SUCCESS);
            assert_eq!(run_cli(&sv(&["--batch", "--lab-telemetry", &s_path])), ExitCode::SUCCESS);
            assert_eq!(run_cli(&sv(&["--phase3a", "--lab-telemetry", &s_path])), ExitCode::SUCCESS);
            assert_eq!(run_cli(&sv(&["--path", &s_path, "--lab-telemetry"])), ExitCode::SUCCESS);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
