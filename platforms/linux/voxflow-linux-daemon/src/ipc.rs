use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use voxflow_core::{
    AppContextProfile, HardwareCapabilities, HudViewModel, RuntimeProfile, SurroundingContext,
    VoxError, VoxResult,
};
use voxflow_ctx::{
    classify_context, detect_secure_field, infer_chinese_script, sanitize_surrounding_context,
    WindowSignals, FCITX5_CAPABILITY_PASSWORD, IBUS_PURPOSE_PASSWORD, IBUS_PURPOSE_PIN,
};

pub const ENV_SOCKET_PATH: &str = "VOXFLOW_SOCKET";
pub const BINARY_FRAME_MAGIC: [u8; 2] = [b'V', b'F'];
pub const MAX_IPC_FRAME_BYTES: usize = 512 * 1024;

const FCITX5_CAPABILITY_EMAIL: u64 = 1 << 7;
const FCITX5_CAPABILITY_TERMINAL: u64 = 1_u64 << 32;
const IBUS_PURPOSE_EMAIL: u32 = 6;
const IBUS_PURPOSE_TERMINAL: u32 = 10;

/// Resolves the canonical Unix domain socket path:
/// `override_path` -> `VOXFLOW_SOCKET` -> `$XDG_RUNTIME_DIR/voxflow.sock` -> `/tmp/voxflow-$UID.sock`.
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

/// Resolves the persistent user dictionary path under `$XDG_DATA_HOME/voxflow/lexicon.json`.
pub fn resolve_lexicon_path() -> PathBuf {
    if let Some(override_p) = env::var_os("VOXFLOW_LEXICON_PATH") {
        if !override_p.is_empty() {
            return PathBuf::from(override_p);
        }
    }
    if let Some(xdg_data) = env::var_os("XDG_DATA_HOME") {
        if !xdg_data.is_empty() {
            return PathBuf::from(xdg_data).join("voxflow/lexicon.json");
        }
    }
    if let Some(home) = env::var_os("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".local/share/voxflow/lexicon.json");
        }
    }
    let uid = current_euid();
    PathBuf::from(format!("/tmp/voxflow-{uid}-lexicon.json"))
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

        let app_low = self.app_name.trim().to_ascii_lowercase();
        let id_low = self.app_id.trim().to_ascii_lowercase();
        let title_low = self.window_title.trim().to_ascii_lowercase();
        let normalized_app_id = if id_low.is_empty()
            && (matches!(
                app_low.as_str(),
                "code" | "code-oss" | "code-insiders" | "codium" | "vscodium"
            ) || title_low.contains("visual studio code"))
        {
            "com.microsoft.VSCode".to_owned()
        } else if matches!(
            id_low.as_str(),
            "code" | "code-oss" | "code-insiders" | "codium"
        ) {
            "com.microsoft.VSCode".to_owned()
        } else {
            self.app_id.clone()
        };

        let raw_surrounding = SurroundingContext {
            app_name: self.app_name.clone(),
            app_id: normalized_app_id,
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
    DoubleTap {
        #[serde(default)]
        timestamp_ms: Option<u64>,
    },
    Toggle {
        #[serde(default)]
        timestamp_ms: Option<u64>,
        #[serde(default)]
        context: Option<IpcContextPayload>,
    },
    Start {
        #[serde(default)]
        timestamp_ms: Option<u64>,
        #[serde(default)]
        context: Option<IpcContextPayload>,
    },
    Stop {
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
    Status,
    Ping,
    Shutdown,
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
        daemon_pid: u32,
        #[serde(default)]
        session_state: String,
        #[serde(default)]
        active_session_id: Option<u64>,
        #[serde(default)]
        trigger_key: String,
        #[serde(default)]
        hotkey_grabbed: bool,
        #[serde(default)]
        hotkey_used_fallback: bool,
        #[serde(default)]
        hotkey_detail: String,
        #[serde(default)]
        escape_grabbed: bool,
        #[serde(default)]
        focused_ime_active: bool,
    },
    ControlAck {
        op: String,
        session_state: String,
        #[serde(default)]
        active_session_id: Option<u64>,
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
