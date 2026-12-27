// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Offline album artwork extractor and `320x320` thumbnail cache.
//!
//! Direct port of `covers.py` with zero C dependencies:
//!   1. Embedded FLAC `METADATA_BLOCK_PICTURE` (`type == 3` Front Cover first).
//!   2. Folder sidecars (`cover`, `folder`, `front`, `album`, `artwork` with
//!      `.jpg`, `.jpeg`, `.png`, `.webp`, or `.bmp`).
//!   3. Content-addressed 16-hex SHA-256 deduplication and atomic writes.
//!
//! New thumbnails are encoded as compact `320x320` RGB JPEG (`Q=85`, `.jpg`),
//! while legacy `.webp` thumbnails cached by Python v3.0.x remain directly
//! readable and served with magic-byte `Content-Type` detection via `fvcover`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use flac_verifier_core::audio_io::{is_supported_audio_filename, read_audio_pictures};
use flac_verifier_core::batch::natural_sort_key;
use flac_verifier_core::cache::sha256_bytes;
use flac_verifier_core::flac_io::{hex_lower, FlacPicture};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ColorType, ImageReader, Rgb, RgbImage};

use crate::paths::{default_covers_dir, normalize_path};

pub const COVER_SIZE: u32 = 320;
pub const JPEG_QUALITY: u8 = 85;
pub const MAX_IMAGE_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_IMAGE_PIXELS: u64 = 40_000_000;
const ALPHA_BACKDROP_RGB: [u8; 3] = [21, 25, 29];

const SIDECAR_STEMS: &[&str] = &["cover", "folder", "front", "album", "artwork"];
const SIDECAR_EXTS: &[&str] = &[".jpg", ".jpeg", ".png", ".webp", ".bmp"];

static COVER_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Short content-addressed SHA-256 identifier (16 lowercase hex chars).
pub fn cover_hash_for_bytes(raw_bytes: &[u8]) -> String {
    let full = hex_lower(&sha256_bytes(raw_bytes));
    full[..16].to_string()
}

pub fn is_safe_hash(value: &str) -> bool {
    value.len() >= 16
        && value.len() <= 64
        && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns the cached cover path (`.webp` from Python v3.0.x or `.jpg` from Rust v4)
/// on disk if it exists, is not a symlink, and is non-empty.
pub fn cover_file_path(cover_hash: &str, cache_dir: Option<&str>) -> Option<PathBuf> {
    if !is_safe_hash(cover_hash) {
        return None;
    }
    let root = match cache_dir {
        Some(d) if !d.trim().is_empty() => normalize_path(d),
        _ => default_covers_dir(None),
    };
    let lower = cover_hash.to_ascii_lowercase();
    for ext in ["webp", "jpg"] {
        let candidate = PathBuf::from(&root).join(format!("{lower}.{ext}"));
        if let Ok(m) = fs::symlink_metadata(&candidate) {
            if !m.file_type().is_symlink() && m.is_file() && m.len() > 0 {
                return Some(candidate);
            }
        }
    }
    None
}

fn encode_cover_bytes(raw_bytes: &[u8], dest_path: &Path) -> bool {
    if raw_bytes.is_empty() || raw_bytes.len() > MAX_IMAGE_BYTES {
        return false;
    }
    let reader = match ImageReader::new(Cursor::new(raw_bytes)).with_guessed_format() {
        Ok(r) => r,
        Err(_) => return false,
    };
    if let Ok((w, h)) = reader.into_dimensions() {
        if w == 0 || h == 0 || (w as u64) * (h as u64) > MAX_IMAGE_PIXELS {
            return false;
        }
    }
    let reader = match ImageReader::new(Cursor::new(raw_bytes)).with_guessed_format() {
        Ok(r) => r,
        Err(_) => return false,
    };
    let img = match reader.decode() {
        Ok(i) => i,
        Err(_) => return false,
    };
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || (w as u64) * (h as u64) > MAX_IMAGE_PIXELS {
        return false;
    }

    // Center-crop to square (matches `ImageOps.fit(..., centering=(0.5, 0.5))`) then Lanczos3 resize.
    let side = w.min(h);
    let x0 = (w - side) / 2;
    let y0 = (h - side) / 2;
    let cropped = img.crop_imm(x0, y0, side, side);
    let resized = cropped.resize_exact(COVER_SIZE, COVER_SIZE, FilterType::Lanczos3);

    // Fast path for opaque RGB/JPEG covers: skip RGBA8 allocation and 102,400-pixel alpha-blend loop.
    let rgb_out: RgbImage = if !resized.color().has_alpha() {
        resized.into_rgb8()
    } else {
        // Composite alpha onto dark neutral backdrop `#15191d` so transparent PNGs render cleanly.
        let rgba = resized.to_rgba8();
        let mut out = RgbImage::new(COVER_SIZE, COVER_SIZE);
        for (x, y, px) in rgba.enumerate_pixels() {
            let a = px[3] as u32;
            let inv = 255 - a;
            let r = ((px[0] as u32 * a + ALPHA_BACKDROP_RGB[0] as u32 * inv + 127) / 255) as u8;
            let g = ((px[1] as u32 * a + ALPHA_BACKDROP_RGB[1] as u32 * inv + 127) / 255) as u8;
            let b = ((px[2] as u32 * a + ALPHA_BACKDROP_RGB[2] as u32 * inv + 127) / 255) as u8;
            out.put_pixel(x, y, Rgb([r, g, b]));
        }
        out
    };

    // Encode as compact 320x320 lossy JPEG (Q=85, ~14-22 KB vs ~200 KB lossless VP8L
    // from pure-Rust `image-webp`), keeping 100% pure-Rust zero-C dependencies.
    let mut encoded_bytes: Vec<u8> = Vec::with_capacity(24 * 1024);
    let mut encoder = JpegEncoder::new_with_quality(&mut encoded_bytes, JPEG_QUALITY);
    if encoder
        .encode(rgb_out.as_raw(), COVER_SIZE, COVER_SIZE, ColorType::Rgb8.into())
        .is_err()
        || encoded_bytes.is_empty()
    {
        return false;
    }

    let Some(folder) = dest_path.parent() else {
        return false;
    };
    if fs::create_dir_all(folder).is_err() {
        return false;
    }
    let id = COVER_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = folder.join(format!(".cover-{}-{id}.jpg", std::process::id()));
    let write_ok = File::create(&tmp).and_then(|mut f| {
        f.write_all(&encoded_bytes)?;
        f.flush()
    });
    if write_ok.is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    if fs::rename(&tmp, dest_path).is_err() {
        let _ = fs::remove_file(dest_path);
        if fs::rename(&tmp, dest_path).is_err() {
            let _ = fs::remove_file(&tmp);
            return false;
        }
    }
    true
}

/// Caches raw image bytes as a content-addressed `320x320` thumbnail (reusing any
/// existing `.webp` cache from Python v3.0.x or `.jpg` from Rust v4).
pub fn cache_cover_bytes(raw_bytes: &[u8], cache_dir: Option<&str>) -> Option<String> {
    if raw_bytes.is_empty() || raw_bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let digest = cover_hash_for_bytes(raw_bytes);
    if cover_file_path(&digest, cache_dir).is_some() {
        return Some(digest);
    }
    let root = match cache_dir {
        Some(d) if !d.trim().is_empty() => normalize_path(d),
        _ => default_covers_dir(None),
    };
    let dest = PathBuf::from(root).join(format!("{digest}.jpg"));
    if encode_cover_bytes(raw_bytes, &dest) {
        Some(digest)
    } else {
        None
    }
}

fn find_sidecar_candidates(album_folder: &str) -> Vec<PathBuf> {
    let dir = flac_verifier_core::flac_io::normalize_path_fs(Path::new(album_folder));
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut by_key: HashMap<(String, String), PathBuf> = HashMap::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let ext = path
            .extension()
            .map(|s| format!(".{}", s.to_string_lossy().to_ascii_lowercase()))
            .unwrap_or_default();
        if SIDECAR_STEMS.contains(&stem.as_str()) && SIDECAR_EXTS.contains(&ext.as_str()) {
            by_key.entry((stem, ext)).or_insert(path);
        }
    }
    let mut ordered = Vec::new();
    for stem in SIDECAR_STEMS {
        for ext in SIDECAR_EXTS {
            if let Some(p) = by_key.get(&((*stem).to_string(), (*ext).to_string())) {
                ordered.push(p.clone());
            }
        }
    }
    ordered
}

fn read_sidecar_bytes(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    let size = meta.len() as usize;
    if size == 0 || size > MAX_IMAGE_BYTES {
        return None;
    }
    let f = File::open(path).ok()?;
    let mut buf = Vec::with_capacity(size);
    f.take((MAX_IMAGE_BYTES + 1) as u64).read_to_end(&mut buf).ok()?;
    if buf.len() > MAX_IMAGE_BYTES {
        return None;
    }
    Some(buf)
}

/// Extracts and caches one `320x320` cover for an album folder.
pub fn extract_album_cover(
    album_folder: &str,
    flac_paths: Option<&[String]>,
    cache_dir: Option<&str>,
) -> Option<String> {
    extract_album_cover_with_options(album_folder, flac_paths, cache_dir, true)
}

/// Extracts and caches one `320x320` cover for an album group.
///
/// When `allow_sidecar` is `false` (used when a flat directory contains tracks
/// from multiple distinct albums), only embedded `METADATA_BLOCK_PICTURE` art
/// from that group's tracks is used so a stray `cover.jpg` cannot stamp onto
/// unrelated albums.
/// Pre-parsed embedded picture status from a single-open FLAC header scan.
#[derive(Debug, Clone, Copy)]
pub enum PreloadedCover<'a> {
    /// Header bundle was not captured; fall back to `read_flac_pictures`.
    NotCaptured,
    /// Header bundle was captured and confirmed no valid embedded picture exists.
    NoneInFile,
    /// Front-cover (or first fallback) picture extracted during the single open.
    Picture(&'a FlacPicture),
}

pub fn extract_album_cover_with_options(
    album_folder: &str,
    flac_paths: Option<&[String]>,
    cache_dir: Option<&str>,
    allow_sidecar: bool,
) -> Option<String> {
    extract_album_cover_with_preloaded(album_folder, flac_paths, None, cache_dir, allow_sidecar)
}

/// Extracts and caches one `320x320` cover for an album group, reusing preloaded
/// embedded `FlacPicture` metadata captured during the single-open scan pass when
/// available so already-scanned FLAC files do not need to be reopened.
pub fn extract_album_cover_with_preloaded(
    album_folder: &str,
    flac_paths: Option<&[String]>,
    preloaded_covers: Option<&[PreloadedCover<'_>]>,
    cache_dir: Option<&str>,
    allow_sidecar: bool,
) -> Option<String> {
    let folder_norm = normalize_path(album_folder);
    let files: Vec<PathBuf> = if let Some(list) = flac_paths {
        list.iter().map(|p| PathBuf::from(normalize_path(p))).collect()
    } else if let Ok(rd) = fs::read_dir(&folder_norm) {
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                if is_supported_audio_filename(&n) {
                    Some(n)
                } else {
                    None
                }
            })
            .collect();
        names.sort_by_cached_key(|n| natural_sort_key(n));
        names
            .into_iter()
            .map(|n| PathBuf::from(&folder_norm).join(n))
            .collect()
    } else {
        Vec::new()
    };

    // 1. Embedded FLAC METADATA_BLOCK_PICTURE (stops at first valid decodable cover).
    let mut seen_digests: HashSet<String> = HashSet::new();
    for (idx, flac_path) in files.iter().enumerate() {
        let pre = preloaded_covers
            .and_then(|arr| arr.get(idx))
            .copied()
            .unwrap_or(PreloadedCover::NotCaptured);
        match pre {
            PreloadedCover::Picture(pic) => {
                let digest = cover_hash_for_bytes(&pic.data);
                if seen_digests.insert(digest) {
                    if let Some(cached) = cache_cover_bytes(&pic.data, cache_dir) {
                        return Some(cached);
                    }
                }
                // Preloaded first picture failed to decode (corrupt image); fall back
                // to full picture scan in case another picture block in this file is valid.
                for fallback_pic in read_audio_pictures(flac_path, MAX_IMAGE_BYTES) {
                    let d = cover_hash_for_bytes(&fallback_pic.data);
                    if !seen_digests.insert(d) {
                        continue;
                    }
                    if let Some(cached) = cache_cover_bytes(&fallback_pic.data, cache_dir) {
                        return Some(cached);
                    }
                }
            }
            PreloadedCover::NoneInFile => {
                // Header bundle already checked this file and found no valid embedded picture.
            }
            PreloadedCover::NotCaptured => {
                for pic in read_audio_pictures(flac_path, MAX_IMAGE_BYTES) {
                    let digest = cover_hash_for_bytes(&pic.data);
                    if !seen_digests.insert(digest) {
                        continue;
                    }
                    if let Some(cached) = cache_cover_bytes(&pic.data, cache_dir) {
                        return Some(cached);
                    }
                }
            }
        }
    }

    // 2. Sidecar files in the album directory (disabled for split flat folders).
    if allow_sidecar {
        for sidecar in find_sidecar_candidates(&folder_norm) {
            if let Some(raw) = read_sidecar_bytes(&sidecar) {
                if let Some(cached) = cache_cover_bytes(&raw, cache_dir) {
                    return Some(cached);
                }
            }
        }
    }

    None
}

/// Deletes cached `.webp` thumbnails no longer referenced by any album.
pub fn prune_unused_covers(active_hashes: &HashSet<String>, cache_dir: Option<&str>) -> usize {
    let root = match cache_dir {
        Some(d) if !d.trim().is_empty() => normalize_path(d),
        _ => default_covers_dir(None),
    };
    let Ok(rd) = fs::read_dir(&root) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in rd.flatten() {
        let path = entry.path();
        let is_cover_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("webp") || e.eq_ignore_ascii_case("jpg"));
        if !is_cover_ext {
            continue;
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !active_hashes.contains(&stem) && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_compact_jpeg_deduplicates_and_reads_legacy_webp() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("target")
            .join("test_covers");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Build a synthetic 320x240 gradient PNG with alpha in memory.
        let mut png_bytes = Vec::new();
        let img = image::RgbaImage::from_fn(320, 240, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 220])
        });
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();

        let dir_s = dir.to_string_lossy().into_owned();
        let h1 = cache_cover_bytes(&png_bytes, Some(&dir_s)).expect("encode jpeg");
        let h2 = cache_cover_bytes(&png_bytes, Some(&dir_s)).expect("dedup hit");
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 16);
        let p = cover_file_path(&h1, Some(&dir_s)).expect("cached file exists");
        let meta = fs::metadata(&p).unwrap();
        assert!(meta.len() > 256 && meta.len() < 30_000, "compact JPEG expected, got {} B", meta.len());

        // Exercise the opaque fast path (!has_alpha()) with an RGB JPEG input.
        let mut jpg_bytes = Vec::new();
        let rgb_img = RgbImage::from_fn(400, 300, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
        });
        image::DynamicImage::ImageRgb8(rgb_img)
            .write_to(&mut Cursor::new(&mut jpg_bytes), image::ImageFormat::Jpeg)
            .unwrap();
        let h_jpg = cache_cover_bytes(&jpg_bytes, Some(&dir_s)).expect("encode opaque jpeg");
        let p_jpg = cover_file_path(&h_jpg, Some(&dir_s)).expect("cached opaque jpeg exists");
        let decoded_jpg = ImageReader::open(&p_jpg).unwrap().decode().unwrap();
        assert_eq!((decoded_jpg.width(), decoded_jpg.height()), (COVER_SIZE, COVER_SIZE));

        // Legacy Python v3.0.x `.webp` file must also resolve via `cover_file_path` and prune.
        let legacy_hash = "0123456789abcdef";
        let legacy_path = dir.join(format!("{legacy_hash}.webp"));
        fs::write(&legacy_path, b"RIFF\x10\x00\x00\x00WEBPVP8 ").unwrap();
        assert_eq!(cover_file_path(legacy_hash, Some(&dir_s)), Some(legacy_path));

        let pruned = prune_unused_covers(&HashSet::new(), Some(&dir_s));
        assert_eq!(pruned, 3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preloaded_cover_skips_disk_open_and_matches_hash() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("target")
            .join("test_covers_preloaded");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache_dir = dir.join("cache");
        let cache_s = cache_dir.to_string_lossy().into_owned();

        let mut png_bytes = Vec::new();
        let img = RgbImage::from_fn(64, 64, |x, y| Rgb([x as u8, y as u8, 128]));
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();

        let pic = FlacPicture {
            picture_type: 3,
            mime_type: "image/png".to_string(),
            data: png_bytes.clone(),
        };
        let missing_flac = dir.join("nonexistent_track.flac").to_string_lossy().into_owned();
        let preloaded = [PreloadedCover::NoneInFile, PreloadedCover::Picture(&pic)];
        let files = [missing_flac.clone(), missing_flac];
        let hash = extract_album_cover_with_preloaded(
            &dir.to_string_lossy(),
            Some(&files),
            Some(&preloaded),
            Some(&cache_s),
            false,
        )
        .expect("preloaded cover must succeed without opening FLAC on disk");
        assert_eq!(hash, cover_hash_for_bytes(&png_bytes));
        assert!(cover_file_path(&hash, Some(&cache_s)).is_some());

        let _ = fs::remove_dir_all(&dir);
    }
}
