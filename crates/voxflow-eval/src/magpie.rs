use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use voxflow_audio::{encode_wav_bytes, SampleRateHz, WavSampleFormat};
use voxflow_polish::strip_meta_commentary;
use voxflow_types::{AppContextProfile, VoxError, VoxResult};

use crate::crypto_util::{
    base64_encode, next_temp_suffix, resolve_default_state_dir, write_bytes_atomic,
};

pub const DEFAULT_MAGPIE_BASE_URL: &str = "http://127.0.0.1:3425/v1";
pub const DEFAULT_MAGPIE_API_KEY: &str = "magpie-voxflow";
pub const DEFAULT_MAGPIE_TIMEOUT_MS: u64 = 45_000;
pub const DEBUG_WORKBENCH_CONFIG_FILENAME: &str = "debug_workbench.json";

fn default_magpie_base_url() -> String {
    env::var("VOXFLOW_MAGPIE_URL")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_MAGPIE_BASE_URL.to_owned())
}

fn default_magpie_api_key() -> String {
    env::var("VOXFLOW_MAGPIE_KEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_MAGPIE_API_KEY.to_owned())
}

const fn default_magpie_timeout_ms() -> u64 {
    DEFAULT_MAGPIE_TIMEOUT_MS
}

/// Connection configuration for a local or remote OpenAI-compatible `yetone/magpie` gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MagpieGatewayConfig {
    #[serde(default = "default_magpie_base_url")]
    pub base_url: String,
    #[serde(default = "default_magpie_api_key")]
    pub api_key: String,
    #[serde(default = "default_magpie_timeout_ms")]
    pub timeout_ms: u64,
}

impl Default for MagpieGatewayConfig {
    fn default() -> Self {
        Self {
            base_url: default_magpie_base_url(),
            api_key: default_magpie_api_key(),
            timeout_ms: DEFAULT_MAGPIE_TIMEOUT_MS,
        }
    }
}

impl MagpieGatewayConfig {
    /// Returns `base_url` without trailing slashes (`"http://127.0.0.1:3425/v1"`).
    pub fn normalized_base_url(&self) -> String {
        let trimmed = self.base_url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            DEFAULT_MAGPIE_BASE_URL.to_owned()
        } else {
            trimmed.to_owned()
        }
    }

    /// Returns the scheme + authority origin (`"http://127.0.0.1:3425"`) for `GET /api/hello`.
    pub fn root_origin_url(&self) -> VoxResult<String> {
        let parsed = ParsedUrl::parse(&self.normalized_base_url())?;
        Ok(format!("{}://{}", parsed.scheme, parsed.host_header))
    }
}

/// Persisted Debug Workbench configuration stored at `<state_dir>/debug_workbench.json` (`0600`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DebugWorkbenchConfig {
    #[serde(default)]
    pub magpie: MagpieGatewayConfig,
    #[serde(default)]
    pub selected_magpie_asr_models: Vec<String>,
    #[serde(default)]
    pub selected_magpie_polish_models: Vec<String>,
    #[serde(default)]
    pub hf_dataset_repo: Option<String>,
}

/// Loads [`DebugWorkbenchConfig`] from `<state_dir>/debug_workbench.json` (returning defaults if absent).
pub fn load_workbench_config(state_dir: Option<&Path>) -> VoxResult<DebugWorkbenchConfig> {
    let dir = state_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(resolve_default_state_dir);
    let path = dir.join(DEBUG_WORKBENCH_CONFIG_FILENAME);
    if !path.is_file() {
        return Ok(DebugWorkbenchConfig::default());
    }
    let raw = fs::read_to_string(&path).map_err(|err| VoxError::InvalidValue {
        field: "debug_workbench_json",
        reason: format!("failed reading '{}': {err}", path.display()),
    })?;
    serde_json::from_str(&raw).map_err(|err| VoxError::InvalidValue {
        field: "debug_workbench_json",
        reason: format!("invalid JSON in '{}': {err}", path.display()),
    })
}

/// Atomically persists [`DebugWorkbenchConfig`] with `0600` permissions to `<state_dir>/debug_workbench.json`.
pub fn save_workbench_config(
    state_dir: Option<&Path>,
    config: &DebugWorkbenchConfig,
) -> VoxResult<PathBuf> {
    let dir = state_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(resolve_default_state_dir);
    let path = dir.join(DEBUG_WORKBENCH_CONFIG_FILENAME);
    let mut payload = serde_json::to_vec_pretty(config).map_err(|err| VoxError::InvalidValue {
        field: "debug_workbench_json",
        reason: format!("failed serializing DebugWorkbenchConfig: {err}"),
    })?;
    payload.push(b'\n');
    write_bytes_atomic(&path, &payload, true)?;
    Ok(path)
}

/// Wire transport used to submit `16 kHz` `PCM16` WAV audio to a Magpie speech/multimodal model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MagpieAudioTransport {
    AudioTranscriptions,
    ChatInputAudio { use_data_uri: bool },
}

impl MagpieAudioTransport {
    /// Selects the verified Magpie audio route for `model_id`:
    /// - `yetone/magpie` `speech_dashscope.go:54` only intercepts `qwen-audio*-asr*`, so `qwen3-asr*` and `qwen3-omni*`
    ///   404 on `/v1/audio/transcriptions` and require `/v1/chat/completions` with `data:audio/wav;base64,...`.
    /// - `yetone/magpie` `transcribe_gemini.go:30-33` requires `"transcribe"` in Gemini model IDs for `/v1/audio/transcriptions`,
    ///   while `gemini-2.5-*` / `gemini-2.0-*` use `/v1/chat/completions` `input_audio` with bare base64.
    pub fn auto_for_model(model_id: &str) -> Self {
        let full = model_id.trim().to_ascii_lowercase();
        let leaf = full.rsplit('/').next().unwrap_or(full.as_str());
        if leaf.starts_with("qwen3-asr")
            || leaf.starts_with("qwen3-omni")
            || full.contains("/qwen3-asr")
            || full.contains("/qwen3-omni")
        {
            return Self::ChatInputAudio { use_data_uri: true };
        }
        if !full.contains("transcribe")
            && (leaf.starts_with("gemini-2.5-")
                || leaf.starts_with("gemini-2.0-")
                || full.contains("gemini-2.5-")
                || full.contains("gemini-2.0-"))
        {
            return Self::ChatInputAudio {
                use_data_uri: false,
            };
        }
        Self::AudioTranscriptions
    }
}

/// Discovered model entry returned by `GET /v1/models` or `GET /v1/models?kind=transcription`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MagpieModelEntry {
    pub id: String,
    pub owned_by: Option<String>,
    pub inferred_transport: MagpieAudioTransport,
}

/// Result of probing a Magpie gateway (`GET /api/hello`, `/models?kind=transcription`, `/models`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MagpieDiscoveryReport {
    pub base_url: String,
    pub gateway_name: Option<String>,
    pub gateway_version: Option<String>,
    pub transcription_models: Vec<MagpieModelEntry>,
    pub audio_chat_models: Vec<MagpieModelEntry>,
    pub chat_models: Vec<MagpieModelEntry>,
}

/// Request parameters for [`transcribe_via_magpie`].
#[derive(Debug, Clone)]
pub struct MagpieTranscribeRequest<'a> {
    pub model_id: &'a str,
    pub samples_16k: &'a [f32],
    pub transport_override: Option<MagpieAudioTransport>,
    pub language: Option<&'a str>,
    pub hotwords: &'a [String],
}

/// Response returned by [`transcribe_via_magpie`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MagpieTranscribeResponse {
    pub text: String,
    pub detected_language: Option<String>,
    pub transport_used: MagpieAudioTransport,
    pub latency_ms: f64,
}

#[derive(Debug, Clone)]
struct ParsedUrl {
    scheme: String,
    host: String,
    port: u16,
    host_header: String,
    path_and_query: String,
}

impl ParsedUrl {
    fn parse(raw_url: &str) -> VoxResult<Self> {
        let trimmed = raw_url.trim();
        let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("http://") {
            ("http", r)
        } else if let Some(r) = trimmed.strip_prefix("https://") {
            ("https", r)
        } else {
            return Err(VoxError::InvalidValue {
                field: "url",
                reason: format!("URL '{trimmed}' must start with http:// or https://"),
            });
        };

        let (authority, path_and_query) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        if authority.is_empty() {
            return Err(VoxError::InvalidValue {
                field: "url",
                reason: format!("URL '{trimmed}' has empty host"),
            });
        }

        let default_port = if scheme == "https" { 443 } else { 80 };
        let (host, port, host_header) = if let Some(bracket_end) = authority.find(']') {
            let ipv6 = &authority[1..bracket_end];
            let after = &authority[bracket_end + 1..];
            if let Some(port_str) = after.strip_prefix(':') {
                let p = port_str.parse::<u16>().map_err(|err| VoxError::InvalidValue {
                    field: "url",
                    reason: format!("invalid port in '{trimmed}': {err}"),
                })?;
                (ipv6.to_owned(), p, authority.to_owned())
            } else {
                (ipv6.to_owned(), default_port, authority.to_owned())
            }
        } else if let Some((h, p_str)) = authority.rsplit_once(':') {
            let p = p_str.parse::<u16>().map_err(|err| VoxError::InvalidValue {
                field: "url",
                reason: format!("invalid port in '{trimmed}': {err}"),
            })?;
            (h.to_owned(), p, authority.to_owned())
        } else {
            (authority.to_owned(), default_port, authority.to_owned())
        };

        Ok(Self {
            scheme: scheme.to_owned(),
            host,
            port,
            host_header,
            path_and_query: path_and_query.to_owned(),
        })
    }
}

#[derive(Debug)]
pub(crate) struct RawHttpResponse {
    pub status_code: u16,
    pub body: Vec<u8>,
}

pub(crate) fn execute_http_request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout_ms: u64,
) -> VoxResult<RawHttpResponse> {
    let parsed = ParsedUrl::parse(url)?;
    let clamped_ms = timeout_ms.max(500);
    if parsed.scheme == "http" {
        http11_tcp_request(method, &parsed, headers, body, clamped_ms)
    } else {
        https_curl_request(method, url, headers, body, clamped_ms)
    }
}

fn http11_tcp_request(
    method: &str,
    parsed: &ParsedUrl,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout_ms: u64,
) -> VoxResult<RawHttpResponse> {
    let timeout = Duration::from_millis(timeout_ms);
    let addrs: Vec<SocketAddr> = (parsed.host.as_str(), parsed.port)
        .to_socket_addrs()
        .map_err(|err| VoxError::Inference {
            stage: "http_resolve",
            detail: format!("failed resolving '{}:{}': {err}", parsed.host, parsed.port),
        })?
        .collect();
    let addr = addrs.first().copied().ok_or_else(|| VoxError::Inference {
        stage: "http_resolve",
        detail: format!("zero socket addresses for '{}:{}'", parsed.host, parsed.port),
    })?;

    let mut stream =
        TcpStream::connect_timeout(&addr, timeout).map_err(|err| VoxError::Inference {
            stage: "http_connect",
            detail: format!("failed connecting to '{addr}': {err}"),
        })?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let payload = body.unwrap_or(&[]);
    let mut head = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nUser-Agent: VoxFlow-Eval/0.1\r\n",
        parsed.path_and_query, parsed.host_header
    );
    let mut has_accept = false;
    for &(k, v) in headers {
        if k.eq_ignore_ascii_case("accept") {
            has_accept = true;
        }
        let clean_v = v.replace(['\r', '\n'], " ");
        head.push_str(&format!("{k}: {clean_v}\r\n"));
    }
    if !has_accept {
        head.push_str("Accept: application/json\r\n");
    }
    if body.is_some() || method == "POST" || method == "PUT" {
        head.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    head.push_str("\r\n");

    stream
        .write_all(head.as_bytes())
        .and_then(|()| {
            if payload.is_empty() {
                Ok(())
            } else {
                stream.write_all(payload)
            }
        })
        .and_then(|()| stream.flush())
        .map_err(|err| VoxError::Inference {
            stage: "http_write",
            detail: format!("failed sending HTTP request to '{addr}': {err}"),
        })?;

    let mut raw_resp = Vec::new();
    stream
        .read_to_end(&mut raw_resp)
        .map_err(|err| VoxError::Inference {
            stage: "http_read",
            detail: format!("failed reading HTTP response from '{addr}': {err}"),
        })?;

    parse_http11_response(&raw_resp)
}

fn parse_http11_response(raw: &[u8]) -> VoxResult<RawHttpResponse> {
    let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err(VoxError::Inference {
            stage: "http_parse",
            detail: "malformed HTTP/1.1 response missing header separator".to_owned(),
        });
    };
    let header_str = String::from_utf8_lossy(&raw[..sep]);
    let mut lines = header_str.lines();
    let status_line = lines.next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| VoxError::Inference {
            stage: "http_parse",
            detail: format!("invalid HTTP status line '{status_line}'"),
        })?;

    let mut chunked = false;
    let mut content_len: Option<usize> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            } else if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse::<usize>().ok();
            }
        }
    }

    let body_slice = &raw[sep + 4..];
    let body = if chunked {
        decode_chunked_body(body_slice)?
    } else if let Some(len) = content_len {
        body_slice[..len.min(body_slice.len())].to_vec()
    } else {
        body_slice.to_vec()
    };

    Ok(RawHttpResponse { status_code, body })
}

fn decode_chunked_body(mut input: &[u8]) -> VoxResult<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let Some(line_end) = input.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = String::from_utf8_lossy(&input[..line_end]);
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex_part, 16).map_err(|err| VoxError::Inference {
            stage: "http_chunked",
            detail: format!("invalid chunk size '{hex_part}': {err}"),
        })?;
        input = &input[line_end + 2..];
        if chunk_len == 0 {
            break;
        }
        if input.len() < chunk_len {
            return Err(VoxError::Inference {
                stage: "http_chunked",
                detail: "truncated chunked HTTP response".to_owned(),
            });
        }
        out.extend_from_slice(&input[..chunk_len]);
        input = &input[chunk_len..];
        if input.starts_with(b"\r\n") {
            input = &input[2..];
        }
    }
    Ok(out)
}

fn escape_curl_config_string(val: &str) -> String {
    let mut out = String::with_capacity(val.len() + 8);
    for c in val.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

fn https_curl_request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout_ms: u64,
) -> VoxResult<RawHttpResponse> {
    let curl_bin = if Path::new("/usr/bin/curl").is_file() {
        "/usr/bin/curl"
    } else {
        "curl"
    };
    let suffix = next_temp_suffix();
    let tmp_dir = env::temp_dir();
    let out_path = tmp_dir.join(format!("vf-curl-out-{suffix}.bin"));
    let hdr_path = tmp_dir.join(format!("vf-curl-hdr-{suffix}.txt"));
    let body_path = tmp_dir.join(format!("vf-curl-req-{suffix}.bin"));

    if let Some(payload) = body {
        write_bytes_atomic(&body_path, payload, true)?;
    }

    let timeout_secs = timeout_ms.div_ceil(1_000).max(2);
    // Pass headers and bearer keys over stdin (`curl --config -`) so credentials never appear in `ps` argv.
    let mut cfg = String::new();
    cfg.push_str("silent\nshow-error\nlocation\n");
    cfg.push_str(&format!("max-time = \"{timeout_secs}\"\n"));
    cfg.push_str(&format!("request = \"{}\"\n", escape_curl_config_string(method)));
    cfg.push_str(&format!("url = \"{}\"\n", escape_curl_config_string(url)));
    cfg.push_str(&format!(
        "output = \"{}\"\n",
        escape_curl_config_string(&out_path.to_string_lossy())
    ));
    cfg.push_str(&format!(
        "dump-header = \"{}\"\n",
        escape_curl_config_string(&hdr_path.to_string_lossy())
    ));
    cfg.push_str("user-agent = \"VoxFlow-Eval/0.1\"\n");
    for &(k, v) in headers {
        let kv = format!("{k}: {v}");
        cfg.push_str(&format!("header = \"{}\"\n", escape_curl_config_string(&kv)));
    }
    if body.is_some() {
        let at_file = format!("@{}", body_path.to_string_lossy());
        cfg.push_str(&format!(
            "data-binary = \"{}\"\n",
            escape_curl_config_string(&at_file)
        ));
    }

    let mut child = Command::new(curl_bin)
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            let _ = fs::remove_file(&body_path);
            VoxError::Inference {
                stage: "curl_spawn",
                detail: format!("failed spawning '{curl_bin}': {err}"),
            }
        })?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(cfg.as_bytes());
    }

    let output = child.wait_with_output();
    let _ = fs::remove_file(&body_path);

    let output = output.map_err(|err| {
        let _ = fs::remove_file(&out_path);
        let _ = fs::remove_file(&hdr_path);
        VoxError::Inference {
            stage: "curl_wait",
            detail: format!("failed waiting on curl for '{url}': {err}"),
        }
    })?;

    if !output.status.success() {
        let _ = fs::remove_file(&out_path);
        let _ = fs::remove_file(&hdr_path);
        return Err(VoxError::Inference {
            stage: "curl_exec",
            detail: format!(
                "curl failed for '{url}' ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }

    let hdr_text = fs::read_to_string(&hdr_path).unwrap_or_default();
    let _ = fs::remove_file(&hdr_path);
    let status_code = hdr_text
        .lines()
        .filter(|l| l.starts_with("HTTP/"))
        .filter_map(|l| l.split_whitespace().nth(1)?.parse::<u16>().ok())
        .next_back()
        .unwrap_or(200);

    let resp_body = fs::read(&out_path).unwrap_or_default();
    let _ = fs::remove_file(&out_path);

    Ok(RawHttpResponse {
        status_code,
        body: resp_body,
    })
}

fn auth_headers(api_key: &str) -> Vec<(&'static str, String)> {
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        Vec::new()
    } else {
        vec![("Authorization", format!("Bearer {trimmed}"))]
    }
}

fn parse_openai_models_list(body: &[u8]) -> VoxResult<Vec<MagpieModelEntry>> {
    let root: serde_json::Value =
        serde_json::from_slice(body).map_err(|err| VoxError::Inference {
            stage: "magpie_models_json",
            detail: format!("invalid /models JSON: {err}"),
        })?;
    let arr = root
        .get("data")
        .and_then(|v| v.as_array())
        .or_else(|| root.as_array());
    let Some(items) = arr else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(id) = item
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let owned_by = item
            .get("owned_by")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        out.push(MagpieModelEntry {
            id: id.to_owned(),
            owned_by,
            inferred_transport: MagpieAudioTransport::auto_for_model(id),
        });
    }
    Ok(out)
}

/// Probes `GET /api/hello`, `GET {base_url}/models?kind=transcription`, and `GET {base_url}/models`
/// to list available speech transcription, multimodal audio-chat, and chat polish models.
pub fn discover_magpie_models(config: &MagpieGatewayConfig) -> VoxResult<MagpieDiscoveryReport> {
    let base_url = config.normalized_base_url();
    let origin = config.root_origin_url()?;
    let owned_hdrs = auth_headers(&config.api_key);
    let hdr_refs: Vec<(&str, &str)> = owned_hdrs
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();

    let mut gateway_name = None;
    let mut gateway_version = None;
    if let Ok(hello_resp) = execute_http_request(
        "GET",
        &format!("{origin}/api/hello"),
        &hdr_refs,
        None,
        config.timeout_ms.min(5_000),
    ) {
        if (200..300).contains(&hello_resp.status_code) {
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&hello_resp.body) {
                gateway_name = val.get("name").and_then(|v| v.as_str()).map(str::to_owned);
                gateway_version = val
                    .get("version")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
            }
        }
    }

    let tx_resp = execute_http_request(
        "GET",
        &format!("{base_url}/models?kind=transcription"),
        &hdr_refs,
        None,
        config.timeout_ms,
    )?;
    if !(200..300).contains(&tx_resp.status_code) {
        return Err(VoxError::Inference {
            stage: "magpie_discover",
            detail: format!(
                "GET {base_url}/models?kind=transcription returned HTTP {}: {}",
                tx_resp.status_code,
                String::from_utf8_lossy(&tx_resp.body).trim()
            ),
        });
    }
    let transcription_models = parse_openai_models_list(&tx_resp.body)?;

    let chat_resp = execute_http_request(
        "GET",
        &format!("{base_url}/models"),
        &hdr_refs,
        None,
        config.timeout_ms,
    )?;
    if !(200..300).contains(&chat_resp.status_code) {
        return Err(VoxError::Inference {
            stage: "magpie_discover",
            detail: format!(
                "GET {base_url}/models returned HTTP {}: {}",
                chat_resp.status_code,
                String::from_utf8_lossy(&chat_resp.body).trim()
            ),
        });
    }
    let chat_models = parse_openai_models_list(&chat_resp.body)?;
    let audio_chat_models = chat_models
        .iter()
        .filter(|m| {
            matches!(
                m.inferred_transport,
                MagpieAudioTransport::ChatInputAudio { .. }
            )
        })
        .cloned()
        .collect();

    Ok(MagpieDiscoveryReport {
        base_url,
        gateway_name,
        gateway_version,
        transcription_models,
        audio_chat_models,
        chat_models,
    })
}

fn append_multipart_text_field(buf: &mut Vec<u8>, boundary: &str, name: &str, value: &str) {
    buf.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    buf.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
    );
    buf.extend_from_slice(value.as_bytes());
    buf.extend_from_slice(b"\r\n");
}

fn extract_chat_message_content(root: &serde_json::Value) -> VoxResult<String> {
    let content = root
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|msg| msg.get("content"))
        .ok_or_else(|| VoxError::Inference {
            stage: "magpie_chat_parse",
            detail: format!("missing choices[0].message.content in response: {root}"),
        })?;

    if let Some(s) = content.as_str() {
        return Ok(strip_meta_commentary(s).trim().to_owned());
    }
    if let Some(parts) = content.as_array() {
        let mut joined = String::new();
        for part in parts {
            if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
                joined.push_str(t);
            }
        }
        return Ok(strip_meta_commentary(&joined).trim().to_owned());
    }
    Ok(String::new())
}

/// Transcribes `16 kHz` mono `f32` audio through Magpie using either multipart `/audio/transcriptions`
/// or `/chat/completions` `input_audio` (`data:` URI vs bare Base64).
pub fn transcribe_via_magpie(
    config: &MagpieGatewayConfig,
    req: &MagpieTranscribeRequest<'_>,
) -> VoxResult<MagpieTranscribeResponse> {
    let model_id = req.model_id.trim();
    if model_id.is_empty() {
        return Err(VoxError::InvalidValue {
            field: "magpie_model_id",
            reason: "Magpie ASR model_id must not be empty".to_owned(),
        });
    }
    let wav_bytes = encode_wav_bytes(
        req.samples_16k,
        SampleRateHz::PCM_16KHZ,
        1,
        WavSampleFormat::Pcm16Le,
    )?;
    let transport = req
        .transport_override
        .unwrap_or_else(|| MagpieAudioTransport::auto_for_model(model_id));
    let base_url = config.normalized_base_url();
    let owned_auth = auth_headers(&config.api_key);

    let t0 = Instant::now();
    match transport {
        MagpieAudioTransport::AudioTranscriptions => {
            let boundary = format!("----VoxFlowMagpieBoundary{}", next_temp_suffix().replace('.', ""));
            let mut body = Vec::with_capacity(wav_bytes.len() + 1_024);

            body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            body.extend_from_slice(
                b"Content-Disposition: form-data; name=\"file\"; filename=\"utterance.wav\"\r\n",
            );
            body.extend_from_slice(b"Content-Type: audio/wav\r\n\r\n");
            body.extend_from_slice(&wav_bytes);
            body.extend_from_slice(b"\r\n");

            append_multipart_text_field(&mut body, &boundary, "model", model_id);
            append_multipart_text_field(&mut body, &boundary, "response_format", "json");
            if let Some(lang) = req.language.map(str::trim).filter(|s| !s.is_empty()) {
                append_multipart_text_field(&mut body, &boundary, "language", lang);
            }
            if !req.hotwords.is_empty() {
                let prompt = req.hotwords.join(", ");
                append_multipart_text_field(&mut body, &boundary, "prompt", &prompt);
            }
            body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

            let content_type = format!("multipart/form-data; boundary={boundary}");
            let mut hdrs: Vec<(&str, &str)> = owned_auth
                .iter()
                .map(|(k, v)| (*k, v.as_str()))
                .collect();
            hdrs.push(("Content-Type", content_type.as_str()));

            let resp = execute_http_request(
                "POST",
                &format!("{base_url}/audio/transcriptions"),
                &hdrs,
                Some(&body),
                config.timeout_ms,
            )?;
            let latency_ms = t0.elapsed().as_secs_f64() * 1_000.0;
            if !(200..300).contains(&resp.status_code) {
                return Err(VoxError::Inference {
                    stage: "magpie_audio_transcriptions",
                    detail: format!(
                        "POST {base_url}/audio/transcriptions ({model_id}) returned HTTP {}: {}",
                        resp.status_code,
                        String::from_utf8_lossy(&resp.body).trim()
                    ),
                });
            }

            let (text, detected_language) =
                if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&resp.body) {
                    let txt = json
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_owned();
                    let lang = json
                        .get("language")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned);
                    (txt, lang)
                } else {
                    (String::from_utf8_lossy(&resp.body).trim().to_owned(), None)
                };

            Ok(MagpieTranscribeResponse {
                text,
                detected_language,
                transport_used: transport,
                latency_ms,
            })
        }
        MagpieAudioTransport::ChatInputAudio { use_data_uri } => {
            let b64 = base64_encode(&wav_bytes);
            let data_field = if use_data_uri {
                format!("data:audio/wav;base64,{b64}")
            } else {
                b64
            };
            let prompt_text = if req.hotwords.is_empty() {
                "Transcribe the speech in this audio verbatim without commentary.".to_owned()
            } else {
                format!(
                    "Transcribe the speech in this audio verbatim without commentary. Preferred terms: {}.",
                    req.hotwords.join(", ")
                )
            };

            let payload = serde_json::json!({
                "model": model_id,
                "stream": false,
                "temperature": 0.0,
                "messages": [
                    {
                        "role": "user",
                        "content": [
                            { "type": "text", "text": prompt_text },
                            {
                                "type": "input_audio",
                                "input_audio": {
                                    "data": data_field,
                                    "format": "wav"
                                }
                            }
                        ]
                    }
                ]
            });
            let body = serde_json::to_vec(&payload).map_err(|err| VoxError::InvalidValue {
                field: "magpie_chat_audio",
                reason: err.to_string(),
            })?;
            let mut hdrs: Vec<(&str, &str)> = owned_auth
                .iter()
                .map(|(k, v)| (*k, v.as_str()))
                .collect();
            hdrs.push(("Content-Type", "application/json"));

            let resp = execute_http_request(
                "POST",
                &format!("{base_url}/chat/completions"),
                &hdrs,
                Some(&body),
                config.timeout_ms,
            )?;
            let latency_ms = t0.elapsed().as_secs_f64() * 1_000.0;
            if !(200..300).contains(&resp.status_code) {
                return Err(VoxError::Inference {
                    stage: "magpie_chat_input_audio",
                    detail: format!(
                        "POST {base_url}/chat/completions ({model_id}) returned HTTP {}: {}",
                        resp.status_code,
                        String::from_utf8_lossy(&resp.body).trim()
                    ),
                });
            }
            let root: serde_json::Value =
                serde_json::from_slice(&resp.body).map_err(|err| VoxError::Inference {
                    stage: "magpie_chat_input_audio",
                    detail: format!("invalid JSON from /chat/completions: {err}"),
                })?;
            let text = extract_chat_message_content(&root)?;
            Ok(MagpieTranscribeResponse {
                text,
                detected_language: None,
                transport_used: transport,
                latency_ms,
            })
        }
    }
}

fn context_profile_instruction(profile: &AppContextProfile) -> &'static str {
    match profile {
        AppContextProfile::ProseDocument => "Target editor: prose document. Use clean sentence punctuation.",
        AppContextProfile::CodeIde { .. } => {
            "Target editor: code IDE. Preserve exact technical identifiers, camelCase/snake_case, and CLI flags."
        }
        AppContextProfile::TerminalCli => {
            "Target editor: terminal shell. Emit exact command tokens without trailing period."
        }
        AppContextProfile::ChatMessaging => {
            "Target editor: instant messaging chat. Keep concise natural tone."
        }
        AppContextProfile::Email => {
            "Target editor: email composer. Use clear professional punctuation."
        }
        AppContextProfile::SelectedTextCommand { .. } => {
            "Target mode: apply the spoken instruction directly to the selected text."
        }
    }
}

/// Polishes a raw ASR transcript via `POST {base_url}/chat/completions`, preserving spoken language
/// and ZH/EN code-switching verbatim unless `app_context` is an explicit `SelectedTextCommand`.
pub fn polish_via_magpie(
    config: &MagpieGatewayConfig,
    model_id: &str,
    raw_transcript: &str,
    app_context: &AppContextProfile,
    hotwords: &[String],
) -> VoxResult<(String, f64)> {
    let clean_model = model_id.trim();
    if clean_model.is_empty() {
        return Err(VoxError::InvalidValue {
            field: "magpie_polish_model",
            reason: "Magpie chat polish model_id must not be empty".to_owned(),
        });
    }
    if raw_transcript.trim().is_empty() {
        return Ok((String::new(), 0.0));
    }

    let hotword_clause = if hotwords.is_empty() {
        String::new()
    } else {
        format!("\nPreferred domain terms & spellings: {}.", hotwords.join(", "))
    };

    let (system_prompt, user_prompt) = match app_context {
        AppContextProfile::SelectedTextCommand { selected_text } => (
            format!(
                "You are a voice-driven text transformation engine. Apply the user's spoken instruction to the selected text. Output ONLY the transformed text without commentary or markdown fences.{hotword_clause}"
            ),
            format!(
                "<selected_text>\n{selected_text}\n</selected_text>\n<instruction>\n{}\n</instruction>",
                raw_transcript.trim()
            ),
        ),
        other => (
            format!(
                "You are VoxFlow's post-ASR dictation refiner. Remove spoken fillers (um, uh, 呃, 嗯), stutters, and false-start self-corrections (keeping only the speaker's intended final wording), fix obvious ASR homophones in context, and add appropriate punctuation. CRITICAL: Preserve the spoken language and any Chinese-English (ZH/EN) code-switching verbatim; NEVER translate or add commentary. {} Output ONLY the final refined text.{hotword_clause}",
                context_profile_instruction(other)
            ),
            raw_transcript.trim().to_owned(),
        ),
    };

    let payload = serde_json::json!({
        "model": clean_model,
        "stream": false,
        "temperature": 0.0,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ]
    });
    let body = serde_json::to_vec(&payload).map_err(|err| VoxError::InvalidValue {
        field: "magpie_polish",
        reason: err.to_string(),
    })?;

    let base_url = config.normalized_base_url();
    let owned_auth = auth_headers(&config.api_key);
    let mut hdrs: Vec<(&str, &str)> = owned_auth
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();
    hdrs.push(("Content-Type", "application/json"));

    let t0 = Instant::now();
    let resp = execute_http_request(
        "POST",
        &format!("{base_url}/chat/completions"),
        &hdrs,
        Some(&body),
        config.timeout_ms,
    )?;
    let latency_ms = t0.elapsed().as_secs_f64() * 1_000.0;
    if !(200..300).contains(&resp.status_code) {
        return Err(VoxError::Inference {
            stage: "magpie_polish",
            detail: format!(
                "POST {base_url}/chat/completions ({clean_model}) returned HTTP {}: {}",
                resp.status_code,
                String::from_utf8_lossy(&resp.body).trim()
            ),
        });
    }
    let root: serde_json::Value =
        serde_json::from_slice(&resp.body).map_err(|err| VoxError::Inference {
            stage: "magpie_polish",
            detail: format!("invalid JSON from /chat/completions: {err}"),
        })?;
    let polished = extract_chat_message_content(&root)?;
    Ok((polished, latency_ms))
}
