use std::env;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use voxflow_audio::{
    decode_wav_bytes, encode_wav_bytes, read_wav_16khz_mono, SampleRateHz, WavSampleFormat,
};
use voxflow_types::{VoxError, VoxResult};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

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

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Incremental pure-Rust FIPS 180-4 SHA-256 state.
#[derive(Debug, Clone)]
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
    /// Initializes a new FIPS 180-4 SHA-256 hasher.
    pub const fn new() -> Self {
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

    /// Feeds arbitrary bytes into the SHA-256 digest state.
    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            let take = need.min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                compress_sha256_block(&mut self.state, &block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            compress_sha256_block(&mut self.state, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    /// Finalizes the SHA-256 state and returns `(byte_count, lowercase_hex_digest)`.
    pub fn finalize_hex(mut self) -> (u64, String) {
        let total = self.total_bytes;
        let bit_len = total.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;

        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            compress_sha256_block(&mut self.state, &block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        compress_sha256_block(&mut self.state, &block);

        let mut hex = String::with_capacity(64);
        for word in self.state {
            for byte in word.to_be_bytes() {
                use core::fmt::Write as _;
                let _ = write!(&mut hex, "{byte:02x}");
            }
        }
        (total, hex)
    }
}

fn compress_sha256_block(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        let j = i * 4;
        w[i] = u32::from_be_bytes([block[j], block[j + 1], block[j + 2], block[j + 3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let mut a = state[0];
    let mut b = state[1];
    let mut c = state[2];
    let mut d = state[3];
    let mut e = state[4];
    let mut f = state[5];
    let mut g = state[6];
    let mut h = state[7];

    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

/// Computes the 64-character lowercase hexadecimal FIPS 180-4 SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update(data);
    hasher.finalize_hex().1
}

/// Streams `path` through [`Sha256Hasher`] and returns `(size_bytes, sha256_hex)`.
pub fn sha256_file(path: &Path) -> VoxResult<(u64, String)> {
    let mut file = File::open(path).map_err(|err| VoxError::ModelLoad {
        model_id: path.display().to_string(),
        detail: format!("failed opening file for SHA-256: {err}"),
    })?;
    let mut hasher = Sha256Hasher::new();
    let mut chunk = [0u8; 65_536];
    loop {
        let n = file.read(&mut chunk).map_err(|err| VoxError::ModelLoad {
            model_id: path.display().to_string(),
            detail: format!("failed reading file for SHA-256: {err}"),
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&chunk[..n]);
    }
    Ok(hasher.finalize_hex())
}

/// Encodes `input` using RFC 4648 standard Base64 with `=` padding.
pub fn base64_encode(input: &[u8]) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut out = Vec::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(BASE64_ALPHABET[((triple >> 18) & 0x3F) as usize]);
        out.push(BASE64_ALPHABET[((triple >> 12) & 0x3F) as usize]);
        if chunk.len() > 1 {
            out.push(BASE64_ALPHABET[((triple >> 6) & 0x3F) as usize]);
        } else {
            out.push(b'=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_ALPHABET[(triple & 0x3F) as usize]);
        } else {
            out.push(b'=');
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Decodes RFC 4648 standard Base64 (ignoring ASCII whitespace).
pub fn base64_decode(encoded: &str) -> VoxResult<Vec<u8>> {
    let filtered: Vec<u8> = encoded
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if filtered.is_empty() {
        return Ok(Vec::new());
    }
    if filtered.len() % 4 != 0 {
        return Err(VoxError::InvalidValue {
            field: "base64",
            reason: format!("invalid base64 length {}", filtered.len()),
        });
    }
    let mut out = Vec::with_capacity((filtered.len() / 4) * 3);
    for quad in filtered.chunks_exact(4) {
        let d0 = decode_b64_char(quad[0])?;
        let d1 = decode_b64_char(quad[1])?;
        let pad2 = quad[2] == b'=';
        let pad3 = quad[3] == b'=';
        if pad2 && !pad3 {
            return Err(VoxError::InvalidValue {
                field: "base64",
                reason: "invalid base64 padding".to_owned(),
            });
        }
        let d2 = if pad2 { 0 } else { decode_b64_char(quad[2])? };
        let d3 = if pad3 { 0 } else { decode_b64_char(quad[3])? };
        let triple = (u32::from(d0) << 18)
            | (u32::from(d1) << 12)
            | (u32::from(d2) << 6)
            | u32::from(d3);
        out.push(((triple >> 16) & 0xFF) as u8);
        if !pad2 {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if !pad3 {
            out.push((triple & 0xFF) as u8);
        }
    }
    Ok(out)
}

fn decode_b64_char(b: u8) -> VoxResult<u8> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(VoxError::InvalidValue {
            field: "base64",
            reason: format!("invalid base64 byte 0x{b:02x}"),
        }),
    }
}

/// Returns current wall-clock Unix epoch timestamp in milliseconds.
pub fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn next_temp_suffix() -> String {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}.{}.{}", std::process::id(), unix_now_ms(), seq)
}

/// Creates `dir` (and parents) and sets `0700` permissions on Unix when `private_0700` is true.
pub fn ensure_dir_with_mode(dir: &Path, private_0700: bool) -> VoxResult<()> {
    fs::create_dir_all(dir).map_err(|err| VoxError::InvalidValue {
        field: "dir",
        reason: format!("failed creating directory '{}': {err}", dir.display()),
    })?;
    #[cfg(unix)]
    if private_0700 {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = private_0700;
    Ok(())
}

/// Atomically writes `bytes` to `target_path` via sibling temp file, `sync_all`, optional `0600` chmod, and rename.
pub fn write_bytes_atomic(target_path: &Path, bytes: &[u8], private_0600: bool) -> VoxResult<()> {
    if let Some(parent) = target_path.parent() {
        if !parent.as_os_str().is_empty() {
            ensure_dir_with_mode(parent, private_0600)?;
        }
    }
    let file_name = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file.tmp");
    let tmp_path = target_path.with_file_name(format!(".{file_name}.tmp.{}", next_temp_suffix()));
    {
        let mut f = File::create(&tmp_path).map_err(|err| VoxError::InvalidValue {
            field: "write_bytes_atomic",
            reason: format!("failed creating temp file '{}': {err}", tmp_path.display()),
        })?;
        #[cfg(unix)]
        if private_0600 {
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
        }
        #[cfg(not(unix))]
        let _ = private_0600;
        f.write_all(bytes)
            .and_then(|()| f.sync_all())
            .map_err(|err| VoxError::InvalidValue {
                field: "write_bytes_atomic",
                reason: format!("failed syncing temp file '{}': {err}", tmp_path.display()),
            })?;
    }
    fs::rename(&tmp_path, target_path).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        VoxError::InvalidValue {
            field: "write_bytes_atomic",
            reason: format!(
                "failed atomic rename '{}' -> '{}': {err}",
                tmp_path.display(),
                target_path.display()
            ),
        }
    })
}

/// Resolves the zero-config VoxFlow writable state directory.
pub fn resolve_default_state_dir() -> PathBuf {
    if let Some(override_dir) = env::var_os("VOXFLOW_STATE_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(override_dir);
    }
    if cfg!(target_os = "macos") {
        if let Some(home) = env::var_os("HOME").filter(|s| !s.is_empty()) {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("VoxFlow");
        }
    } else if cfg!(target_os = "windows") {
        if let Some(local) = env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) {
            return PathBuf::from(local).join("VoxFlow");
        }
    } else {
        if let Some(xdg) = env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
            return PathBuf::from(xdg).join("voxflow");
        }
        if let Some(home) = env::var_os("HOME").filter(|s| !s.is_empty()) {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("voxflow");
        }
    }
    env::temp_dir().join("voxflow-state")
}

/// Resolves the default user evaluation dataset directory (`VOXFLOW_EVAL_SET_DIR` or `<state_dir>/eval-set`).
pub fn resolve_default_eval_set_dir() -> PathBuf {
    if let Some(override_dir) = env::var_os("VOXFLOW_EVAL_SET_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(override_dir);
    }
    resolve_default_state_dir().join("eval-set")
}

fn find_executable(candidates: &[&str]) -> Option<PathBuf> {
    for &cand in candidates {
        let p = Path::new(cand);
        if p.is_absolute() {
            if p.is_file() {
                return Some(p.to_path_buf());
            }
        } else if let Some(paths) = env::var_os("PATH") {
            for dir in env::split_paths(&paths) {
                let full = dir.join(cand);
                if full.is_file() {
                    return Some(full);
                }
            }
        }
    }
    None
}

fn infer_audio_ext(bytes: &[u8], hint_ext: Option<&str>) -> &'static str {
    if bytes.starts_with(b"RIFF") {
        return "wav";
    }
    if bytes.starts_with(b"fLaC") {
        return "flac";
    }
    if bytes.starts_with(b"OggS") {
        if bytes.windows(8).any(|w| w == b"OpusHead") {
            return "opus";
        }
        return "ogg";
    }
    match hint_ext
        .unwrap_or("")
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "flac" => "flac",
        "opus" => "opus",
        "ogg" | "oga" => "ogg",
        "mp3" => "mp3",
        "m4a" | "aac" | "mp4" => "m4a",
        _ => "wav",
    }
}

fn transcode_file_to_wav_via_host(input_path: &Path, output_wav_path: &Path) -> VoxResult<()> {
    let mut errors = Vec::new();

    if let Some(afconvert) = find_executable(&["/usr/bin/afconvert", "afconvert"]) {
        let out = Command::new(&afconvert)
            .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
            .arg(input_path)
            .arg(output_wav_path)
            .output();
        match out {
            Ok(res) if res.status.success() && output_wav_path.is_file() => return Ok(()),
            Ok(res) => errors.push(format!(
                "afconvert exited {}: {}",
                res.status,
                String::from_utf8_lossy(&res.stderr).trim()
            )),
            Err(err) => errors.push(format!("afconvert spawn failed: {err}")),
        }
    }

    if let Some(ffmpeg) = find_executable(&[
        "/opt/homebrew/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
        "/usr/bin/ffmpeg",
        "ffmpeg",
    ]) {
        let out = Command::new(&ffmpeg)
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-i",
            ])
            .arg(input_path)
            .args(["-ar", "16000", "-ac", "1", "-sample_fmt", "s16", "-f", "wav"])
            .arg(output_wav_path)
            .output();
        match out {
            Ok(res) if res.status.success() && output_wav_path.is_file() => return Ok(()),
            Ok(res) => errors.push(format!(
                "ffmpeg exited {}: {}",
                res.status,
                String::from_utf8_lossy(&res.stderr).trim()
            )),
            Err(err) => errors.push(format!("ffmpeg spawn failed: {err}")),
        }
    }

    let is_flac = input_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("flac"))
        .unwrap_or(false);
    if is_flac {
        if let Some(flac) = find_executable(&[
            "/opt/homebrew/bin/flac",
            "/usr/local/bin/flac",
            "/usr/bin/flac",
            "flac",
        ]) {
            let out = Command::new(&flac)
                .args(["-d", "-f", "-s", "-o"])
                .arg(output_wav_path)
                .arg(input_path)
                .output();
            match out {
                Ok(res) if res.status.success() && output_wav_path.is_file() => return Ok(()),
                Ok(res) => errors.push(format!(
                    "flac -d exited {}: {}",
                    res.status,
                    String::from_utf8_lossy(&res.stderr).trim()
                )),
                Err(err) => errors.push(format!("flac spawn failed: {err}")),
            }
        }
    }

    Err(VoxError::AudioStream {
        detail: format!(
            "failed transcoding '{}' to 16 kHz WAV ({})",
            input_path.display(),
            if errors.is_empty() {
                "neither afconvert, ffmpeg, nor flac found".to_owned()
            } else {
                errors.join("; ")
            }
        ),
    })
}

/// Decodes a `.wav`, `.flac`, `.ogg`, or `.opus` audio file on disk into `16 kHz` mono `f32` samples.
pub fn read_eval_audio_16k_mono(path: &Path) -> VoxResult<Vec<f32>> {
    let mut header = [0u8; 64];
    let mut f = File::open(path).map_err(|err| VoxError::AudioStream {
        detail: format!("failed opening audio file '{}': {err}", path.display()),
    })?;
    let n = f.read(&mut header).map_err(|err| VoxError::AudioStream {
        detail: format!("failed reading audio header '{}': {err}", path.display()),
    })?;
    drop(f);

    if n >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WAVE" {
        return read_wav_16khz_mono(path);
    }

    if n >= 4 && &header[0..4] == b"fLaC" {
        if let Ok(raw_flac) = fs::read(path) {
            if let Some(decoded) = try_decode_native_16k_mono_flac(&raw_flac) {
                return Ok(decoded);
            }
        }
    }

    let tmp_wav = env::temp_dir().join(format!("vf-eval-dec-{}.wav", next_temp_suffix()));
    let res = transcode_file_to_wav_via_host(path, &tmp_wav)
        .and_then(|()| read_wav_16khz_mono(&tmp_wav));
    let _ = fs::remove_file(&tmp_wav);
    res
}

/// Transcodes raw downloaded `.wav`, `.flac`, `.ogg`, or `.opus` bytes into canonical `16 kHz` mono `PCM16` `.wav` at `dst_wav_path`.
pub fn transcode_bytes_to_canonical_16k_wav(
    raw_bytes: &[u8],
    ext_hint: Option<&str>,
    dst_wav_path: &Path,
) -> VoxResult<Vec<f32>> {
    let ext = infer_audio_ext(raw_bytes, ext_hint);
    let samples_16k = if ext == "wav" && decode_wav_bytes(raw_bytes).is_ok() {
        let tmp_in = env::temp_dir().join(format!("vf-eval-in-{}.wav", next_temp_suffix()));
        write_bytes_atomic(&tmp_in, raw_bytes, false)?;
        let decoded = read_wav_16khz_mono(&tmp_in);
        let _ = fs::remove_file(&tmp_in);
        decoded?
    } else {
        let tmp_in = env::temp_dir().join(format!("vf-eval-in-{}.{ext}", next_temp_suffix()));
        let tmp_wav = env::temp_dir().join(format!("vf-eval-out-{}.wav", next_temp_suffix()));
        write_bytes_atomic(&tmp_in, raw_bytes, false)?;
        let res = transcode_file_to_wav_via_host(&tmp_in, &tmp_wav)
            .and_then(|()| read_wav_16khz_mono(&tmp_wav));
        let _ = fs::remove_file(&tmp_in);
        let _ = fs::remove_file(&tmp_wav);
        match res {
            Ok(decoded) => decoded,
            Err(host_err) => {
                if let Some(native_flac) = try_decode_native_16k_mono_flac(raw_bytes) {
                    native_flac
                } else {
                    return Err(host_err);
                }
            }
        }
    };

    let canonical_wav = encode_wav_bytes(
        &samples_16k,
        SampleRateHz::PCM_16KHZ,
        1,
        WavSampleFormat::Pcm16Le,
    )?;
    write_bytes_atomic(dst_wav_path, &canonical_wav, false)?;
    Ok(samples_16k)
}

/// Encodes `16 kHz` mono `f32` samples as lossless RFC 9639 `16 kHz` `PCM16` `.flac` inside `case_dir` (`<stem>.flac`),
/// falling back to `<stem>.wav` only when `VOXFLOW_TEST_FORCE_WAV_FALLBACK=1` is set.
pub fn write_lossless_16k_flac_or_wav(
    samples_16k: &[f32],
    case_dir: &Path,
    stem: &str,
    private_0600: bool,
) -> VoxResult<PathBuf> {
    ensure_dir_with_mode(case_dir, private_0600)?;
    if env::var("VOXFLOW_TEST_FORCE_WAV_FALLBACK")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        let wav_bytes = encode_wav_bytes(
            samples_16k,
            SampleRateHz::PCM_16KHZ,
            1,
            WavSampleFormat::Pcm16Le,
        )?;
        let final_wav = case_dir.join(format!("{stem}.wav"));
        write_bytes_atomic(&final_wav, &wav_bytes, private_0600)?;
        return Ok(final_wav);
    }

    // macOS Tahoe `/usr/bin/afconvert -f flac` fails in post-write `ExtAudioFileOpenURL ('typ?')`;
    // emit canonical RFC 9639 16 kHz 16-bit mono FLAC directly in pure Rust so every host OS writes lossless `.flac`.
    let flac_bytes = encode_rfc9639_flac_16k_mono_pcm16(samples_16k);
    let final_flac = case_dir.join(format!("{stem}.flac"));
    write_bytes_atomic(&final_flac, &flac_bytes, private_0600)?;
    Ok(final_flac)
}

fn flac_crc8(data: &[u8]) -> u8 {
    let mut crc = 0_u8;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            if (crc & 0x80) != 0 {
                crc = (crc << 1) ^ 0x07;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn flac_crc16(data: &[u8]) -> u16 {
    let mut crc = 0_u16;
    for &b in data {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x8005;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn append_flac_utf8_u32(out: &mut Vec<u8>, val: u32) {
    if val < 0x80 {
        out.push(val as u8);
    } else if val < 0x800 {
        out.push(0xC0 | ((val >> 6) as u8));
        out.push(0x80 | ((val & 0x3F) as u8));
    } else if val < 0x1_0000 {
        out.push(0xE0 | ((val >> 12) as u8));
        out.push(0x80 | (((val >> 6) & 0x3F) as u8));
        out.push(0x80 | ((val & 0x3F) as u8));
    } else {
        out.push(0xF0 | ((val >> 18) as u8));
        out.push(0x80 | (((val >> 12) & 0x3F) as u8));
        out.push(0x80 | (((val >> 6) & 0x3F) as u8));
        out.push(0x80 | ((val & 0x3F) as u8));
    }
}

struct FlacBitWriter {
    buf: Vec<u8>,
    acc: u8,
    bits: u8,
}

impl FlacBitWriter {
    fn with_capacity(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
            acc: 0,
            bits: 0,
        }
    }

    fn write_bits(&mut self, val: u32, mut count: u8) {
        while count > 0 {
            let avail = 8 - self.bits;
            let take = count.min(avail);
            let shift = count - take;
            let mask = (1_u32 << take) - 1;
            let chunk = ((val >> shift) & mask) as u8;
            self.acc = (self.acc << take) | chunk;
            self.bits += take;
            count -= take;
            if self.bits == 8 {
                self.buf.push(self.acc);
                self.acc = 0;
                self.bits = 0;
            }
        }
    }

    fn write_unary_zeros_then_one(&mut self, mut q: u32) {
        while q >= 8 {
            self.write_bits(0, 8);
            q -= 8;
        }
        if q > 0 {
            self.write_bits(0, q as u8);
        }
        self.write_bits(1, 1);
    }

    fn align_zero(&mut self) {
        if self.bits > 0 {
            let pad = 8 - self.bits;
            self.write_bits(0, pad);
        }
    }
}

fn encode_fixed_order2_subframe(chunk: &[i16]) -> Option<Vec<u8>> {
    if chunk.len() < 8 {
        return None;
    }
    let mut zig = Vec::with_capacity(chunk.len() - 2);
    let mut sum_u = 0_u64;
    for i in 2..chunk.len() {
        let r = i32::from(chunk[i]) - 2 * i32::from(chunk[i - 1]) + i32::from(chunk[i - 2]);
        let u = if r >= 0 {
            (r as u32) << 1
        } else {
            (((-r) as u32) << 1) - 1
        };
        sum_u = sum_u.saturating_add(u64::from(u));
        zig.push(u);
    }
    let mean_u = sum_u / (zig.len() as u64).max(1);
    let mut k = 0_u8;
    while k < 14 && (1_u64 << k) < mean_u {
        k += 1;
    }
    if zig.iter().any(|&u| (u >> k) > 4_096) {
        return None;
    }

    let mut bw = FlacBitWriter::with_capacity(chunk.len() * 2);
    bw.write_bits(0x14, 8);
    bw.write_bits((chunk[0] as u16) as u32, 16);
    bw.write_bits((chunk[1] as u16) as u32, 16);
    bw.write_bits(0, 6);
    bw.write_bits(u32::from(k), 4);
    let mask = (1_u32 << k) - 1;
    for u in zig {
        bw.write_unary_zeros_then_one(u >> k);
        if k > 0 {
            bw.write_bits(u & mask, k);
        }
    }
    bw.align_zero();
    Some(bw.buf)
}

/// Encodes `16 kHz` mono `f32` audio into a standards-compliant RFC 9639 `16-bit` lossless FLAC byte stream.
pub fn encode_rfc9639_flac_16k_mono_pcm16(samples_16k: &[f32]) -> Vec<u8> {
    let pcm16: Vec<i16> = samples_16k
        .iter()
        .map(|&s| {
            let clamped = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            (clamped * 32_767.0).round() as i16
        })
        .collect();

    let mut out = Vec::with_capacity(42 + pcm16.len() * 2);
    out.extend_from_slice(b"fLaC");
    out.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
    out.extend_from_slice(&4_096_u16.to_be_bytes());
    out.extend_from_slice(&4_096_u16.to_be_bytes());
    out.extend_from_slice(&[0_u8; 6]);
    let total_samples = (pcm16.len() as u64) & ((1_u64 << 36) - 1);
    let packed_meta: u64 = (16_000_u64 << 44) | (15_u64 << 36) | total_samples;
    out.extend_from_slice(&packed_meta.to_be_bytes());
    out.extend_from_slice(&[0_u8; 16]);

    for (frame_idx, chunk) in pcm16.chunks(4_096).enumerate() {
        let mut hdr = Vec::with_capacity(12);
        hdr.extend_from_slice(&[0xFF, 0xF8, 0x75, 0x08]);
        append_flac_utf8_u32(&mut hdr, frame_idx as u32);
        hdr.extend_from_slice(&((chunk.len() - 1) as u16).to_be_bytes());
        let crc8 = flac_crc8(&hdr);
        hdr.push(crc8);

        let verbatim_len = 1 + chunk.len() * 2;
        let mut frame = hdr;
        if let Some(rice_sub) = encode_fixed_order2_subframe(chunk) {
            if rice_sub.len() < verbatim_len {
                frame.extend_from_slice(&rice_sub);
            } else {
                frame.push(0x02);
                for &s in chunk {
                    frame.extend_from_slice(&s.to_be_bytes());
                }
            }
        } else {
            frame.push(0x02);
            for &s in chunk {
                frame.extend_from_slice(&s.to_be_bytes());
            }
        }
        let crc16 = flac_crc16(&frame);
        frame.extend_from_slice(&crc16.to_be_bytes());
        out.extend_from_slice(&frame);
    }

    out
}

struct FlacBitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_pos: u8,
}

impl<'a> FlacBitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_pos: 0,
        }
    }

    fn read_bits(&mut self, mut count: u8) -> Option<u32> {
        let mut out = 0_u32;
        while count > 0 {
            let b = *self.data.get(self.byte_pos)?;
            let avail = 8 - self.bit_pos;
            let take = count.min(avail);
            let shift = avail - take;
            let mask = ((1_u16 << take) - 1) as u8;
            let bits = (b >> shift) & mask;
            out = (out << take) | u32::from(bits);
            self.bit_pos += take;
            if self.bit_pos == 8 {
                self.bit_pos = 0;
                self.byte_pos += 1;
            }
            count -= take;
        }
        Some(out)
    }

    fn read_unary_zeros(&mut self) -> Option<u32> {
        let mut q = 0_u32;
        loop {
            let bit = self.read_bits(1)?;
            if bit == 1 {
                return Some(q);
            }
            q = q.checked_add(1)?;
            if q > 65_536 {
                return None;
            }
        }
    }

    fn align_byte(&mut self) {
        if self.bit_pos > 0 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
    }
}

fn try_decode_native_16k_mono_flac(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() < 42 || &bytes[0..4] != b"fLaC" {
        return None;
    }
    let mut pos = 4_usize;
    let mut total_samples = 0_usize;
    loop {
        let hdr = *bytes.get(pos)?;
        let is_last = (hdr & 0x80) != 0;
        let block_type = hdr & 0x7F;
        let len = ((usize::from(*bytes.get(pos + 1)?)) << 16)
            | ((usize::from(*bytes.get(pos + 2)?)) << 8)
            | usize::from(*bytes.get(pos + 3)?);
        pos += 4;
        let block = bytes.get(pos..pos + len)?;
        if block_type == 0 {
            if block.len() < 34 {
                return None;
            }
            let packed = u64::from_be_bytes(block[10..18].try_into().ok()?);
            let sr = (packed >> 44) & 0xF_FFFF;
            let ch = ((packed >> 41) & 0x7) + 1;
            let bps = ((packed >> 36) & 0x1F) + 1;
            if sr != 16_000 || ch != 1 || bps != 16 {
                return None;
            }
            total_samples = (packed & ((1_u64 << 36) - 1)) as usize;
        }
        pos += len;
        if is_last {
            break;
        }
    }

    let mut out = Vec::with_capacity(total_samples);
    while pos < bytes.len() {
        if bytes.get(pos..pos + 4)? != [0xFF, 0xF8, 0x75, 0x08] {
            return None;
        }
        let frame_start = pos;
        pos += 4;
        let b0 = *bytes.get(pos)?;
        let utf8_len = if b0 < 0x80 {
            1
        } else if (b0 & 0xE0) == 0xC0 {
            2
        } else if (b0 & 0xF0) == 0xE0 {
            3
        } else if (b0 & 0xF8) == 0xF0 {
            4
        } else {
            return None;
        };
        pos += utf8_len;
        let block_len = usize::from(u16::from_be_bytes(bytes.get(pos..pos + 2)?.try_into().ok()?)) + 1;
        pos += 2;
        let expected_crc8 = *bytes.get(pos)?;
        if flac_crc8(&bytes[frame_start..pos]) != expected_crc8 {
            return None;
        }
        pos += 1;

        let sub_hdr = *bytes.get(pos)?;
        pos += 1;
        if sub_hdr == 0x02 {
            for _ in 0..block_len {
                let s = i16::from_be_bytes(bytes.get(pos..pos + 2)?.try_into().ok()?);
                out.push(f32::from(s) / 32_768.0);
                pos += 2;
            }
        } else if sub_hdr == 0x14 {
            let mut br = FlacBitReader::new(&bytes[pos..]);
            let s0 = (br.read_bits(16)? as u16) as i16;
            let s1 = (br.read_bits(16)? as u16) as i16;
            let method_part = br.read_bits(6)?;
            if method_part != 0 {
                return None;
            }
            let k = br.read_bits(4)? as u8;
            let mut chunk = Vec::with_capacity(block_len);
            chunk.push(s0);
            if block_len > 1 {
                chunk.push(s1);
            }
            for i in 2..block_len {
                let q = br.read_unary_zeros()?;
                let rem = if k > 0 { br.read_bits(k)? } else { 0 };
                let u = (q << k) | rem;
                let r = if (u & 1) == 0 {
                    (u >> 1) as i32
                } else {
                    -(((u + 1) >> 1) as i32)
                };
                let pred = 2 * i32::from(chunk[i - 1]) - i32::from(chunk[i - 2]) + r;
                chunk.push(pred as i16);
            }
            br.align_byte();
            pos += br.byte_pos;
            for s in chunk {
                out.push(f32::from(s) / 32_768.0);
            }
        } else {
            return None;
        }

        let expected_crc16 = u16::from_be_bytes(bytes.get(pos..pos + 2)?.try_into().ok()?);
        if flac_crc16(&bytes[frame_start..pos]) != expected_crc16 {
            return None;
        }
        pos += 2;
    }

    Some(out)
}
