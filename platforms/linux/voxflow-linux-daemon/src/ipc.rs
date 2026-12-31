use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use voxflow_bean::{BeanDriveOutcome, BeanPairingStore};
use voxflow_core::{
    AppContextProfile, HardwareCapabilities, HudViewModel, RuntimeProfile, SurroundingContext,
    VoxError, VoxResult,
};
use voxflow_ctx::{
    classify_context, detect_secure_field, infer_chinese_script, sanitize_surrounding_context,
    WindowSignals, FCITX5_CAPABILITY_PASSWORD, IBUS_PURPOSE_PASSWORD, IBUS_PURPOSE_PIN,
};
use voxflow_types::{AsrModelSelection, BeanPhaseTag, QwenBackendSelection, QwenPolishMode};

use crate::debug_inspector::DebugStatusSummary;

pub const ENV_SOCKET_PATH: &str = "VOXFLOW_SOCKET";
pub const ENV_DATA_DIR: &str = "VOXFLOW_DATA_DIR";
pub const ENV_STATE_DIR: &str = "VOXFLOW_STATE_DIR";
pub const ENV_EVAL_SET_DIR: &str = "VOXFLOW_EVAL_SET_DIR";
pub const ENV_DEBUG_CAPTURE_DIR: &str = "VOXFLOW_DEBUG_CAPTURE_DIR";
pub const BINARY_FRAME_MAGIC: [u8; 2] = [b'V', b'F'];
pub const MAX_IPC_FRAME_BYTES: usize = 512 * 1024;

const FCITX5_CAPABILITY_EMAIL: u64 = 1 << 7;
const FCITX5_CAPABILITY_TERMINAL: u64 = 1_u64 << 32;
const IBUS_PURPOSE_EMAIL: u32 = 6;
const IBUS_PURPOSE_TERMINAL: u32 = 10;

/// Resolves the canonical Unix domain socket path from `override_path`, `VOXFLOW_SOCKET`,
/// `$XDG_RUNTIME_DIR/voxflow.sock`, or `/tmp/voxflow-$UID.sock`.
pub fn resolve_socket_path(override_path: Option<&Path>) -> PathBuf {
    if let Some(p) = override_path {
        if !p.as_os_str().is_empty() {
            return p.to_path_buf();
        }
    }
    if let Some(env_sock) = env::var_os(ENV_SOCKET_PATH) {
        if !env_sock.is_empty() {
            return PathBuf::from(env_sock);
        }
    }
    if let Some(xdg_rt) = env::var_os("XDG_RUNTIME_DIR") {
        let dir = PathBuf::from(xdg_rt);
        if dir.is_dir() {
            return dir.join("voxflow.sock");
        }
    }
    let uid = current_euid();
    PathBuf::from(format!("/tmp/voxflow-{uid}.sock"))
}

/// Resolves VoxFlow's per-user data directory under `$VOXFLOW_DATA_DIR`, `$XDG_DATA_HOME/voxflow`,
/// or `~/.local/share/voxflow`.
pub fn resolve_voxflow_data_dir() -> PathBuf {
    if let Some(override_dir) = env::var_os(ENV_DATA_DIR) {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    if let Some(xdg_data) = env::var_os("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            return PathBuf::from(xdg_data).join("voxflow");
        }
    }
    if let Some(home) = env::var_os("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".local/share/voxflow");
        }
    }
    let uid = current_euid();
    PathBuf::from(format!("/tmp/voxflow-{uid}-data"))
}

/// Resolves the persistent user dictionary path under `$XDG_DATA_HOME/voxflow/lexicon.json`.
pub fn resolve_lexicon_path() -> PathBuf {
    if let Some(override_p) = env::var_os("VOXFLOW_LEXICON_PATH") {
        if !override_p.is_empty() {
            return PathBuf::from(override_p);
        }
    }
    if env::var_os(ENV_DATA_DIR).is_some_and(|v| !v.is_empty())
        || env::var_os("XDG_DATA_HOME").is_some_and(|v| !v.is_empty())
        || env::var_os("HOME").is_some_and(|v| !v.is_empty())
    {
        return resolve_voxflow_data_dir().join("lexicon.json");
    }
    let uid = current_euid();
    PathBuf::from(format!("/tmp/voxflow-{uid}-lexicon.json"))
}

/// Resolves the persistent Anker Soundcore Work (`D3200`) [`BeanPairingStore`] in VoxFlow's data directory.
pub fn resolve_bean_pairing_store() -> BeanPairingStore {
    BeanPairingStore::in_dir(resolve_voxflow_data_dir())
}

/// Resolves VoxFlow's per-user state directory under `$VOXFLOW_STATE_DIR`, `$VOXFLOW_DATA_DIR/state`,
/// `$XDG_STATE_HOME/voxflow`, or `~/.local/state/voxflow`.
pub fn resolve_voxflow_state_dir() -> PathBuf {
    if let Some(override_dir) = env::var_os(ENV_STATE_DIR) {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    if let Some(data_override) = env::var_os(ENV_DATA_DIR) {
        if !data_override.is_empty() {
            return PathBuf::from(data_override).join("state");
        }
    }
    if let Some(xdg_state) = env::var_os("XDG_STATE_HOME") {
        if !xdg_state.is_empty() {
            return PathBuf::from(xdg_state).join("voxflow");
        }
    }
    if let Some(home) = env::var_os("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".local/state/voxflow");
        }
    }
    let uid = current_euid();
    PathBuf::from(format!("/tmp/voxflow-{uid}-state"))
}

/// Resolves the bounded 20-utterance WAV debug capture directory under `$VOXFLOW_DEBUG_CAPTURE_DIR`,
/// `$XDG_STATE_HOME/voxflow/debug-captures`, or `~/.local/state/voxflow/debug-captures`.
pub fn resolve_debug_capture_dir() -> PathBuf {
    if let Some(override_dir) = env::var_os(ENV_DEBUG_CAPTURE_DIR) {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    resolve_voxflow_state_dir().join("debug-captures")
}

/// Resolves the persisted `debug_overrides.json` path storing [`voxflow_types::PipelineOverrideConfig`].
pub fn resolve_debug_overrides_path() -> PathBuf {
    resolve_voxflow_state_dir().join("debug_overrides.json")
}

/// Resolves the local user evaluation dataset directory (`$VOXFLOW_EVAL_SET_DIR` or `<state_dir>/eval-set`).
pub fn resolve_linux_eval_set_dir() -> PathBuf {
    if let Some(override_dir) = env::var_os(ENV_EVAL_SET_DIR) {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    if env::var_os(ENV_STATE_DIR).is_some_and(|v| !v.is_empty())
        || env::var_os(ENV_DATA_DIR).is_some_and(|v| !v.is_empty())
    {
        return resolve_voxflow_state_dir().join("eval-set");
    }
    voxflow_eval::resolve_default_eval_set_dir()
}

/// Resolves the default `<state_dir>/benchmark-pareto.svg` and `<state_dir>/benchmark-pareto.html` paths.
pub fn resolve_default_pareto_chart_paths() -> (PathBuf, PathBuf) {
    let dir = resolve_voxflow_state_dir();
    (
        dir.join("benchmark-pareto.svg"),
        dir.join("benchmark-pareto.html"),
    )
}

fn current_euid() -> u32 {
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() }
    }
    #[cfg(not(unix))]
    {
        1000
    }
}

/// Wire framing mode detected per client request on the Unix domain socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireFraming {
    LineDelimitedJson,
    LengthPrefixedBinary,
}

/// Surrounding editor snapshot and IME capability flags sent by `fcitx5-voxflow` and `ibus-voxflow`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcContextPayload {
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub window_title: String,
    #[serde(default)]
    pub locale: String,
    #[serde(default)]
    pub cursor_before: String,
    #[serde(default)]
    pub cursor_after: String,
    #[serde(default)]
    pub selected_text: Option<String>,
    #[serde(default)]
    pub is_password: bool,
    #[serde(default)]
    pub is_terminal: bool,
    #[serde(default)]
    pub is_email: bool,
    #[serde(default = "default_supports_preedit")]
    pub supports_preedit: bool,
    #[serde(default)]
    pub fcitx_capability_flags: u64,
    #[serde(default)]
    pub ibus_input_purpose: Option<u32>,
}

const fn default_supports_preedit() -> bool {
    true
}

impl Default for IpcContextPayload {
    fn default() -> Self {
        Self {
            app_name: String::new(),
            app_id: String::new(),
            window_title: String::new(),
            locale: default_system_locale(),
            cursor_before: String::new(),
            cursor_after: String::new(),
            selected_text: None,
            is_password: false,
            is_terminal: false,
            is_email: false,
            supports_preedit: true,
            fcitx_capability_flags: 0,
            ibus_input_purpose: None,
        }
    }
}

fn default_system_locale() -> String {
    env::var("LC_ALL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| env::var("LANG").ok().filter(|s| !s.trim().is_empty()))
        .map(|raw| {
            let stripped = raw.split('.').next().unwrap_or("en-US");
            if stripped.eq_ignore_ascii_case("c") || stripped.eq_ignore_ascii_case("posix") {
                "en-US".to_owned()
            } else {
                stripped.replace('_', "-")
            }
        })
        .unwrap_or_else(|| "en-US".to_owned())
}

impl IpcContextPayload {
    /// Validates and classifies raw IME context into canonical domain [`AppContextProfile`] and [`SurroundingContext`].
    pub fn into_domain_context(self) -> (AppContextProfile, SurroundingContext) {
        let locale = if self.locale.trim().is_empty() {
            default_system_locale()
        } else {
            self.locale
        };

        let raw_surrounding = SurroundingContext {
            app_name: self.app_name.clone(),
            app_id: self.app_id.clone(),
            window_title: self.window_title.clone(),
            locale,
            chinese_script: None,
            cursor_before: self.cursor_before,
            cursor_after: self.cursor_after,
            selected_text: self.selected_text.filter(|s| !s.is_empty()),
            screen_context: None,
            screen_names: Vec::new(),
            workspace_files: Vec::new(),
            is_secure_field: self.is_password,
            supports_inline_preedit: self.supports_preedit,
        };

        let mut signals = WindowSignals::from_surrounding(&raw_surrounding);
        signals.fcitx_capability_flags = self.fcitx_capability_flags;
        if self.is_password {
            signals.fcitx_capability_flags |= FCITX5_CAPABILITY_PASSWORD;
        }
        signals.ibus_input_purpose = self.ibus_input_purpose.or_else(|| {
            if self.is_password {
                Some(IBUS_PURPOSE_PASSWORD)
            } else if self.is_terminal {
                Some(IBUS_PURPOSE_TERMINAL)
            } else if self.is_email {
                Some(IBUS_PURPOSE_EMAIL)
            } else {
                None
            }
        });

        let mut clean = sanitize_surrounding_context(&raw_surrounding);
        clean.is_secure_field = detect_secure_field(&signals, &clean)
            || matches!(
                self.ibus_input_purpose,
                Some(IBUS_PURPOSE_PASSWORD | IBUS_PURPOSE_PIN)
            );
        clean.chinese_script = Some(infer_chinese_script(&clean.locale, clean.chinese_script));

        let mut profile = classify_context(&signals, &clean);
        if profile == AppContextProfile::ProseDocument {
            let terminal_flag = self.is_terminal
                || (self.fcitx_capability_flags & FCITX5_CAPABILITY_TERMINAL) != 0
                || self.ibus_input_purpose == Some(IBUS_PURPOSE_TERMINAL);
            let email_flag = self.is_email
                || (self.fcitx_capability_flags & FCITX5_CAPABILITY_EMAIL) != 0
                || self.ibus_input_purpose == Some(IBUS_PURPOSE_EMAIL);
            if terminal_flag {
                profile = AppContextProfile::TerminalCli;
            } else if email_flag {
                profile = AppContextProfile::Email;
            }
        }

        (profile, clean)
    }
}

/// Inbound client requests received from `fcitx5-voxflow`, `ibus-voxflow`, or CLI clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcRequest {
    Hello {
        client_kind: String,
        #[serde(default)]
        client_id: String,
        #[serde(default)]
        pid: Option<u32>,
    },
    TriggerDown {
        #[serde(default)]
        timestamp_ms: Option<u64>,
        #[serde(default)]
        context: IpcContextPayload,
    },
    TriggerUp {
        #[serde(default)]
        timestamp_ms: Option<u64>,
    },
    CliStart {
        #[serde(default)]
        timestamp_ms: Option<u64>,
        #[serde(default)]
        context: IpcContextPayload,
    },
    CliStop {
        #[serde(default)]
        timestamp_ms: Option<u64>,
    },
    CliToggle {
        #[serde(default)]
        timestamp_ms: Option<u64>,
        #[serde(default)]
        context: IpcContextPayload,
    },
    DoubleTap {
        #[serde(default)]
        timestamp_ms: Option<u64>,
    },
    Enter {
        #[serde(default)]
        timestamp_ms: Option<u64>,
    },
    Cancel {
        #[serde(default)]
        timestamp_ms: Option<u64>,
    },
    Undo {
        #[serde(default)]
        timestamp_ms: Option<u64>,
    },
    ObserveEdit {
        #[serde(default)]
        timestamp_ms: Option<u64>,
        surrounding_text: String,
    },
    FeedWav {
        wav_path: String,
    },
    FocusIn {
        #[serde(default)]
        client_id: Option<String>,
    },
    FocusOut {
        #[serde(default)]
        client_id: Option<String>,
    },
    BeanPair {
        #[serde(default)]
        timestamp_ms: Option<u64>,
    },
    BeanUnpair {
        #[serde(default)]
        timestamp_ms: Option<u64>,
    },
    BeanSetHotMic {
        enabled: bool,
        #[serde(default)]
        timestamp_ms: Option<u64>,
    },
    BeanStatus,
    DebugStatus,
    DebugSetAsrModel {
        asr_model: AsrModelSelection,
    },
    DebugSetQwenMode {
        qwen_mode: QwenPolishMode,
    },
    DebugSetQwenBackend {
        qwen_backend: QwenBackendSelection,
    },
    DebugClearCaptures,
    DebugReloadCaptures,
    DebugOpenInspector,
    Status,
    Ping,
    Shutdown,
}

/// Structured Anker Soundcore Work (`D3200`) pairing, telemetry, and capture state exposed over IPC and CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeanStatusSummary {
    pub phase: BeanPhaseTag,
    pub paired_mac: Option<String>,
    pub firmware: String,
    pub bean_battery_pct: Option<u8>,
    pub case_battery_pct: Option<u8>,
    #[serde(default)]
    pub bean_charging: bool,
    #[serde(default)]
    pub case_charging: bool,
    pub hot_mic_standby: bool,
    #[serde(default)]
    pub bean_capturing_audio: bool,
    pub status_text: String,
}

impl Default for BeanStatusSummary {
    fn default() -> Self {
        Self {
            phase: BeanPhaseTag::Unpaired,
            paired_mac: None,
            firmware: String::new(),
            bean_battery_pct: None,
            case_battery_pct: None,
            bean_charging: false,
            case_charging: false,
            hot_mic_standby: false,
            bean_capturing_audio: false,
            status_text: "Not paired".to_owned(),
        }
    }
}

impl BeanStatusSummary {
    /// Projects a live [`BeanDriveOutcome`] into an IPC/CLI status summary.
    pub fn from_drive_outcome(outcome: &BeanDriveOutcome) -> Self {
        Self {
            phase: outcome.phase,
            paired_mac: outcome.paired_mac.map(|m| m.to_string()),
            firmware: outcome.firmware_version.clone(),
            bean_battery_pct: outcome.bean_battery_pct,
            case_battery_pct: outcome.case_battery_pct,
            bean_charging: outcome.bean_charging,
            case_charging: outcome.case_charging,
            hot_mic_standby: outcome.hot_mic_standby,
            bean_capturing_audio: outcome.bean_capturing_audio,
            status_text: outcome.status_text.clone(),
        }
    }

    /// Reads offline pairing state directly from `store` when no daemon is listening.
    pub fn from_offline_store(store: &BeanPairingStore) -> VoxResult<Self> {
        let Some(record) = store.load()? else {
            return Ok(Self::default());
        };
        Ok(Self {
            phase: BeanPhaseTag::Scanning,
            paired_mac: Some(record.mac.to_string()),
            firmware: record.firmware_version,
            bean_battery_pct: None,
            case_battery_pct: None,
            bean_charging: false,
            case_charging: false,
            hot_mic_standby: record.hot_mic_standby,
            bean_capturing_audio: false,
            status_text: "Paired offline, start daemon to connect".to_owned(),
        })
    }
}

/// Real-time IME and HUD events pushed from `voxflow-linux-daemon` back to connected engines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum IpcEvent {
    Welcome {
        version: String,
        socket_path: String,
        tier: String,
        backend: String,
    },
    SetPreedit {
        session_id: u64,
        text: String,
        cursor_bytes: usize,
    },
    ClearPreedit {
        session_id: u64,
    },
    CommitText {
        session_id: u64,
        text: String,
        replace_selection: bool,
    },
    ReplaceCommit {
        session_id: u64,
        delete_chars: usize,
        old_text: String,
        new_text: String,
    },
    ClipboardFallback {
        session_id: u64,
        text: String,
    },
    HudSnapshot {
        snapshot: HudViewModel,
    },
    StatusReport {
        capabilities: HardwareCapabilities,
        profile: RuntimeProfile,
        lexicon_path: String,
        lexicon_entries: usize,
        audio_backend: String,
        hud_backend: String,
        #[serde(default)]
        bean: BeanStatusSummary,
    },
    BeanStatusReport {
        bean: BeanStatusSummary,
    },
    DebugStatusReport {
        status: DebugStatusSummary,
    },
    Pong,
    Ack {
        op: String,
    },
    Error {
        message: String,
    },
}

/// Reads a single [`IpcRequest`] supporting both `\n`-delimited JSON and `"VF" + u32_le + json` binary frames.
pub fn read_ipc_frame<R: Read>(reader: &mut BufReader<R>) -> VoxResult<Option<(IpcRequest, WireFraming)>> {
    loop {
        let buf = reader.fill_buf().map_err(|e| VoxError::ContextUnavailable {
            detail: format!("IPC socket read error: {e}"),
        })?;
        if buf.is_empty() {
            return Ok(None);
        }

        let first = buf[0];
        if first == b'\n' || first == b'\r' || first == b' ' || first == b'\t' {
            reader.consume(1);
            continue;
        }

        if first == BINARY_FRAME_MAGIC[0] {
            let mut header = [0_u8; 6];
            reader
                .read_exact(&mut header)
                .map_err(|e| VoxError::InvalidValue {
                    field: "ipc_binary_header",
                    reason: format!("truncated binary frame header: {e}"),
                })?;
            if header[0..2] != BINARY_FRAME_MAGIC {
                return Err(VoxError::InvalidValue {
                    field: "ipc_binary_magic",
                    reason: "invalid binary frame magic".to_owned(),
                });
            }
            let len = u32::from_le_bytes([header[2], header[3], header[4], header[5]]) as usize;
            if len == 0 || len > MAX_IPC_FRAME_BYTES {
                return Err(VoxError::InvalidValue {
                    field: "ipc_binary_len",
                    reason: format!("frame size {len} outside 1..={MAX_IPC_FRAME_BYTES}"),
                });
            }
            let mut payload = vec![0_u8; len];
            reader
                .read_exact(&mut payload)
                .map_err(|e| VoxError::InvalidValue {
                    field: "ipc_binary_payload",
                    reason: format!("truncated binary payload: {e}"),
                })?;
            let req: IpcRequest =
                serde_json::from_slice(&payload).map_err(|e| VoxError::InvalidValue {
                    field: "ipc_request_json",
                    reason: format!("invalid binary JSON payload: {e}"),
                })?;
            return Ok(Some((req, WireFraming::LengthPrefixedBinary)));
        }

        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| VoxError::ContextUnavailable {
                detail: format!("IPC line read error: {e}"),
            })?;
        if n == 0 {
            return Ok(None);
        }
        if line.len() > MAX_IPC_FRAME_BYTES {
            return Err(VoxError::InvalidValue {
                field: "ipc_line_len",
                reason: "line exceeds MAX_IPC_FRAME_BYTES".to_owned(),
            });
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: IpcRequest =
            serde_json::from_str(trimmed).map_err(|e| VoxError::InvalidValue {
                field: "ipc_request_json",
                reason: format!("invalid JSON request: {e}"),
            })?;
        return Ok(Some((req, WireFraming::LineDelimitedJson)));
    }
}

/// Serializes and writes an [`IpcEvent`] using the client's chosen [`WireFraming`].
pub fn write_ipc_event<W: Write>(
    writer: &mut W,
    event: &IpcEvent,
    framing: WireFraming,
) -> VoxResult<()> {
    let json_bytes = serde_json::to_vec(event).map_err(|e| VoxError::InvalidValue {
        field: "ipc_event_json",
        reason: format!("failed serializing IpcEvent: {e}"),
    })?;
    match framing {
        WireFraming::LineDelimitedJson => {
            writer
                .write_all(&json_bytes)
                .and_then(|()| writer.write_all(b"\n"))
                .and_then(|()| writer.flush())
                .map_err(|e| VoxError::ContextUnavailable {
                    detail: format!("IPC write failed: {e}"),
                })?;
        }
        WireFraming::LengthPrefixedBinary => {
            let len_le = (json_bytes.len() as u32).to_le_bytes();
            writer
                .write_all(&BINARY_FRAME_MAGIC)
                .and_then(|()| writer.write_all(&len_le))
                .and_then(|()| writer.write_all(&json_bytes))
                .and_then(|()| writer.flush())
                .map_err(|e| VoxError::ContextUnavailable {
                    detail: format!("IPC binary write failed: {e}"),
                })?;
        }
    }
    Ok(())
}

/// Encodes an [`IpcRequest`] into a length-prefixed binary frame (`"VF" + u32_le + json`).
pub fn encode_binary_request(req: &IpcRequest) -> VoxResult<Vec<u8>> {
    let body = serde_json::to_vec(req).map_err(|e| VoxError::InvalidValue {
        field: "ipc_request",
        reason: e.to_string(),
    })?;
    let mut frame = Vec::with_capacity(6 + body.len());
    frame.extend_from_slice(&BINARY_FRAME_MAGIC);
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}
