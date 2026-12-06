// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Per-track result cache with atomic Windows-safe replacement and JSON sanitization.
//!
//! Mirrors `_motor_cache.py` (`CACHE_SCHEMA_VERSION = "2.10.0"`, centralized OS
//! cache directory under `%LOCALAPPDATA%\FLAC_Verifier\cache\<bucket_hash>\_cache`,
//! file identity `(size, mtime_ns, md5)`, and bounded retry on Windows `rename`
//! sharing locks).

use std::env;
use std::fs::{self, File};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};

use crate::flac_io::{hex_lower, normalize_path_fs, retry_io};
use crate::spectral::SpectralMode;
use crate::ENGINE_VERSION;

pub const CACHE_SCHEMA_VERSION: &str = "2.10.0";
pub const CACHE_ENV_VAR: &str = "FLAC_VERIFIER_CACHE_DIR";

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_compress(h: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            block[4 * i],
            block[4 * i + 1],
            block[4 * i + 2],
            block[4 * i + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let t1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);

        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
    h[4] = h[4].wrapping_add(e);
    h[5] = h[5].wrapping_add(f);
    h[6] = h[6].wrapping_add(g);
    h[7] = h[7].wrapping_add(hh);
}

/// Streaming pure-Rust SHA-256 (FIPS 180-4) hasher with zero external crates.
#[derive(Clone)]
pub struct Sha256Hasher {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256Hasher {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                sha256_compress(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let block: &[u8; 64] = data[..64].try_into().unwrap();
            sha256_compress(&mut self.state, block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            sha256_compress(&mut self.state, &block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        sha256_compress(&mut self.state, &block);

        let mut out = [0u8; 32];
        for (i, &word) in self.state.iter().enumerate() {
            out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

/// Pure-Rust SHA-256 (FIPS 180-4) used for 16-char album bucket hashes.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256Hasher::new();
    h.update(data);
    h.finalize()
}

/// Replaces any non-finite JSON numbers (impossible via standard `serde_json`
/// construction, but defensively enforced) so emitted JSON never contains NaN/Inf.
pub fn sanitize_json_value(val: &mut Value) {
    match val {
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    *val = Value::Null;
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                sanitize_json_value(item);
            }
        }
        Value::Object(map) => {
            for v in map.values_mut() {
                sanitize_json_value(v);
            }
        }
        _ => {}
    }
}

/// Serializes one JSON value safely, guaranteeing valid JSON with no NaN/Infinity.
pub fn to_json_line(mut val: Value) -> String {
    sanitize_json_value(&mut val);
    serde_json::to_string(&val).unwrap_or_else(|e| {
        json!({
            "tipo": "error",
            "mensaje": format!("result is not serialisable: {e}"),
        })
        .to_string()
    })
}

/// Centralized OS user cache root matching `_motor_cache.py::cache_root`.
pub fn cache_root() -> PathBuf {
    if let Ok(env_dir) = env::var(CACHE_ENV_VAR) {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    #[cfg(windows)]
    {
        if let Ok(base) = env::var("LOCALAPPDATA")
            .or_else(|_| env::var("APPDATA"))
            .or_else(|_| env::var("USERPROFILE").map(|u| format!(r"{u}\AppData\Local")))
        {
            return PathBuf::from(base).join("FLAC_Verifier").join("cache_rs");
        }
        PathBuf::from("FLAC_Verifier_cache_rs")
    }
    #[cfg(target_os = "macos")]
    {
        let home = env::var("HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| ".".to_string());
        PathBuf::from(home)
            .join("Library")
            .join("Caches")
            .join("FLAC_Verifier")
            .join("cache_rs")
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let base = env::var("XDG_CACHE_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                let home = env::var("HOME")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| ".".to_string());
                format!("{home}/.cache")
            });
        PathBuf::from(base).join("flac-verifier").join("cache_rs")
    }
}

/// Lexically normalizes `.` and `..` components without requiring disk access.
fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Stable 16-hex-char SHA-256 hash of the normalized album parent directory.
pub fn album_bucket_hash(audio_path: &Path) -> String {
    let abs = if audio_path.is_absolute() {
        audio_path.to_path_buf()
    } else {
        env::current_dir()
            .map(|cwd| cwd.join(audio_path))
            .unwrap_or_else(|_| audio_path.to_path_buf())
    };
    let clean = normalize_lexical(&abs);
    let parent = clean.parent().unwrap_or_else(|| Path::new(""));
    #[cfg(windows)]
    let norm = {
        let mut s = parent.to_string_lossy().replace('/', r"\").to_lowercase();
        while s.ends_with('\\') && s.len() > 3 {
            s.pop();
        }
        s
    };
    #[cfg(not(windows))]
    let norm = parent.to_string_lossy().into_owned();
    let digest = sha256_bytes(norm.as_bytes());
    hex_lower(&digest[..8])
}

fn mode_name(mode: SpectralMode) -> &'static str {
    match mode {
        SpectralMode::Full => "full",
        SpectralMode::Center => "center",
        SpectralMode::Seconds => "seconds",
    }
}

pub fn cache_path(audio_path: &Path, mode: SpectralMode, seconds: Option<f64>) -> PathBuf {
    let fname = audio_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let sec_tag = match seconds {
        Some(s) if s > 0.0 => {
            if (s - s.round()).abs() < 1e-9 {
                format!("{}", s.round() as i64)
            } else {
                format!("{s}")
            }
        }
        _ => String::new(),
    };
    let key = format!("{}{}", mode_name(mode), sec_tag);
    cache_root()
        .join(album_bucket_hash(audio_path))
        .join("_cache")
        .join(format!("{fname}.{key}.json"))
}

#[inline]
fn extract_size_mtime(meta: &fs::Metadata) -> (u64, u64) {
    let size = meta.len();
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    (size, mtime_ns)
}

#[inline]
fn normalized_seconds_value(seconds: Option<f64>) -> Option<SecondsKey> {
    match seconds {
        Some(s) if s > 0.0 => {
            if (s - s.round()).abs() < 1e-9 {
                Some(SecondsKey::Int(s.round() as i64))
            } else {
                Some(SecondsKey::Float(s))
            }
        }
        _ => None,
    }
}

#[derive(Copy, Clone)]
enum SecondsKey {
    Int(i64),
    Float(f64),
}

impl Serialize for SecondsKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match *self {
            SecondsKey::Int(i) => serializer.serialize_i64(i),
            SecondsKey::Float(f) => serializer.serialize_f64(f),
        }
    }
}

#[derive(Serialize)]
struct CacheIdentity<'a> {
    tamano: u64,
    mtime_ns: u64,
    md5_hex: Option<&'a str>,
}

#[derive(Serialize)]
struct CacheClave<'a> {
    motor: &'static str,
    esquema: &'static str,
    modo: &'a str,
    seconds: Option<SecondsKey>,
}

#[derive(Serialize)]
struct CacheWriteEnvelope<'a> {
    identidad: CacheIdentity<'a>,
    clave: CacheClave<'a>,
    render: String,
    resultado: &'a Value,
}

#[inline]
fn matches_identity(
    ident_val: Option<&Value>,
    size: u64,
    mtime_ns: u64,
    md5_hex: Option<&str>,
) -> bool {
    let Some(obj) = ident_val.and_then(|v| v.as_object()) else {
        return false;
    };
    if obj.len() != 3 {
        return false;
    }
    if obj.get("tamano").and_then(|v| v.as_u64()) != Some(size) {
        return false;
    }
    if obj.get("mtime_ns").and_then(|v| v.as_u64()) != Some(mtime_ns) {
        return false;
    }
    match (obj.get("md5_hex"), md5_hex) {
        (Some(Value::Null), None) => true,
        (Some(Value::String(s)), Some(expected)) => s == expected,
        _ => false,
    }
}

#[inline]
fn matches_clave(clave_val: Option<&Value>, mode: SpectralMode, seconds: Option<f64>) -> bool {
    let Some(obj) = clave_val.and_then(|v| v.as_object()) else {
        return false;
    };
    if obj.len() != 4 {
        return false;
    }
    if obj.get("motor").and_then(|v| v.as_str()) != Some(ENGINE_VERSION) {
        return false;
    }
    if obj.get("esquema").and_then(|v| v.as_str()) != Some(CACHE_SCHEMA_VERSION) {
        return false;
    }
    if obj.get("modo").and_then(|v| v.as_str()) != Some(mode_name(mode)) {
        return false;
    }
    match (obj.get("seconds"), normalized_seconds_value(seconds)) {
        (Some(Value::Null), None) => true,
        (Some(v), Some(SecondsKey::Int(i))) => v.as_i64() == Some(i),
        (Some(v), Some(SecondsKey::Float(f))) => v.as_f64() == Some(f),
        _ => false,
    }
}

/// Looks up a valid cached result reusing pre-computed cache path and file metadata when available.
pub(crate) fn read_cache_with_meta(
    path: &Path,
    cpath_opt: Option<&Path>,
    meta_opt: Option<&fs::Metadata>,
    md5_hex: Option<&str>,
    mode: SpectralMode,
    seconds: Option<f64>,
) -> Option<Value> {
    let owned_cpath;
    let cpath = match cpath_opt {
        Some(p) => p,
        None => {
            owned_cpath = normalize_path_fs(&cache_path(path, mode, seconds));
            &owned_cpath
        }
    };
    let raw = fs::read(cpath).ok()?;
    let mut entry: Value = serde_json::from_slice(&raw).ok()?;
    let obj = entry.as_object_mut()?;

    let owned_meta;
    let meta = match meta_opt {
        Some(m) => m,
        None => {
            let norm = normalize_path_fs(path);
            owned_meta = retry_io(|| fs::metadata(&norm)).ok()?;
            &owned_meta
        }
    };
    let (size, mtime_ns) = extract_size_mtime(meta);

    if !matches_identity(obj.get("identidad"), size, mtime_ns, md5_hex) {
        return None;
    }
    if !matches_clave(obj.get("clave"), mode, seconds) {
        return None;
    }

    let mut res_val = obj.remove("resultado")?;
    let res = res_val.as_object_mut()?;
    {
        let esp = res.get("esp")?.as_object()?;
        let _ = esp;
        for nested in ["clip", "bdi", "md5", "meta"] {
            if let Some(v) = res.get(nested) {
                if !v.is_null() && !v.is_object() {
                    return None;
                }
            }
        }
        for list_k in ["problemas", "notes"] {
            if let Some(v) = res.get(list_k) {
                if !v.is_array() {
                    return None;
                }
            }
        }
    }

    res.insert("ruta".into(), json!(path.to_string_lossy().into_owned()));
    res.insert(
        "archivo".into(),
        json!(path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()),
    );
    res.insert("desde_cache".into(), json!(true));
    if let Some(Value::Object(esp_mut)) = res.get_mut("esp") {
        esp_mut.insert("espectrograma".into(), Value::Null);
        esp_mut.remove("espectrograma_error");
    }
    Some(res_val)
}

/// Looks up a valid cached result for `(path, md5_hex, mode, seconds)`.
pub fn read_cache(
    path: &Path,
    md5_hex: Option<&str>,
    mode: SpectralMode,
    seconds: Option<f64>,
) -> Option<Value> {
    read_cache_with_meta(path, None, None, md5_hex, mode, seconds)
}

fn replace_with_retries(src: &Path, dst: &Path) -> std::io::Result<()> {
    let attempts = 3usize;
    let wait = Duration::from_millis(15);
    for attempt in 0..attempts {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(err) => {
                #[cfg(windows)]
                let retryable = err.kind() == ErrorKind::PermissionDenied
                    || matches!(err.raw_os_error(), Some(5 | 32 | 33));
                #[cfg(not(windows))]
                let retryable = err.kind() == ErrorKind::PermissionDenied;
                if attempt + 1 >= attempts || !retryable {
                    return Err(err);
                }
                thread::sleep(wait);
            }
        }
    }
    unreachable!()
}

/// Atomically writes one track result to the cache reusing pre-computed cache path and metadata.
pub(crate) fn write_cache_with_meta(
    path: &Path,
    cpath_opt: Option<&Path>,
    meta_opt: Option<&fs::Metadata>,
    md5_hex: Option<&str>,
    mode: SpectralMode,
    seconds: Option<f64>,
    result: &Value,
) {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let owned_meta;
    let meta = match meta_opt {
        Some(m) => m,
        None => {
            let norm = normalize_path_fs(path);
            let Ok(m) = retry_io(|| fs::metadata(&norm)) else {
                return;
            };
            owned_meta = m;
            &owned_meta
        }
    };
    let (size, mtime_ns) = extract_size_mtime(meta);

    let owned_dst;
    let dst = match cpath_opt {
        Some(p) => p,
        None => {
            owned_dst = normalize_path_fs(&cache_path(path, mode, seconds));
            &owned_dst
        }
    };
    let Some(parent) = dst.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }

    let envelope = CacheWriteEnvelope {
        identidad: CacheIdentity {
            tamano: size,
            mtime_ns,
            md5_hex,
        },
        clave: CacheClave {
            motor: ENGINE_VERSION,
            esquema: CACHE_SCHEMA_VERSION,
            modo: mode_name(mode),
            seconds: normalized_seconds_value(seconds),
        },
        render: format!("v{ENGINE_VERSION}-rust"),
        resultado: result,
    };

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp = PathBuf::from(format!("{}.{}.{}.tmp", dst.to_string_lossy(), pid, seq));

    let write_ok = (|| -> std::io::Result<()> {
        let f = File::create(&tmp)?;
        let mut bw = BufWriter::with_capacity(16 * 1024, f);
        serde_json::to_writer(&mut bw, &envelope)
            .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))?;
        bw.flush()?;
        Ok(())
    })();

    if write_ok.is_ok() {
        if replace_with_retries(&tmp, dst).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

/// Atomically writes one track result to the cache; errors never abort analysis.
pub fn write_cache(
    path: &Path,
    md5_hex: Option<&str>,
    mode: SpectralMode,
    seconds: Option<f64>,
    result: &Value,
) {
    write_cache_with_meta(path, None, None, md5_hex, mode, seconds, result);
}

#[cfg(test)]
pub(crate) static TEST_CACHE_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_abc_vector() {
        let digest = sha256_bytes(b"abc");
        assert_eq!(
            hex_lower(&digest),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn cache_roundtrip_and_invalidation() {
        let _guard = TEST_CACHE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join(format!("fv_cache_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fake_audio = dir.join("track01.flac");
        fs::write(&fake_audio, b"fLaCdummy").unwrap();

        env::set_var(CACHE_ENV_VAR, dir.join("cache_store"));
        let res = json!({
            "archivo": "track01.flac",
            "ruta": fake_audio.to_string_lossy(),
            "veredicto": "GENUINE LOSSLESS",
            "score": 0.9,
            "problemas": [],
            "notes": [],
            "esp": {"techo_hz": 21000},
        });
        write_cache(&fake_audio, Some("abcd"), SpectralMode::Full, None, &res);

        let hit = read_cache(&fake_audio, Some("abcd"), SpectralMode::Full, None);
        assert!(hit.is_some());
        assert_eq!(hit.unwrap().get("desde_cache"), Some(&json!(true)));

        // Different MD5 or different mode must miss.
        assert!(read_cache(&fake_audio, Some("ffff"), SpectralMode::Full, None).is_none());
        assert!(read_cache(&fake_audio, Some("abcd"), SpectralMode::Center, None).is_none());

        env::remove_var(CACHE_ENV_VAR);
        let _ = fs::remove_dir_all(&dir);
    }
}
