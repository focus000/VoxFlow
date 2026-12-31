use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use voxflow_asr::{NcnnSileroVad, NcnnSpeechEngine};
use voxflow_audio::{
    read_wav_16khz_mono, AudioCaptureEngine, CaptureBackendKind, VoxtConditioningChain,
    WaveformBarAnalyzer,
};
use voxflow_bean::{BeanController, BeanDriveOutcome, BeanPairingStore};
use voxflow_core::{
    AppContextProfile, CommitObservation, HardwareCapabilities, HudViewModel, InjectionOutcome,
    Millis, OrchestratorObserver, RuntimeProfile, SampleRateHz, SurroundingContext, TextInjector,
    TriggerMode, VoxError, VoxOrchestrator, VoxResult, VoxSessionState,
};
use voxflow_dict::UserLexicon;
use voxflow_hw::{auto_profile, ModelBundlePaths};
use voxflow_types::{
    AsrModelSelection, AudioCaptureSourceKind, BeanPhaseTag, PipelineOverrideConfig,
    QwenBackendSelection, QwenPolishMode,
};

use crate::bluez_bean::BluezBeanAdapter;
use crate::debug_inspector::{
    cycle_qwen_polish_mode, detect_installed_linux_asr_models,
    detect_installed_linux_qwen_backends, download_optional_model_bundle,
    feedback_error_tag_slug, format_inspector_magpie_models_entry, installed_linux_asr_bitmask,
    installed_linux_qwen_bitmask, is_linux_qwen_backend_installed, load_pipeline_overrides,
    parse_feedback_error_tags_csv, parse_inspector_magpie_models_entry, run_linux_eval_wav,
    save_pipeline_overrides_atomic, validate_linux_asr_model, validate_linux_qwen_backend,
    ConfigurableLinuxPolishBackend, ConfigurableLinuxSpeechEngine, DebugCaptureStore,
    DebugStatusSummary, DownloadableModelBundle, LinuxEvalWavOptions, LinuxEvalWavReport,
    LinuxSpeechController, ModelDownloadReport, UtteranceCaptureTap,
};
use crate::fallback::{
    copy_to_system_clipboard, ensure_wayland_compositor_env, inject_fallback_text,
    probe_active_desktop_context,
};
use crate::ipc::{
    read_ipc_frame, resolve_bean_pairing_store, resolve_debug_capture_dir,
    resolve_debug_overrides_path, resolve_default_pareto_chart_paths, resolve_lexicon_path,
    resolve_linux_eval_set_dir, resolve_socket_path, resolve_voxflow_state_dir, write_ipc_event,
    BeanStatusSummary, IpcContextPayload, IpcEvent, IpcRequest, WireFraming,
};
use crate::platform_bridge::{
    DesktopHudHandle, InspectorWorkbenchSync, LinuxHudBackend, LinuxInspectorCommand,
    LinuxTrayAction,
};

static SHUTDOWN_SIGNALED: AtomicBool = AtomicBool::new(false);
static NEXT_CLIPBOARD_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(unix)]
extern "C" fn on_unix_termination_signal(_sig: libc::c_int) {
    SHUTDOWN_SIGNALED.store(true, Ordering::Release);
}

fn install_signal_handlers() {
    SHUTDOWN_SIGNALED.store(false, Ordering::Release);
    #[cfg(unix)]
    unsafe {
        libc::signal(
            libc::SIGINT,
            on_unix_termination_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            on_unix_termination_signal as *const () as libc::sighandler_t,
        );
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

/// CLI control actions dispatched to a resident `voxflow-linux-daemon` over Unix domain socket IPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliSessionAction {
    Start,
    Stop,
    Toggle,
    Cancel,
}

impl CliSessionAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Toggle => "toggle",
            Self::Cancel => "cancel",
        }
    }
}

/// CLI control actions targeting Anker Soundcore Work (`D3200`) BLE pairing and status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliBeanAction {
    Pair,
    Unpair,
    SetHotMic { enabled: bool },
    Status,
}

impl CliBeanAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pair => "pair_bean",
            Self::Unpair => "unpair_bean",
            Self::SetHotMic { .. } => "bean_hot_mic",
            Self::Status => "bean_status",
        }
    }
}

/// Structured response returned by `start`, `stop`, `toggle`, and `cancel` CLI invocations.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CliActionReport {
    pub action: String,
    pub socket_path: String,
    pub daemon_autostarted: bool,
    pub acknowledged_op: String,
}

/// Structured output returned by `--status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatusSummary {
    pub version: String,
    pub socket_path: String,
    #[serde(default)]
    pub daemon_running: bool,
    pub lexicon_path: String,
    pub lexicon_entries: usize,
    pub capabilities: HardwareCapabilities,
    pub profile: RuntimeProfile,
    #[serde(default)]
    pub bean: BeanStatusSummary,
}

/// Structured output returned by `--transcribe-wav`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WavTranscriptionReport {
    pub wav_path: String,
    pub app_id: String,
    pub context_profile: AppContextProfile,
    pub audio_duration_ms: u64,
    pub conditioned_rms_dbfs: f32,
    pub partial_preedits: Vec<String>,
    pub raw_transcript: String,
    pub polished_text: String,
    pub total_pipeline_ms: u64,
    pub hardware_tier: String,
    pub compute_backend: String,
}

fn send_bean_ipc_request_on_stream(
    stream: &mut UnixStream,
    socket_path: &Path,
    request: &IpcRequest,
) -> VoxResult<BeanStatusSummary> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut payload = serde_json::to_vec(request).map_err(|e| VoxError::InvalidValue {
        field: "bean_ipc_request",
        reason: e.to_string(),
    })?;
    payload.push(b'\n');
    stream
        .write_all(&payload)
        .and_then(|()| stream.flush())
        .map_err(|e| VoxError::ContextUnavailable {
            detail: format!(
                "failed writing Bean IPC command to '{}': {e}",
                socket_path.display()
            ),
        })?;

    let mut reader = BufReader::new(stream);
    for _ in 0..32 {
        let mut line = String::new();
        use std::io::BufRead;
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Err(e) => {
                return Err(VoxError::ContextUnavailable {
                    detail: format!(
                        "failed reading Bean IPC reply from '{}': {e}",
                        socket_path.display()
                    ),
                });
            }
            Ok(_) => {
                if let Ok(ev) = serde_json::from_str::<IpcEvent>(line.trim()) {
                    match ev {
                        IpcEvent::BeanStatusReport { bean } => return Ok(bean),
                        IpcEvent::StatusReport { bean, .. } => return Ok(bean),
                        IpcEvent::Error { message } => {
                            return Err(VoxError::Inference {
                                stage: "bean_ipc_command",
                                detail: message,
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    Err(VoxError::ContextUnavailable {
        detail: format!(
            "daemon on '{}' closed connection without BeanStatusReport",
            socket_path.display()
        ),
    })
}

fn autostart_background_daemon(
    socket_path: &Path,
    socket_override: Option<&Path>,
) -> VoxResult<UnixStream> {
    let exe = env::current_exe().map_err(|e| VoxError::ContextUnavailable {
        detail: format!("failed resolving current executable for autostart: {e}"),
    })?;
    let mut cmd = Command::new(exe);
    cmd.arg("--daemon");
    if let Some(sock) = socket_override {
        cmd.arg("--socket").arg(sock);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| VoxError::ContextUnavailable {
            detail: format!("failed spawning background voxflow-linux-daemon: {e}"),
        })?;
    for _ in 0..80 {
        thread::sleep(Duration::from_millis(35));
        if let Ok(s) = UnixStream::connect(socket_path) {
            return Ok(s);
        }
    }
    Err(VoxError::ContextUnavailable {
        detail: format!(
            "timed out waiting for background daemon socket '{}'",
            socket_path.display()
        ),
    })
}

/// Collects zero-config host hardware capabilities, runtime tier profile, lexicon status, and Bean status.
pub fn query_local_status(socket_override: Option<&Path>) -> VoxResult<DaemonStatusSummary> {
    let (capabilities, profile) = auto_profile()?;
    let socket_path = resolve_socket_path(socket_override);
    let bean_store = resolve_bean_pairing_store();
    let (daemon_running, bean) = match UnixStream::connect(&socket_path) {
        Ok(mut stream) => {
            let live_bean = send_bean_ipc_request_on_stream(
                &mut stream,
                &socket_path,
                &IpcRequest::BeanStatus,
            )
            .or_else(|_| BeanStatusSummary::from_offline_store(&bean_store))
            .unwrap_or_default();
            (true, live_bean)
        }
        Err(_) => (
            false,
            BeanStatusSummary::from_offline_store(&bean_store).unwrap_or_default(),
        ),
    };
    let lexicon_path = resolve_lexicon_path();
    let lexicon_entries = UserLexicon::load_from_path(&lexicon_path)
        .map(|l| l.entries().len())
        .unwrap_or(0);

    Ok(DaemonStatusSummary {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        socket_path: socket_path.display().to_string(),
        daemon_running,
        lexicon_path: lexicon_path.display().to_string(),
        lexicon_entries,
        capabilities,
        profile,
        bean,
    })
}

fn send_debug_ipc_request_on_stream(
    stream: &mut UnixStream,
    socket_path: &Path,
    request: &IpcRequest,
) -> VoxResult<DebugStatusSummary> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut payload = serde_json::to_vec(request).map_err(|e| VoxError::InvalidValue {
        field: "debug_ipc_request",
        reason: e.to_string(),
    })?;
    payload.push(b'\n');
    stream
        .write_all(&payload)
        .and_then(|()| stream.flush())
        .map_err(|e| VoxError::ContextUnavailable {
            detail: format!(
                "failed writing Debug Inspector IPC command to '{}': {e}",
                socket_path.display()
            ),
        })?;

    let mut reader = BufReader::new(stream);
    for _ in 0..32 {
        let mut line = String::new();
        use std::io::BufRead;
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Err(e) => {
                return Err(VoxError::ContextUnavailable {
                    detail: format!(
                        "failed reading Debug Inspector IPC reply from '{}': {e}",
                        socket_path.display()
                    ),
                });
            }
            Ok(_) => {
                if let Ok(ev) = serde_json::from_str::<IpcEvent>(line.trim()) {
                    match ev {
                        IpcEvent::DebugStatusReport { status } => return Ok(status),
                        IpcEvent::Error { message } => {
                            return Err(VoxError::Inference {
                                stage: "debug_ipc_command",
                                detail: message,
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    Err(VoxError::ContextUnavailable {
        detail: format!(
            "daemon on '{}' closed connection without DebugStatusReport",
            socket_path.display()
        ),
    })
}

fn build_offline_debug_status(socket_path: &Path) -> VoxResult<DebugStatusSummary> {
    let (capabilities, profile) = auto_profile()?;
    let overrides_path = resolve_debug_overrides_path();
    let overrides = load_pipeline_overrides(&overrides_path);
    let capture_dir = resolve_debug_capture_dir();
    let capture_store = DebugCaptureStore::open(capture_dir.clone());
    let (qwen_model_installed, installed_asr_models, installed_qwen_backends) =
        match ModelBundlePaths::auto_discover(&profile) {
            Ok(b) => (
                is_linux_qwen_backend_installed(&b.models_root, overrides.qwen_backend),
                detect_installed_linux_asr_models(&b.models_root),
                detect_installed_linux_qwen_backends(&b.models_root),
            ),
            Err(_) => (false, Vec::new(), Vec::new()),
        };
    let bean =
        BeanStatusSummary::from_offline_store(&resolve_bean_pairing_store()).unwrap_or_default();

    Ok(DebugStatusSummary {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        socket_path: socket_path.display().to_string(),
        daemon_running: false,
        overrides_path: overrides_path.display().to_string(),
        capture_dir: capture_dir.display().to_string(),
        overrides,
        qwen_model_installed,
        installed_asr_models,
        installed_qwen_backends,
        session_state: "Offline".to_owned(),
        live_rms_dbfs: -96.0,
        secure_field_active: false,
        audio_backend: "offline".to_owned(),
        hud_backend: "offline".to_owned(),
        capabilities,
        profile,
        bean,
        bean_debug_stats: Default::default(),
        recent_captures: capture_store.records().to_vec(),
    })
}

/// Queries live or persisted `--debug-status` including `PipelineOverrideConfig`, Bean telemetry, and recent WAV captures.
pub fn query_debug_status(socket_override: Option<&Path>) -> VoxResult<DebugStatusSummary> {
    let socket_path = resolve_socket_path(socket_override);
    if let Ok(mut stream) = UnixStream::connect(&socket_path) {
        if let Ok(live) =
            send_debug_ipc_request_on_stream(&mut stream, &socket_path, &IpcRequest::DebugStatus)
        {
            return Ok(live);
        }
    }
    build_offline_debug_status(&socket_path)
}

/// Updates the active ASR model on the resident Linux daemon over IPC and persists `debug_overrides.json`.
pub fn send_cli_set_asr_model(
    selection: AsrModelSelection,
    socket_override: Option<&Path>,
) -> VoxResult<DebugStatusSummary> {
    let valid = validate_linux_asr_model(selection)?;
    let socket_path = resolve_socket_path(socket_override);
    if let Ok(mut stream) = UnixStream::connect(&socket_path) {
        return send_debug_ipc_request_on_stream(
            &mut stream,
            &socket_path,
            &IpcRequest::DebugSetAsrModel { asr_model: valid },
        );
    }
    let overrides_path = resolve_debug_overrides_path();
    let mut cfg = load_pipeline_overrides(&overrides_path);
    cfg.asr_model = valid;
    save_pipeline_overrides_atomic(&overrides_path, &cfg)?;
    build_offline_debug_status(&socket_path)
}

/// Updates the active Qwen SLM polish policy on the resident Linux daemon over IPC and persists `debug_overrides.json`.
pub fn send_cli_set_qwen_mode(
    mode: QwenPolishMode,
    socket_override: Option<&Path>,
) -> VoxResult<DebugStatusSummary> {
    let socket_path = resolve_socket_path(socket_override);
    if let Ok(mut stream) = UnixStream::connect(&socket_path) {
        return send_debug_ipc_request_on_stream(
            &mut stream,
            &socket_path,
            &IpcRequest::DebugSetQwenMode { qwen_mode: mode },
        );
    }
    let overrides_path = resolve_debug_overrides_path();
    let mut cfg = load_pipeline_overrides(&overrides_path);
    cfg.qwen_mode = mode;
    save_pipeline_overrides_atomic(&overrides_path, &cfg)?;
    build_offline_debug_status(&socket_path)
}

/// Best-effort IPC notification asking a running daemon to reload `debug_index.json` after an offline CLI update.
pub fn notify_daemon_reload_captures(socket_override: Option<&Path>) {
    let socket_path = resolve_socket_path(socket_override);
    if let Ok(mut stream) = UnixStream::connect(&socket_path) {
        let _ = send_debug_ipc_request_on_stream(
            &mut stream,
            &socket_path,
            &IpcRequest::DebugReloadCaptures,
        );
    }
}

/// Updates the active `ncnn` Qwen SLM backend (`auto`, `0.6B`, `3.5-2B`, `3.5-4B`) over IPC and persists `debug_overrides.json`.
pub fn send_cli_set_qwen_backend(
    selection: QwenBackendSelection,
    socket_override: Option<&Path>,
) -> VoxResult<DebugStatusSummary> {
    let valid = validate_linux_qwen_backend(selection)?;
    let socket_path = resolve_socket_path(socket_override);
    if let Ok(mut stream) = UnixStream::connect(&socket_path) {
        return send_debug_ipc_request_on_stream(
            &mut stream,
            &socket_path,
            &IpcRequest::DebugSetQwenBackend {
                qwen_backend: valid,
            },
        );
    }
    let overrides_path = resolve_debug_overrides_path();
    let mut cfg = load_pipeline_overrides(&overrides_path);
    cfg.qwen_backend = valid;
    save_pipeline_overrides_atomic(&overrides_path, &cfg)?;
    build_offline_debug_status(&socket_path)
}

/// Routes `--pair-bean`, `--unpair-bean`, `--bean-hot-mic`, and `--bean-status` over Unix domain
/// socket IPC to the resident daemon, reading [`BeanPairingStore`] directly when offline.
pub fn send_cli_bean_action(
    action: CliBeanAction,
    socket_override: Option<&Path>,
) -> VoxResult<BeanStatusSummary> {
    let store = resolve_bean_pairing_store();
    send_cli_bean_action_with_store(action, socket_override, &store, true)
}

/// Dispatches a [`CliBeanAction`] against `socket_override` and `store`.
pub fn send_cli_bean_action_with_store(
    action: CliBeanAction,
    socket_override: Option<&Path>,
    store: &BeanPairingStore,
    allow_autostart: bool,
) -> VoxResult<BeanStatusSummary> {
    let socket_path = resolve_socket_path(socket_override);
    let stream_opt = match UnixStream::connect(&socket_path) {
        Ok(s) => Some(s),
        Err(_) => match action {
            CliBeanAction::Pair if allow_autostart => {
                Some(autostart_background_daemon(&socket_path, socket_override)?)
            }
            CliBeanAction::Pair => {
                return Err(VoxError::ContextUnavailable {
                    detail: format!(
                        "no voxflow-linux-daemon listening on '{}'",
                        socket_path.display()
                    ),
                });
            }
            CliBeanAction::Status => return BeanStatusSummary::from_offline_store(store),
            CliBeanAction::Unpair => {
                store.clear()?;
                return BeanStatusSummary::from_offline_store(store);
            }
            CliBeanAction::SetHotMic { enabled } => {
                if let Some(mut record) = store.load()? {
                    record.hot_mic_standby = enabled;
                    store.save(&record)?;
                }
                return BeanStatusSummary::from_offline_store(store);
            }
        },
    };

    let mut stream = stream_opt.expect("connected or returned offline");
    let request = match action {
        CliBeanAction::Pair => IpcRequest::BeanPair { timestamp_ms: None },
        CliBeanAction::Unpair => IpcRequest::BeanUnpair { timestamp_ms: None },
        CliBeanAction::SetHotMic { enabled } => IpcRequest::BeanSetHotMic {
            enabled,
            timestamp_ms: None,
        },
        CliBeanAction::Status => IpcRequest::BeanStatus,
    };

    send_bean_ipc_request_on_stream(&mut stream, &socket_path, &request)
}

/// Synchronizes [`BeanController`] and [`VoxOrchestrator`] on each daemon tick, returning the
/// drive outcome and whether Bean audio capture suppresses opening local `cpal` [`AudioCaptureEngine`].
pub fn step_bean_and_orchestrator<F>(
    bean_controller: &mut BeanController,
    orchestrator: &mut VoxOrchestrator,
    external_wav_fed_in_session: bool,
    local_cpal_already_open: bool,
    now: Millis,
    resolve_button_context: F,
) -> (BeanDriveOutcome, bool)
where
    F: FnOnce() -> (AppContextProfile, SurroundingContext),
{
    let host_wants_bean_capture =
        orchestrator.is_mic_active() && !external_wav_fed_in_session && !local_cpal_already_open;
    let mut outcome =
        bean_controller.drive_orchestrator(orchestrator, host_wants_bean_capture, now);

    if outcome.button_start_requested
        && matches!(
            orchestrator.state(),
            VoxSessionState::Idle
                | VoxSessionState::CommittedWatch { .. }
                | VoxSessionState::Notice { .. }
        )
    {
        let (ctx_profile, surrounding) = resolve_button_context();
        if orchestrator
            .trigger_down(now, ctx_profile, surrounding)
            .and_then(|_| orchestrator.trigger_up(now))
            .is_ok()
        {
            let latched = bean_controller.drive_orchestrator(orchestrator, true, now);
            outcome.phase = latched.phase;
            outcome.bean_capturing_audio = latched.bean_capturing_audio;
            outcome.status_text = latched.status_text;
            outcome.button_commit_requested |= latched.button_commit_requested;
            outcome.stream_lost |= latched.stream_lost;
        }
    }

    if outcome.button_commit_requested {
        if let VoxSessionState::Capturing {
            mode, started_at, ..
        } = orchestrator.state()
        {
            match mode {
                TriggerMode::PushToTalk => {
                    let seal_at =
                        Millis::new(now.as_u64().max(started_at.as_u64().saturating_add(250)));
                    let _ = orchestrator.trigger_up(seal_at);
                }
                TriggerMode::ToggleToTalk | TriggerMode::HandsFreeLocked => {
                    let _ = orchestrator.enter_pressed(now);
                }
            }
        }
    }

    if outcome.stream_lost && orchestrator.is_mic_active() {
        let _ = orchestrator.mic_disconnected(now);
    }

    let bean_suppresses_local_mic = !external_wav_fed_in_session
        && !local_cpal_already_open
        && (bean_controller.is_ready_for_capture() || outcome.bean_capturing_audio);
    (outcome, bean_suppresses_local_mic)
}

/// Sends a `start`, `stop`, `toggle`, or `cancel` control command to the resident Linux daemon,
/// auto-starting `--daemon` in the background when `start` or `toggle` finds no listener.
pub fn send_cli_session_action(
    action: CliSessionAction,
    socket_override: Option<&Path>,
) -> VoxResult<CliActionReport> {
    let socket_path = resolve_socket_path(socket_override);
    let mut daemon_autostarted = false;

    let stream_opt = match UnixStream::connect(&socket_path) {
        Ok(s) => Some(s),
        Err(_) => match action {
            CliSessionAction::Stop | CliSessionAction::Cancel => None,
            CliSessionAction::Start | CliSessionAction::Toggle => {
                let connected = autostart_background_daemon(&socket_path, socket_override)?;
                daemon_autostarted = true;
                Some(connected)
            }
        },
    };

    let Some(mut stream) = stream_opt else {
        return Ok(CliActionReport {
            action: action.as_str().to_owned(),
            socket_path: socket_path.display().to_string(),
            daemon_autostarted: false,
            acknowledged_op: "noop_idle".to_owned(),
        });
    };

    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let request = match action {
        CliSessionAction::Start => IpcRequest::CliStart {
            timestamp_ms: None,
            context: probe_active_desktop_context(),
        },
        CliSessionAction::Stop => IpcRequest::CliStop { timestamp_ms: None },
        CliSessionAction::Toggle => IpcRequest::CliToggle {
            timestamp_ms: None,
            context: probe_active_desktop_context(),
        },
        CliSessionAction::Cancel => IpcRequest::Cancel { timestamp_ms: None },
    };

    let mut payload = serde_json::to_vec(&request).map_err(|e| VoxError::InvalidValue {
        field: "cli_ipc_request",
        reason: e.to_string(),
    })?;
    payload.push(b'\n');
    stream
        .write_all(&payload)
        .and_then(|()| stream.flush())
        .map_err(|e| VoxError::ContextUnavailable {
            detail: format!("failed writing CLI command to '{}': {e}", socket_path.display()),
        })?;

    let mut reader = BufReader::new(stream);
    let mut ack_op = action.as_str().to_owned();
    for _ in 0..32 {
        let mut line = String::new();
        use std::io::BufRead;
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Ok(ev) = serde_json::from_str::<IpcEvent>(line.trim()) {
                    match ev {
                        IpcEvent::Ack { op } => {
                            ack_op = op;
                            break;
                        }
                        IpcEvent::Error { message } => {
                            return Err(VoxError::Inference {
                                stage: "cli_ipc_command",
                                detail: message,
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    Ok(CliActionReport {
        action: action.as_str().to_owned(),
        socket_path: socket_path.display().to_string(),
        daemon_autostarted,
        acknowledged_op: ack_op,
    })
}

fn ensure_pipewire_microphone_source() {
    for var in ["VOXFLOW_AUDIO_DEVICE", "PIPEWIRE_NODE", "PULSE_SOURCE"] {
        if env::var_os(var).is_some_and(|v| !v.is_empty()) {
            return;
        }
    }
    let Ok(info_out) = Command::new("pactl")
        .arg("info")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return;
    };
    if !info_out.status.success() {
        return;
    }
    let info_str = String::from_utf8_lossy(&info_out.stdout);
    let default_src = info_str
        .lines()
        .find_map(|ln| ln.strip_prefix("Default Source:"))
        .map(str::trim)
        .unwrap_or("");
    let default_lower = default_src.to_ascii_lowercase();
    let needs_override = default_src.is_empty()
        || default_lower.ends_with(".monitor")
        || (default_lower.contains("line") && !default_lower.contains("mic"));
    if !needs_override {
        return;
    }

    let Ok(list_out) = Command::new("pactl")
        .args(["list", "sources", "short"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return;
    };
    if !list_out.status.success() {
        return;
    }
    let list_str = String::from_utf8_lossy(&list_out.stdout);
    let mut fallback_input: Option<String> = None;
    for line in list_str.lines() {
        let mut cols = line.split_whitespace();
        let _idx = cols.next();
        let Some(name) = cols.next() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".monitor") {
            continue;
        }
        if lower.contains("mic") {
            env::set_var("PIPEWIRE_NODE", name);
            env::set_var("PULSE_SOURCE", name);
            return;
        }
        if fallback_input.is_none() && !lower.contains("line") {
            fallback_input = Some(name.to_owned());
        }
    }
    if default_lower.ends_with(".monitor") {
        if let Some(cand) = fallback_input {
            env::set_var("PIPEWIRE_NODE", &cand);
            env::set_var("PULSE_SOURCE", &cand);
        }
    }
}

#[derive(Default)]
struct CaptureSinkState {
    partials: Vec<String>,
    committed: Option<String>,
    latest_hud: Option<HudViewModel>,
}

struct InMemoryCaptureSink {
    shared: Arc<Mutex<CaptureSinkState>>,
}

impl TextInjector for InMemoryCaptureSink {
    fn update_preedit(&mut self, partial_text: &str) -> VoxResult<()> {
        let mut guard = self.shared.lock().expect("capture sink mutex poisoned");
        if guard.partials.last().map(String::as_str) != Some(partial_text) {
            guard.partials.push(partial_text.to_owned());
        }
        Ok(())
    }

    fn clear_preedit(&mut self) -> VoxResult<()> {
        Ok(())
    }

    fn commit_text(&mut self, final_text: &str, _replace_selection: bool) -> VoxResult<InjectionOutcome> {
        let mut guard = self.shared.lock().expect("capture sink mutex poisoned");
        guard.committed = Some(final_text.to_owned());
        Ok(InjectionOutcome::CommittedNativeIme)
    }
}

impl OrchestratorObserver for InMemoryCaptureSink {
    fn on_hud_update(&mut self, snapshot: &HudViewModel) {
        let mut guard = self.shared.lock().expect("capture sink mutex poisoned");
        guard.latest_hud = Some(snapshot.clone());
    }

    fn on_replace_last_commit(&mut self, _old_text: &str, new_text: &str) -> VoxResult<()> {
        let mut guard = self.shared.lock().expect("capture sink mutex poisoned");
        guard.committed = Some(new_text.to_owned());
        Ok(())
    }

    fn on_clipboard_fallback(&mut self, _text: &str) -> VoxResult<()> {
        Ok(())
    }
}

/// Runs the full local DSP (`Butterworth 80Hz HPF` + `SpeechGatedAgc` + `SoftKneeLimiter`) +
/// `ncnn` (`Silero VAD` + `StreamingZipformer` + `SenseVoiceSmall-INT8`) + `FastPolishEngine`
/// + `VoxOrchestrator` pipeline on a `.wav` file.
pub fn transcribe_wav_file(wav_path: &Path, app_id: Option<&str>) -> VoxResult<WavTranscriptionReport> {
    let t_start = Instant::now();
    let (_caps, profile) = auto_profile()?;
    let mut pcm_16k = read_wav_16khz_mono(wav_path)?;
    let audio_duration_ms = (pcm_16k.len() as u64).saturating_mul(1_000) / 16_000;

    let lexicon_path = resolve_lexicon_path();
    let lexicon = UserLexicon::load_from_path(&lexicon_path).unwrap_or_default();

    let vad = NcnnSileroVad::from_profile(&profile)?;
    let speech = NcnnSpeechEngine::from_profile(profile.clone())?;
    let polish = voxflow_asr::build_local_polish_engine(&profile);

    let shared_sink = Arc::new(Mutex::new(CaptureSinkState::default()));
    let injector = InMemoryCaptureSink {
        shared: Arc::clone(&shared_sink),
    };
    let observer = InMemoryCaptureSink {
        shared: Arc::clone(&shared_sink),
    };

    let mut orchestrator = VoxOrchestrator::builder()
        .sample_rate(SampleRateHz::PCM_16KHZ)
        .pre_roll_window(Millis::new(600))
        .vad_engine(Box::new(vad))
        .speech_engine(Box::new(speech))
        .polish_backend(Box::new(polish))
        .text_injector(Box::new(injector))
        .observer(Box::new(observer))
        .build();

    orchestrator.set_lexicon(lexicon.entries().to_vec())?;

    let app = app_id.unwrap_or("org.freedesktop.TextEditor");
    let ctx_payload = IpcContextPayload {
        app_name: app.to_owned(),
        app_id: app.to_owned(),
        supports_preedit: true,
        ..IpcContextPayload::default()
    };
    let (context_profile, surrounding) = ctx_payload.into_domain_context();

    let mut clock_ms = 0_u64;
    orchestrator.trigger_down(
        Millis::new(clock_ms),
        context_profile.clone(),
        surrounding,
    )?;

    let mut conditioning = VoxtConditioningChain::new(SampleRateHz::PCM_16KHZ);
    let mut analyzer = WaveformBarAnalyzer::new(SampleRateHz::PCM_16KHZ);
    let mut last_rms_db = -96.0_f32;

    for chunk in pcm_16k.chunks_mut(512) {
        let rms = conditioning.process_in_place(chunk);
        last_rms_db = rms.as_f32();
        let bars = analyzer.analyze_and_step(chunk, 0.032);
        orchestrator.set_custom_meter_bars(Some(bars));
        clock_ms = clock_ms.saturating_add(32);
        orchestrator.push_audio(chunk, SampleRateHz::PCM_16KHZ, Millis::new(clock_ms))?;
    }

    clock_ms = clock_ms.saturating_add(250);
    orchestrator.trigger_up(Millis::new(clock_ms))?;

    let raw_transcript = match orchestrator.state() {
        voxflow_core::VoxSessionState::CommittedWatch { raw_transcript, .. } => {
            raw_transcript.text.clone()
        }
        _ => String::new(),
    };

    let guard = shared_sink.lock().expect("capture sink mutex poisoned");
    let polished_text = guard.committed.clone().unwrap_or_default();
    let partial_preedits = guard.partials.clone();
    drop(guard);

    let total_pipeline_ms = t_start.elapsed().as_millis() as u64;

    Ok(WavTranscriptionReport {
        wav_path: wav_path.display().to_string(),
        app_id: app.to_owned(),
        context_profile,
        audio_duration_ms,
        conditioned_rms_dbfs: last_rms_db,
        partial_preedits,
        raw_transcript,
        polished_text,
        total_pipeline_ms,
        hardware_tier: format!("{:?}", profile.tier),
        compute_backend: format!("{:?}", profile.backend),
    })
}

type ClientWriter = Arc<Mutex<(UnixStream, WireFraming)>>;

struct RouterShared {
    clients: HashMap<u64, ClientWriter>,
    active_ime_client: Option<u64>,
    active_session_id: u64,
    active_profile: AppContextProfile,
    active_is_secure: bool,
    latest_hud: Option<HudViewModel>,
    last_ipc_hud_emit: Option<Instant>,
    last_ipc_hud_key: Option<(bool, u32, u32)>,
    hud_dirty: bool,
}

impl Default for RouterShared {
    fn default() -> Self {
        Self {
            clients: HashMap::new(),
            active_ime_client: None,
            active_session_id: 0,
            active_profile: AppContextProfile::ProseDocument,
            active_is_secure: false,
            latest_hud: None,
            last_ipc_hud_emit: None,
            last_ipc_hud_key: None,
            hud_dirty: false,
        }
    }
}

impl RouterShared {
    fn send_to_active_ime(&mut self, event: &IpcEvent) -> bool {
        let Some(cid) = self.active_ime_client else {
            return false;
        };
        let Some(writer_arc) = self.clients.get(&cid).cloned() else {
            self.active_ime_client = None;
            return false;
        };
        let mut guard = match writer_arc.lock() {
            Ok(g) => g,
            Err(_) => {
                self.clients.remove(&cid);
                self.active_ime_client = None;
                return false;
            }
        };
        let framing = guard.1;
        if write_ipc_event(&mut guard.0, event, framing).is_err() {
            drop(guard);
            self.clients.remove(&cid);
            self.active_ime_client = None;
            return false;
        }
        true
    }

    fn broadcast_hud(&mut self, snapshot: &HudViewModel) {
        let key = (
            snapshot.visible,
            snapshot.signal.discriminant_u32(),
            snapshot.geometry.discriminant_u32(),
        );
        let now = Instant::now();
        let structural_change = self.last_ipc_hud_key != Some(key);
        let elapsed_ok = self
            .last_ipc_hud_emit
            .is_none_or(|prev| now.duration_since(prev) >= Duration::from_millis(33));
        if !structural_change && !elapsed_ok {
            return;
        }
        self.last_ipc_hud_key = Some(key);
        self.last_ipc_hud_emit = Some(now);

        let event = IpcEvent::HudSnapshot {
            snapshot: snapshot.clone(),
        };
        let mut dead = Vec::new();
        for (&cid, writer_arc) in &self.clients {
            if let Ok(mut guard) = writer_arc.lock() {
                let framing = guard.1;
                if write_ipc_event(&mut guard.0, &event, framing).is_err() {
                    dead.push(cid);
                }
            } else {
                dead.push(cid);
            }
        }
        for cid in dead {
            self.clients.remove(&cid);
            if self.active_ime_client == Some(cid) {
                self.active_ime_client = None;
            }
        }
    }
}

struct DaemonImeAdapter {
    router: Arc<Mutex<RouterShared>>,
}

impl TextInjector for DaemonImeAdapter {
    fn update_preedit(&mut self, partial_text: &str) -> VoxResult<()> {
        let mut guard = self.router.lock().expect("router mutex poisoned");
        let sid = guard.active_session_id;
        let _ = guard.send_to_active_ime(&IpcEvent::SetPreedit {
            session_id: sid,
            text: partial_text.to_owned(),
            cursor_bytes: partial_text.len(),
        });
        Ok(())
    }

    fn clear_preedit(&mut self) -> VoxResult<()> {
        let mut guard = self.router.lock().expect("router mutex poisoned");
        let sid = guard.active_session_id;
        let _ = guard.send_to_active_ime(&IpcEvent::ClearPreedit { session_id: sid });
        Ok(())
    }

    fn commit_text(
        &mut self,
        final_text: &str,
        replace_selection: bool,
    ) -> VoxResult<InjectionOutcome> {
        let (delivered, profile, is_secure) = {
            let mut guard = self.router.lock().expect("router mutex poisoned");
            let sid = guard.active_session_id;
            let ok = guard.send_to_active_ime(&IpcEvent::CommitText {
                session_id: sid,
                text: final_text.to_owned(),
                replace_selection,
            });
            (ok, guard.active_profile.clone(), guard.active_is_secure)
        };

        if delivered {
            return Ok(InjectionOutcome::CommittedNativeIme);
        }

        let seq = NEXT_CLIPBOARD_SEQ.fetch_add(1, Ordering::Relaxed);
        inject_fallback_text(final_text, &profile, is_secure, seq)
    }
}

impl OrchestratorObserver for DaemonImeAdapter {
    fn on_hud_update(&mut self, snapshot: &HudViewModel) {
        let mut guard = self.router.lock().expect("router mutex poisoned");
        if let Some(sid) = snapshot.session_id {
            guard.active_session_id = sid.as_u64();
        }
        guard.latest_hud = Some(snapshot.clone());
        guard.hud_dirty = true;
        guard.broadcast_hud(snapshot);
    }

    fn on_replace_last_commit(&mut self, old_text: &str, new_text: &str) -> VoxResult<()> {
        let mut guard = self.router.lock().expect("router mutex poisoned");
        let sid = guard.active_session_id;
        let delete_chars = old_text.chars().count();
        let _ = guard.send_to_active_ime(&IpcEvent::ReplaceCommit {
            session_id: sid,
            delete_chars,
            old_text: old_text.to_owned(),
            new_text: new_text.to_owned(),
        });
        Ok(())
    }

    fn on_clipboard_fallback(&mut self, text: &str) -> VoxResult<()> {
        let mut guard = self.router.lock().expect("router mutex poisoned");
        let sid = guard.active_session_id;
        let sent = guard.send_to_active_ime(&IpcEvent::ClipboardFallback {
            session_id: sid,
            text: text.to_owned(),
        });
        drop(guard);
        if !sent {
            let _ = copy_to_system_clipboard(text);
        }
        Ok(())
    }
}

enum DaemonLoopMsg {
    ClientConnected {
        client_id: u64,
        writer: ClientWriter,
    },
    ClientFrame {
        client_id: u64,
        writer: ClientWriter,
        framing: WireFraming,
        request: IpcRequest,
    },
    ClientDisconnected {
        client_id: u64,
    },
    InspectorDownloadFinished {
        bundle: DownloadableModelBundle,
        result: VoxResult<ModelDownloadReport>,
    },
    InspectorEvalFinished {
        utterance_id: u64,
        expected_transcript: Option<String>,
        result: VoxResult<LinuxEvalWavReport>,
    },
    InspectorFeedbackFinished {
        utterance_id: u64,
        expected_transcript: String,
        tag_slugs: Vec<String>,
        result: VoxResult<(voxflow_eval::SavedEvalCaseReceipt, Option<voxflow_eval::HfUploadReceipt>)>,
    },
}

fn prepare_unix_listener(socket_path: &Path) -> VoxResult<UnixListener> {
    if let Some(parent) = socket_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| VoxError::ContextUnavailable {
                detail: format!("failed creating socket parent dir '{}': {e}", parent.display()),
            })?;
        }
    }

    if socket_path.exists() {
        match UnixStream::connect(socket_path) {
            Ok(_) => {
                return Err(VoxError::ContextUnavailable {
                    detail: format!(
                        "another voxflow-linux-daemon instance is already listening on '{}'",
                        socket_path.display()
                    ),
                });
            }
            Err(_) => {
                let _ = fs::remove_file(socket_path);
            }
        }
    }

    let listener = UnixListener::bind(socket_path).map_err(|e| VoxError::ContextUnavailable {
        detail: format!("failed binding Unix socket '{}': {e}", socket_path.display()),
    })?;
    let _ = fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600));
    Ok(listener)
}

fn send_direct_reply(writer: &ClientWriter, event: &IpcEvent) {
    if let Ok(mut guard) = writer.lock() {
        let framing = guard.1;
        let _ = write_ipc_event(&mut guard.0, event, framing);
    }
}

fn persist_observations_to_lexicon(
    orchestrator: &mut VoxOrchestrator,
    lexicon: &mut UserLexicon,
    lexicon_path: &Path,
) {
    let mut mutated = false;
    while let Some(obs) = orchestrator.pop_observation() {
        let before_count = lexicon.entries().len();
        let promoted: Option<_> = lexicon.observe_commit_edit(&obs);
        if promoted.is_some() || lexicon.entries().len() != before_count || is_valid_observation(&obs) {
            mutated = true;
        }
    }
    if mutated {
        let _ = lexicon.save_atomic(lexicon_path);
        let _ = orchestrator.set_lexicon(lexicon.entries().to_vec());
    }
}

fn is_valid_observation(obs: &CommitObservation) -> bool {
    !obs.committed_text.is_empty() && !obs.edited_text.is_empty()
}

fn format_session_state_label(state: &VoxSessionState) -> String {
    match state {
        VoxSessionState::Idle => "Idle".to_owned(),
        VoxSessionState::Capturing { mode, .. } => format!("Capturing ({mode:?})"),
        VoxSessionState::Polishing { .. } => "Polishing".to_owned(),
        VoxSessionState::Injecting { .. } => "Injecting".to_owned(),
        VoxSessionState::CommittedWatch { .. } => "CommittedWatch".to_owned(),
        VoxSessionState::Notice { kind, .. } => format!("Notice ({kind:?})"),
    }
}

fn flush_completed_debug_capture(
    capture_tap: &Arc<Mutex<UtteranceCaptureTap>>,
    capture_store: &mut DebugCaptureStore,
    bean_controller: &mut BeanController,
    state: &VoxSessionState,
    active_qwen_mode: QwenPolishMode,
    active_qwen_backend: QwenBackendSelection,
) {
    if state.is_capturing_audio()
        || matches!(
            state,
            VoxSessionState::Polishing { .. } | VoxSessionState::Injecting { .. }
        )
    {
        return;
    }
    let completed = capture_tap
        .lock()
        .expect("capture tap mutex poisoned")
        .take_completed_with_backend(active_qwen_mode, active_qwen_backend);
    if let Some(done) = completed {
        let raw_bean = if bean_controller.raw_utterance_len() > 0 {
            bean_controller.take_raw_utterance_pcm(usize::MAX)
        } else {
            Vec::new()
        };
        let _ = capture_store.record_completed_with_raw_bean(done, &raw_bean);
    }
}

fn arm_capture_tap_for_new_session(
    capture_tap: &Arc<Mutex<UtteranceCaptureTap>>,
    source: AudioCaptureSourceKind,
    surrounding: &SurroundingContext,
    profile: &AppContextProfile,
) {
    let app_label = if !surrounding.app_id.trim().is_empty() {
        surrounding.app_id.clone()
    } else if !surrounding.app_name.trim().is_empty() {
        surrounding.app_name.clone()
    } else {
        "unknown".to_owned()
    };
    if let Ok(mut tap) = capture_tap.lock() {
        tap.arm_session(
            source,
            app_label,
            profile.clone(),
            surrounding.is_secure_field,
        );
    }
}

/// Runs the resident Linux voice IME daemon serving Unix domain socket IPC, PipeWire/ALSA mic capture,
/// and the non-activating Wayland/X11 floating capsule HUD.
pub fn run_daemon(socket_override: Option<&Path>, disable_hud: bool) -> VoxResult<()> {
    install_signal_handlers();
    ensure_wayland_compositor_env();
    let local_shutdown = Arc::new(AtomicBool::new(false));
    let accept_shutdown = Arc::clone(&local_shutdown);

    let (capabilities, profile) = auto_profile()?;
    let socket_path = resolve_socket_path(socket_override);
    let lexicon_path = resolve_lexicon_path();
    let mut lexicon = UserLexicon::load_from_path(&lexicon_path).unwrap_or_default();
    let overrides_path = resolve_debug_overrides_path();
    let mut pipeline_overrides: PipelineOverrideConfig = load_pipeline_overrides(&overrides_path);
    let capture_dir = resolve_debug_capture_dir();
    let mut debug_capture_store = DebugCaptureStore::open(capture_dir.clone());

    let hud_handle = if disable_hud {
        None
    } else {
        Some(DesktopHudHandle::init()?)
    };
    let hud_backend = hud_handle
        .as_ref()
        .map_or(LinuxHudBackend::HeadlessNone, DesktopHudHandle::backend);

    let model_bundles = ModelBundlePaths::auto_discover(&profile)?;
    let vad = NcnnSileroVad::from_profile(&profile)?;
    let capture_tap = Arc::new(Mutex::new(UtteranceCaptureTap::new()));
    let speech_ctrl = Arc::new(Mutex::new(LinuxSpeechController::new(
        profile.clone(),
        model_bundles.clone(),
        pipeline_overrides.asr_model,
    )?));
    pipeline_overrides.asr_model = speech_ctrl
        .lock()
        .expect("speech ctrl mutex poisoned")
        .active_model();
    let qwen_mode_shared = Arc::new(Mutex::new(pipeline_overrides.qwen_mode));
    let speech =
        ConfigurableLinuxSpeechEngine::new(Arc::clone(&speech_ctrl), Arc::clone(&capture_tap));
    let polish_ctrl = ConfigurableLinuxPolishBackend::from_profile_bundle_and_backend(
        &profile,
        &model_bundles,
        Arc::clone(&qwen_mode_shared),
        pipeline_overrides.qwen_backend,
        Some(Arc::clone(&capture_tap)),
    );
    pipeline_overrides.qwen_backend = polish_ctrl.qwen_backend();

    let router = Arc::new(Mutex::new(RouterShared::default()));
    let injector = DaemonImeAdapter {
        router: Arc::clone(&router),
    };
    let observer = DaemonImeAdapter {
        router: Arc::clone(&router),
    };

    let mut orchestrator = VoxOrchestrator::builder()
        .sample_rate(SampleRateHz::PCM_16KHZ)
        .pre_roll_window(Millis::new(600))
        .vad_engine(Box::new(vad))
        .speech_engine(Box::new(speech))
        .polish_backend(Box::new(polish_ctrl.clone()))
        .text_injector(Box::new(injector))
        .observer(Box::new(observer))
        .build();
    orchestrator.set_lexicon(lexicon.entries().to_vec())?;

    let listener = prepare_unix_listener(&socket_path)?;
    let (tx, rx) = mpsc::channel::<DaemonLoopMsg>();
    let accept_tx = tx.clone();
    let socket_cleanup_path: PathBuf = socket_path.clone();

    thread::spawn(move || {
        let mut next_id = 1_u64;
        for incoming in listener.incoming() {
            if accept_shutdown.load(Ordering::Acquire) || SHUTDOWN_SIGNALED.load(Ordering::Acquire)
            {
                break;
            }
            let Ok(stream) = incoming else {
                if accept_shutdown.load(Ordering::Acquire)
                    || SHUTDOWN_SIGNALED.load(Ordering::Acquire)
                {
                    break;
                }
                continue;
            };
            let Ok(write_half) = stream.try_clone() else {
                continue;
            };
            let client_id = next_id;
            next_id = next_id.saturating_add(1);
            let writer: ClientWriter =
                Arc::new(Mutex::new((write_half, WireFraming::LineDelimitedJson)));
            if accept_tx
                .send(DaemonLoopMsg::ClientConnected {
                    client_id,
                    writer: Arc::clone(&writer),
                })
                .is_err()
            {
                break;
            }

            let client_tx = accept_tx.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                while let Ok(Some((request, framing))) = read_ipc_frame(&mut reader) {
                    if let Ok(mut guard) = writer.lock() {
                        guard.1 = framing;
                    }
                    if client_tx
                        .send(DaemonLoopMsg::ClientFrame {
                            client_id,
                            writer: Arc::clone(&writer),
                            framing,
                            request,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                let _ = client_tx.send(DaemonLoopMsg::ClientDisconnected { client_id });
            });
        }
    });

    let epoch = Instant::now();
    let bean_store = resolve_bean_pairing_store();
    let mut bean_controller = match BeanController::try_new(bean_store.clone()) {
        Ok(ctrl) => ctrl,
        Err(_) => {
            let _ = bean_store.clear();
            BeanController::try_new(bean_store)?
        }
    };
    let mut bluez_adapter = BluezBeanAdapter::new();
    bluez_adapter.flush_controller_cmds(&mut bean_controller);
    let mut last_tray_sync: Option<(BeanPhaseTag, bool, Option<u8>, String)> = None;
    #[derive(PartialEq, Eq)]
    struct DebugUiSyncKey {
        asr_model_tag: u32,
        qwen_mode_tag: u32,
        qwen_backend_tag: u32,
        asr_mask: u32,
        qwen_mask: u32,
        downloading_bundle_mask: u32,
        eval_busy: bool,
        feedback_busy: bool,
        bean_phase: BeanPhaseTag,
        bean_battery_pct: Option<u8>,
        is_secure: bool,
        session_label: String,
        audio_backend: String,
        workbench_status: String,
    }

    let mut last_debug_store_rev: u64 = 0;
    let mut last_debug_ui_key: Option<DebugUiSyncKey> = None;
    let mut last_debug_rms_sync: Option<Instant> = None;
    let hardware_inspector_label = format!(
        "{:?} · {:?} ({}/{} threads)",
        profile.tier, profile.backend, profile.streaming_threads, profile.batch_threads
    );
    let version_inspector_label = format!("VoxFlow v{}", env!("CARGO_PKG_VERSION"));
    let state_dir_for_wb = resolve_voxflow_state_dir();
    let mut workbench_cfg = voxflow_eval::load_workbench_config(Some(&state_dir_for_wb)).unwrap_or_default();
    let (_, default_chart_html) = resolve_default_pareto_chart_paths();
    let mut inspector_workbench = InspectorWorkbenchSync {
        downloading_bundle_mask: 0,
        eval_busy: false,
        feedback_busy: false,
        magpie_url: workbench_cfg.magpie.base_url.clone(),
        magpie_models: format_inspector_magpie_models_entry(
            &workbench_cfg.selected_magpie_asr_models,
            &workbench_cfg.selected_magpie_polish_models,
        ),
        hf_repo: workbench_cfg.hf_dataset_repo.clone().unwrap_or_default(),
        status_message: String::new(),
        default_chart_html_path: default_chart_html.display().to_string(),
    };

    let mut live_audio: Option<AudioCaptureEngine> = None;
    let mut last_audio_backend = "closed_idle".to_owned();
    let mut pcm_drain_buf = vec![0.0_f32; 2_048];
    let mut external_wav_fed_in_session = false;

    while !local_shutdown.load(Ordering::Acquire) && !SHUTDOWN_SIGNALED.load(Ordering::Acquire) {
        let msg_opt = rx.recv_timeout(Duration::from_millis(16)).ok();
        let mut queued = Vec::new();
        if let Some(first) = msg_opt {
            queued.push(first);
            while let Ok(more) = rx.try_recv() {
                queued.push(more);
            }
        }

        for msg in queued {
            let now_ms = epoch.elapsed().as_millis() as u64;
            match msg {
                DaemonLoopMsg::InspectorDownloadFinished { bundle, result } => {
                    inspector_workbench.downloading_bundle_mask &= !bundle.pareto_download_bit();
                    match result {
                        Ok(rep) => {
                            let mb = (rep.total_bytes as f64) / (1_024.0 * 1_024.0);
                            inspector_workbench.status_message = format!(
                                "Downloaded {} ({:.0} MB) -> {}",
                                rep.bundle, mb, rep.target_dir
                            );
                            let _ = polish_ctrl.has_qwen_model();
                        }
                        Err(err) => {
                            inspector_workbench.status_message =
                                format!("Download failed for {}: {err}", bundle.as_slug());
                        }
                    }
                }
                DaemonLoopMsg::InspectorEvalFinished {
                    utterance_id,
                    expected_transcript,
                    result,
                } => {
                    inspector_workbench.eval_busy = false;
                    match result {
                        Ok(rep) => {
                            let html_p = PathBuf::from(&rep.html_path);
                            let _ = debug_capture_store.update_eval_results(
                                utterance_id,
                                expected_transcript.as_deref(),
                                Some(&html_p),
                                rep.utterance_report.cells.clone(),
                            );
                            inspector_workbench.status_message = format!(
                                "Evaluated #{} across {} pipelines · Pareto HTML: {}",
                                utterance_id,
                                rep.utterance_report.cells.len(),
                                rep.html_path
                            );
                        }
                        Err(err) => {
                            inspector_workbench.status_message =
                                format!("Multi-model eval failed on #{utterance_id}: {err}");
                        }
                    }
                }
                DaemonLoopMsg::InspectorFeedbackFinished {
                    utterance_id,
                    expected_transcript,
                    tag_slugs,
                    result,
                } => {
                    inspector_workbench.feedback_busy = false;
                    match result {
                        Ok((saved, hf_opt)) => {
                            let hf_url = hf_opt.as_ref().map(|h| h.dataset_url.clone());
                            let _ = debug_capture_store.update_feedback_metadata(
                                utterance_id,
                                Some(&expected_transcript),
                                Some(tag_slugs),
                                Some(saved.case_dir.display().to_string()),
                                hf_url.clone(),
                            );
                            if let Some(url) = hf_url {
                                inspector_workbench.status_message = format!(
                                    "Uploaded case {} -> {} (local: {})",
                                    saved.case_id,
                                    url,
                                    saved.case_dir.display()
                                );
                            } else {
                                inspector_workbench.status_message = format!(
                                    "Saved eval case {} -> {}",
                                    saved.case_id,
                                    saved.case_dir.display()
                                );
                            }
                        }
                        Err(err) => {
                            inspector_workbench.status_message =
                                format!("Feedback save/upload failed on #{utterance_id}: {err}");
                        }
                    }
                }
                DaemonLoopMsg::ClientConnected { client_id, writer } => {
                    let mut guard = router.lock().expect("router mutex poisoned");
                    guard.clients.insert(client_id, writer);
                }
                DaemonLoopMsg::ClientDisconnected { client_id } => {
                    let mut was_active = false;
                    {
                        let mut guard = router.lock().expect("router mutex poisoned");
                        guard.clients.remove(&client_id);
                        if guard.active_ime_client == Some(client_id) {
                            guard.active_ime_client = None;
                            was_active = true;
                        }
                    }
                    if was_active && orchestrator.is_mic_active() {
                        if let Ok(mut tap) = capture_tap.lock() {
                            tap.disarm();
                        }
                        let _ = orchestrator.cancel(Millis::new(now_ms));
                    }
                }
                DaemonLoopMsg::ClientFrame {
                    client_id,
                    writer,
                    framing,
                    request,
                } => {
                    if let Ok(mut guard) = writer.lock() {
                        guard.1 = framing;
                    }
                    match request {
                        IpcRequest::Hello { .. } => {
                            send_direct_reply(
                                &writer,
                                &IpcEvent::Welcome {
                                    version: env!("CARGO_PKG_VERSION").to_owned(),
                                    socket_path: socket_path.display().to_string(),
                                    tier: format!("{:?}", profile.tier),
                                    backend: format!("{:?}", profile.backend),
                                },
                            );
                        }
                        IpcRequest::FocusIn { .. } => {
                            let mut guard = router.lock().expect("router mutex poisoned");
                            guard.active_ime_client = Some(client_id);
                        }
                        IpcRequest::FocusOut { .. } => {
                            let mut guard = router.lock().expect("router mutex poisoned");
                            if guard.active_ime_client == Some(client_id)
                                && !orchestrator.is_mic_active()
                            {
                                guard.active_ime_client = None;
                            }
                        }
                        IpcRequest::TriggerDown {
                            timestamp_ms,
                            context,
                        } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let (ctx_profile, surrounding): (AppContextProfile, SurroundingContext) =
                                context.into_domain_context();
                            {
                                let mut guard = router.lock().expect("router mutex poisoned");
                                guard.active_ime_client = Some(client_id);
                                guard.active_profile = ctx_profile.clone();
                                guard.active_is_secure = surrounding.is_secure_field;
                            }
                            if matches!(
                                orchestrator.state(),
                                VoxSessionState::Idle
                                    | VoxSessionState::CommittedWatch { .. }
                                    | VoxSessionState::Notice { .. }
                            ) {
                                let src = if bean_controller.is_ready_for_capture() {
                                    AudioCaptureSourceKind::AnkerBeanBle
                                } else {
                                    AudioCaptureSourceKind::LocalMicrophone
                                };
                                arm_capture_tap_for_new_session(
                                    &capture_tap,
                                    src,
                                    &surrounding,
                                    &ctx_profile,
                                );
                            }
                            external_wav_fed_in_session = false;
                            if let Err(err) =
                                orchestrator.trigger_down(at, ctx_profile, surrounding)
                            {
                                send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                );
                            }
                            if let Some(sid) = orchestrator.state().active_session_id() {
                                let mut guard = router.lock().expect("router mutex poisoned");
                                guard.active_session_id = sid.as_u64();
                            }
                            flush_completed_debug_capture(
                                &capture_tap,
                                &mut debug_capture_store,
                                &mut bean_controller,
                                orchestrator.state(),
                                pipeline_overrides.qwen_mode,
                                pipeline_overrides.qwen_backend,
                            );
                        }
                        IpcRequest::TriggerUp { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            if let Err(err) = orchestrator.trigger_up(at) {
                                send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                );
                            }
                            flush_completed_debug_capture(
                                &capture_tap,
                                &mut debug_capture_store,
                                &mut bean_controller,
                                orchestrator.state(),
                                pipeline_overrides.qwen_mode,
                                pipeline_overrides.qwen_backend,
                            );
                        }
                        IpcRequest::CliStart {
                            timestamp_ms,
                            context,
                        } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let resolved_ctx = if context.app_id.is_empty()
                                && context.window_title.is_empty()
                            {
                                probe_active_desktop_context()
                            } else {
                                context
                            };
                            let (ctx_profile, surrounding) = resolved_ctx.into_domain_context();
                            {
                                let mut guard = router.lock().expect("router mutex poisoned");
                                guard.active_profile = ctx_profile.clone();
                                guard.active_is_secure = surrounding.is_secure_field;
                            }
                            external_wav_fed_in_session = false;
                            let res = match orchestrator.state() {
                                VoxSessionState::Idle
                                | VoxSessionState::CommittedWatch { .. }
                                | VoxSessionState::Notice { .. } => {
                                    let src = if bean_controller.is_ready_for_capture() {
                                        AudioCaptureSourceKind::AnkerBeanBle
                                    } else {
                                        AudioCaptureSourceKind::LocalMicrophone
                                    };
                                    arm_capture_tap_for_new_session(
                                        &capture_tap,
                                        src,
                                        &surrounding,
                                        &ctx_profile,
                                    );
                                    orchestrator.trigger_down(at, ctx_profile, surrounding)
                                }
                                _ => Ok(Vec::new()),
                            };
                            if let Some(sid) = orchestrator.state().active_session_id() {
                                let mut guard = router.lock().expect("router mutex poisoned");
                                guard.active_session_id = sid.as_u64();
                            }
                            match res {
                                Ok(_) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Ack {
                                        op: "cli_start".to_owned(),
                                    },
                                ),
                                Err(err) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                ),
                            }
                        }
                        IpcRequest::CliStop { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let res = match orchestrator.state() {
                                VoxSessionState::Capturing {
                                    mode, started_at, ..
                                } => match mode {
                                    TriggerMode::PushToTalk => {
                                        let seal_at = Millis::new(
                                            at.as_u64().max(started_at.as_u64().saturating_add(250)),
                                        );
                                        orchestrator.trigger_up(seal_at)
                                    }
                                    TriggerMode::ToggleToTalk | TriggerMode::HandsFreeLocked => {
                                        orchestrator.enter_pressed(at)
                                    }
                                },
                                _ => Ok(Vec::new()),
                            };
                            match res {
                                Ok(_) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Ack {
                                        op: "cli_stop".to_owned(),
                                    },
                                ),
                                Err(err) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                ),
                            }
                            flush_completed_debug_capture(
                                &capture_tap,
                                &mut debug_capture_store,
                                &mut bean_controller,
                                orchestrator.state(),
                                pipeline_overrides.qwen_mode,
                                pipeline_overrides.qwen_backend,
                            );
                        }
                        IpcRequest::CliToggle {
                            timestamp_ms,
                            context,
                        } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let res = match orchestrator.state() {
                                VoxSessionState::Idle
                                | VoxSessionState::CommittedWatch { .. }
                                | VoxSessionState::Notice { .. } => {
                                    let resolved_ctx = if context.app_id.is_empty()
                                        && context.window_title.is_empty()
                                    {
                                        probe_active_desktop_context()
                                    } else {
                                        context
                                    };
                                    let (ctx_profile, surrounding) =
                                        resolved_ctx.into_domain_context();
                                    {
                                        let mut guard =
                                            router.lock().expect("router mutex poisoned");
                                        guard.active_profile = ctx_profile.clone();
                                        guard.active_is_secure = surrounding.is_secure_field;
                                    }
                                    let src = if bean_controller.is_ready_for_capture() {
                                        AudioCaptureSourceKind::AnkerBeanBle
                                    } else {
                                        AudioCaptureSourceKind::LocalMicrophone
                                    };
                                    arm_capture_tap_for_new_session(
                                        &capture_tap,
                                        src,
                                        &surrounding,
                                        &ctx_profile,
                                    );
                                    external_wav_fed_in_session = false;
                                    orchestrator
                                        .trigger_down(at, ctx_profile, surrounding)
                                        .and_then(|_| orchestrator.trigger_up(at))
                                }
                                VoxSessionState::Capturing {
                                    mode, started_at, ..
                                } => match mode {
                                    TriggerMode::PushToTalk => {
                                        let seal_at = Millis::new(
                                            at.as_u64().max(started_at.as_u64().saturating_add(250)),
                                        );
                                        orchestrator.trigger_up(seal_at)
                                    }
                                    TriggerMode::ToggleToTalk | TriggerMode::HandsFreeLocked => {
                                        orchestrator.enter_pressed(at)
                                    }
                                },
                                VoxSessionState::Polishing { .. }
                                | VoxSessionState::Injecting { .. } => {
                                    if let Ok(mut tap) = capture_tap.lock() {
                                        tap.disarm();
                                    }
                                    orchestrator.cancel(at)
                                }
                            };
                            if let Some(sid) = orchestrator.state().active_session_id() {
                                let mut guard = router.lock().expect("router mutex poisoned");
                                guard.active_session_id = sid.as_u64();
                            }
                            flush_completed_debug_capture(
                                &capture_tap,
                                &mut debug_capture_store,
                                &mut bean_controller,
                                orchestrator.state(),
                                pipeline_overrides.qwen_mode,
                                pipeline_overrides.qwen_backend,
                            );
                            match res {
                                Ok(_) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Ack {
                                        op: "cli_toggle".to_owned(),
                                    },
                                ),
                                Err(err) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                ),
                            }
                        }
                        IpcRequest::DoubleTap { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let _ = orchestrator.trigger_double_tap(at);
                        }
                        IpcRequest::Enter { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let _ = orchestrator.enter_pressed(at);
                            flush_completed_debug_capture(
                                &capture_tap,
                                &mut debug_capture_store,
                                &mut bean_controller,
                                orchestrator.state(),
                                pipeline_overrides.qwen_mode,
                                pipeline_overrides.qwen_backend,
                            );
                        }
                        IpcRequest::Cancel { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            if let Ok(mut tap) = capture_tap.lock() {
                                tap.disarm();
                            }
                            let _ = orchestrator.cancel(at);
                            send_direct_reply(
                                &writer,
                                &IpcEvent::Ack {
                                    op: "cancel".to_owned(),
                                },
                            );
                        }
                        IpcRequest::Undo { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let _ = orchestrator.undo(at);
                        }
                        IpcRequest::ObserveEdit {
                            timestamp_ms,
                            surrounding_text,
                        } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let _ = orchestrator.observe_surrounding_edit(at, surrounding_text);
                            persist_observations_to_lexicon(
                                &mut orchestrator,
                                &mut lexicon,
                                &lexicon_path,
                            );
                        }
                        IpcRequest::FeedWav { wav_path } => {
                            match read_wav_16khz_mono(Path::new(&wav_path)) {
                                Ok(mut samples) => {
                                    external_wav_fed_in_session = true;
                                    let mut chain =
                                        VoxtConditioningChain::new(SampleRateHz::PCM_16KHZ);
                                    let mut analyzer =
                                        WaveformBarAnalyzer::new(SampleRateHz::PCM_16KHZ);
                                    let mut sim_ms = now_ms;
                                    for chunk in samples.chunks_mut(512) {
                                        let _ = chain.process_in_place(chunk);
                                        let bars = analyzer.analyze_and_step(chunk, 0.032);
                                        orchestrator.set_custom_meter_bars(Some(bars));
                                        sim_ms = sim_ms.saturating_add(32);
                                        let _ = orchestrator.push_audio(
                                            chunk,
                                            SampleRateHz::PCM_16KHZ,
                                            Millis::new(sim_ms),
                                        );
                                    }
                                    send_direct_reply(
                                        &writer,
                                        &IpcEvent::Ack {
                                            op: "feed_wav".to_owned(),
                                        },
                                    );
                                }
                                Err(err) => {
                                    send_direct_reply(
                                        &writer,
                                        &IpcEvent::Error {
                                            message: err.to_string(),
                                        },
                                    );
                                }
                            }
                        }
                        IpcRequest::BeanPair { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            bean_controller.pair_one_click(at);
                            bluez_adapter.flush_controller_cmds(&mut bean_controller);
                            let snap = bean_controller.status_snapshot();
                            send_direct_reply(
                                &writer,
                                &IpcEvent::BeanStatusReport {
                                    bean: BeanStatusSummary::from_drive_outcome(&snap),
                                },
                            );
                        }
                        IpcRequest::BeanUnpair { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            match bean_controller.unpair(at) {
                                Ok(()) => {
                                    bluez_adapter.flush_controller_cmds(&mut bean_controller);
                                    let snap = bean_controller.status_snapshot();
                                    send_direct_reply(
                                        &writer,
                                        &IpcEvent::BeanStatusReport {
                                            bean: BeanStatusSummary::from_drive_outcome(&snap),
                                        },
                                    );
                                }
                                Err(err) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                ),
                            }
                        }
                        IpcRequest::BeanSetHotMic {
                            enabled,
                            timestamp_ms,
                        } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            match bean_controller.set_hot_mic_standby(enabled, at) {
                                Ok(()) => {
                                    bluez_adapter.flush_controller_cmds(&mut bean_controller);
                                    let snap = bean_controller.status_snapshot();
                                    send_direct_reply(
                                        &writer,
                                        &IpcEvent::BeanStatusReport {
                                            bean: BeanStatusSummary::from_drive_outcome(&snap),
                                        },
                                    );
                                }
                                Err(err) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                ),
                            }
                        }
                        IpcRequest::BeanStatus => {
                            let snap = bean_controller.status_snapshot();
                            send_direct_reply(
                                &writer,
                                &IpcEvent::BeanStatusReport {
                                    bean: BeanStatusSummary::from_drive_outcome(&snap),
                                },
                            );
                        }
                        IpcRequest::DebugStatus => {
                            flush_completed_debug_capture(
                                &capture_tap,
                                &mut debug_capture_store,
                                &mut bean_controller,
                                orchestrator.state(),
                                pipeline_overrides.qwen_mode,
                                pipeline_overrides.qwen_backend,
                            );
                            let snap = bean_controller.status_snapshot();
                            let hud_snap = orchestrator.hud_snapshot(Millis::new(now_ms));
                            let is_sec = router
                                .lock()
                                .map(|g| g.active_is_secure)
                                .unwrap_or(false)
                                || hud_snap.secure_lock;
                            send_direct_reply(
                                &writer,
                                &IpcEvent::DebugStatusReport {
                                    status: DebugStatusSummary {
                                        version: env!("CARGO_PKG_VERSION").to_owned(),
                                        socket_path: socket_path.display().to_string(),
                                        daemon_running: true,
                                        overrides_path: overrides_path.display().to_string(),
                                        capture_dir: capture_dir.display().to_string(),
                                        overrides: pipeline_overrides,
                                        qwen_model_installed: polish_ctrl.has_qwen_model(),
                                        installed_asr_models: detect_installed_linux_asr_models(
                                            &model_bundles.models_root,
                                        ),
                                        installed_qwen_backends:
                                            detect_installed_linux_qwen_backends(
                                                &model_bundles.models_root,
                                            ),
                                        session_state: format_session_state_label(
                                            orchestrator.state(),
                                        ),
                                        live_rms_dbfs: hud_snap.rms_db.as_f32(),
                                        secure_field_active: is_sec,
                                        audio_backend: last_audio_backend.clone(),
                                        hud_backend: hud_backend.as_str().to_owned(),
                                        capabilities: capabilities.clone(),
                                        profile: profile.clone(),
                                        bean: BeanStatusSummary::from_drive_outcome(&snap),
                                        bean_debug_stats: bean_controller.debug_stats(),
                                        recent_captures: debug_capture_store.records().to_vec(),
                                    },
                                },
                            );
                        }
                        IpcRequest::DebugSetAsrModel { asr_model } => {
                            let switch_res = (|| -> VoxResult<()> {
                                let valid = validate_linux_asr_model(asr_model)?;
                                if orchestrator.is_mic_active() {
                                    if let Ok(mut tap) = capture_tap.lock() {
                                        tap.disarm();
                                    }
                                    let _ = orchestrator.cancel(Millis::new(now_ms));
                                }
                                let applied = speech_ctrl
                                    .lock()
                                    .expect("speech ctrl mutex poisoned")
                                    .set_asr_model(valid)?;
                                pipeline_overrides.asr_model = applied;
                                save_pipeline_overrides_atomic(
                                    &overrides_path,
                                    &pipeline_overrides,
                                )?;
                                Ok(())
                            })();
                            match switch_res {
                                Ok(()) => {
                                    let snap = bean_controller.status_snapshot();
                                    let hud_snap = orchestrator.hud_snapshot(Millis::new(now_ms));
                                    let is_sec = router
                                        .lock()
                                        .map(|g| g.active_is_secure)
                                        .unwrap_or(false)
                                        || hud_snap.secure_lock;
                                    send_direct_reply(
                                        &writer,
                                        &IpcEvent::DebugStatusReport {
                                            status: DebugStatusSummary {
                                                version: env!("CARGO_PKG_VERSION").to_owned(),
                                                socket_path: socket_path.display().to_string(),
                                                daemon_running: true,
                                                overrides_path: overrides_path
                                                    .display()
                                                    .to_string(),
                                                capture_dir: capture_dir.display().to_string(),
                                                overrides: pipeline_overrides,
                                                qwen_model_installed: polish_ctrl.has_qwen_model(),
                                                installed_asr_models:
                                                    detect_installed_linux_asr_models(
                                                        &model_bundles.models_root,
                                                    ),
                                                installed_qwen_backends:
                                                    detect_installed_linux_qwen_backends(
                                                        &model_bundles.models_root,
                                                    ),
                                                session_state: format_session_state_label(
                                                    orchestrator.state(),
                                                ),
                                                live_rms_dbfs: hud_snap.rms_db.as_f32(),
                                                secure_field_active: is_sec,
                                                audio_backend: last_audio_backend.clone(),
                                                hud_backend: hud_backend.as_str().to_owned(),
                                                capabilities: capabilities.clone(),
                                                profile: profile.clone(),
                                                bean: BeanStatusSummary::from_drive_outcome(&snap),
                                                bean_debug_stats: bean_controller.debug_stats(),
                                                recent_captures: debug_capture_store
                                                    .records()
                                                    .to_vec(),
                                            },
                                        },
                                    );
                                }
                                Err(err) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                ),
                            }
                        }
                        IpcRequest::DebugSetQwenMode { qwen_mode } => {
                            polish_ctrl.set_mode(qwen_mode);
                            pipeline_overrides.qwen_mode = qwen_mode;
                            if let Err(err) = save_pipeline_overrides_atomic(
                                &overrides_path,
                                &pipeline_overrides,
                            ) {
                                send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                );
                            } else {
                                let snap = bean_controller.status_snapshot();
                                let hud_snap = orchestrator.hud_snapshot(Millis::new(now_ms));
                                let is_sec = router
                                    .lock()
                                    .map(|g| g.active_is_secure)
                                    .unwrap_or(false)
                                    || hud_snap.secure_lock;
                                send_direct_reply(
                                    &writer,
                                    &IpcEvent::DebugStatusReport {
                                        status: DebugStatusSummary {
                                            version: env!("CARGO_PKG_VERSION").to_owned(),
                                            socket_path: socket_path.display().to_string(),
                                            daemon_running: true,
                                            overrides_path: overrides_path.display().to_string(),
                                            capture_dir: capture_dir.display().to_string(),
                                            overrides: pipeline_overrides,
                                            qwen_model_installed: polish_ctrl.has_qwen_model(),
                                            installed_asr_models: detect_installed_linux_asr_models(
                                                &model_bundles.models_root,
                                            ),
                                            installed_qwen_backends:
                                                detect_installed_linux_qwen_backends(
                                                    &model_bundles.models_root,
                                                ),
                                            session_state: format_session_state_label(
                                                orchestrator.state(),
                                            ),
                                            live_rms_dbfs: hud_snap.rms_db.as_f32(),
                                            secure_field_active: is_sec,
                                            audio_backend: last_audio_backend.clone(),
                                            hud_backend: hud_backend.as_str().to_owned(),
                                            capabilities: capabilities.clone(),
                                            profile: profile.clone(),
                                            bean: BeanStatusSummary::from_drive_outcome(&snap),
                                            bean_debug_stats: bean_controller.debug_stats(),
                                            recent_captures: debug_capture_store.records().to_vec(),
                                        },
                                    },
                                );
                            }
                        }
                        IpcRequest::DebugSetQwenBackend { qwen_backend } => {
                            let switch_res = (|| -> VoxResult<()> {
                                let applied = polish_ctrl.set_qwen_backend(qwen_backend)?;
                                pipeline_overrides.qwen_backend = applied;
                                save_pipeline_overrides_atomic(
                                    &overrides_path,
                                    &pipeline_overrides,
                                )?;
                                Ok(())
                            })();
                            match switch_res {
                                Ok(()) => {
                                    let snap = bean_controller.status_snapshot();
                                    let hud_snap = orchestrator.hud_snapshot(Millis::new(now_ms));
                                    let is_sec = router
                                        .lock()
                                        .map(|g| g.active_is_secure)
                                        .unwrap_or(false)
                                        || hud_snap.secure_lock;
                                    send_direct_reply(
                                        &writer,
                                        &IpcEvent::DebugStatusReport {
                                            status: DebugStatusSummary {
                                                version: env!("CARGO_PKG_VERSION").to_owned(),
                                                socket_path: socket_path.display().to_string(),
                                                daemon_running: true,
                                                overrides_path: overrides_path
                                                    .display()
                                                    .to_string(),
                                                capture_dir: capture_dir.display().to_string(),
                                                overrides: pipeline_overrides,
                                                qwen_model_installed: polish_ctrl.has_qwen_model(),
                                                installed_asr_models:
                                                    detect_installed_linux_asr_models(
                                                        &model_bundles.models_root,
                                                    ),
                                                installed_qwen_backends:
                                                    detect_installed_linux_qwen_backends(
                                                        &model_bundles.models_root,
                                                    ),
                                                session_state: format_session_state_label(
                                                    orchestrator.state(),
                                                ),
                                                live_rms_dbfs: hud_snap.rms_db.as_f32(),
                                                secure_field_active: is_sec,
                                                audio_backend: last_audio_backend.clone(),
                                                hud_backend: hud_backend.as_str().to_owned(),
                                                capabilities: capabilities.clone(),
                                                profile: profile.clone(),
                                                bean: BeanStatusSummary::from_drive_outcome(&snap),
                                                bean_debug_stats: bean_controller.debug_stats(),
                                                recent_captures: debug_capture_store
                                                    .records()
                                                    .to_vec(),
                                            },
                                        },
                                    );
                                }
                                Err(err) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                ),
                            }
                        }
                        IpcRequest::DebugClearCaptures => {
                            match debug_capture_store.clear_all() {
                                Ok(()) => {
                                    let snap = bean_controller.status_snapshot();
                                    let hud_snap = orchestrator.hud_snapshot(Millis::new(now_ms));
                                    let is_sec = router
                                        .lock()
                                        .map(|g| g.active_is_secure)
                                        .unwrap_or(false)
                                        || hud_snap.secure_lock;
                                    send_direct_reply(
                                        &writer,
                                        &IpcEvent::DebugStatusReport {
                                            status: DebugStatusSummary {
                                                version: env!("CARGO_PKG_VERSION").to_owned(),
                                                socket_path: socket_path.display().to_string(),
                                                daemon_running: true,
                                                overrides_path: overrides_path
                                                    .display()
                                                    .to_string(),
                                                capture_dir: capture_dir.display().to_string(),
                                                overrides: pipeline_overrides,
                                                qwen_model_installed: polish_ctrl.has_qwen_model(),
                                                installed_asr_models:
                                                    detect_installed_linux_asr_models(
                                                        &model_bundles.models_root,
                                                    ),
                                                installed_qwen_backends:
                                                    detect_installed_linux_qwen_backends(
                                                        &model_bundles.models_root,
                                                    ),
                                                session_state: format_session_state_label(
                                                    orchestrator.state(),
                                                ),
                                                live_rms_dbfs: hud_snap.rms_db.as_f32(),
                                                secure_field_active: is_sec,
                                                audio_backend: last_audio_backend.clone(),
                                                hud_backend: hud_backend.as_str().to_owned(),
                                                capabilities: capabilities.clone(),
                                                profile: profile.clone(),
                                                bean: BeanStatusSummary::from_drive_outcome(&snap),
                                                bean_debug_stats: bean_controller.debug_stats(),
                                                recent_captures: debug_capture_store
                                                    .records()
                                                    .to_vec(),
                                            },
                                        },
                                    );
                                }
                                Err(err) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                ),
                            }
                        }
                        IpcRequest::DebugReloadCaptures => {
                            debug_capture_store.reload_from_disk();
                            let snap = bean_controller.status_snapshot();
                            let hud_snap = orchestrator.hud_snapshot(Millis::new(now_ms));
                            let is_sec = router
                                .lock()
                                .map(|g| g.active_is_secure)
                                .unwrap_or(false)
                                || hud_snap.secure_lock;
                            send_direct_reply(
                                &writer,
                                &IpcEvent::DebugStatusReport {
                                    status: DebugStatusSummary {
                                        version: env!("CARGO_PKG_VERSION").to_owned(),
                                        socket_path: socket_path.display().to_string(),
                                        daemon_running: true,
                                        overrides_path: overrides_path.display().to_string(),
                                        capture_dir: capture_dir.display().to_string(),
                                        overrides: pipeline_overrides,
                                        qwen_model_installed: polish_ctrl.has_qwen_model(),
                                        installed_asr_models: detect_installed_linux_asr_models(
                                            &model_bundles.models_root,
                                        ),
                                        installed_qwen_backends:
                                            detect_installed_linux_qwen_backends(
                                                &model_bundles.models_root,
                                            ),
                                        session_state: format_session_state_label(
                                            orchestrator.state(),
                                        ),
                                        live_rms_dbfs: hud_snap.rms_db.as_f32(),
                                        secure_field_active: is_sec,
                                        audio_backend: last_audio_backend.clone(),
                                        hud_backend: hud_backend.as_str().to_owned(),
                                        capabilities: capabilities.clone(),
                                        profile: profile.clone(),
                                        bean: BeanStatusSummary::from_drive_outcome(&snap),
                                        bean_debug_stats: bean_controller.debug_stats(),
                                        recent_captures: debug_capture_store.records().to_vec(),
                                    },
                                },
                            );
                        }
                        IpcRequest::DebugOpenInspector => {
                            if let Some(ref hud) = hud_handle {
                                let bean_summary = BeanStatusSummary::from_drive_outcome(
                                    &bean_controller.status_snapshot(),
                                );
                                let hud_snap = orchestrator.hud_snapshot(Millis::new(now_ms));
                                let is_sec = router
                                    .lock()
                                    .map(|g| g.active_is_secure)
                                    .unwrap_or(false)
                                    || hud_snap.secure_lock;
                                hud.sync_debug_inspector(
                                    &version_inspector_label,
                                    &hardware_inspector_label,
                                    &format_session_state_label(orchestrator.state()),
                                    &last_audio_backend,
                                    hud_snap.rms_db.as_f32(),
                                    is_sec,
                                    &pipeline_overrides,
                                    polish_ctrl.has_qwen_model(),
                                    installed_linux_asr_bitmask(&model_bundles.models_root),
                                    installed_linux_qwen_bitmask(&model_bundles.models_root),
                                    &bean_summary,
                                    &inspector_workbench,
                                    debug_capture_store.records(),
                                    true,
                                );
                                last_debug_store_rev = debug_capture_store.revision();
                                hud.open_debug_inspector();
                            }
                            send_direct_reply(
                                &writer,
                                &IpcEvent::Ack {
                                    op: "debug_open_inspector".to_owned(),
                                },
                            );
                        }
                        IpcRequest::Status => {
                            let snap = bean_controller.status_snapshot();
                            send_direct_reply(
                                &writer,
                                &IpcEvent::StatusReport {
                                    capabilities: capabilities.clone(),
                                    profile: profile.clone(),
                                    lexicon_path: lexicon_path.display().to_string(),
                                    lexicon_entries: lexicon.entries().len(),
                                    audio_backend: last_audio_backend.clone(),
                                    hud_backend: hud_backend.as_str().to_owned(),
                                    bean: BeanStatusSummary::from_drive_outcome(&snap),
                                },
                            );
                        }
                        IpcRequest::Ping => {
                            send_direct_reply(&writer, &IpcEvent::Pong);
                        }
                        IpcRequest::Shutdown => {
                            send_direct_reply(
                                &writer,
                                &IpcEvent::Ack {
                                    op: "shutdown".to_owned(),
                                },
                            );
                            local_shutdown.store(true, Ordering::Release);
                        }
                    }
                }
            }
        }

        let now = Millis::new(epoch.elapsed().as_millis() as u64);

        if let Some(ref hud) = hud_handle {
            hud.pump_events();
            while let Some(tray_action) = hud.poll_tray_action() {
                match tray_action {
                    LinuxTrayAction::PairBean => {
                        bean_controller.pair_one_click(now);
                        bluez_adapter.flush_controller_cmds(&mut bean_controller);
                    }
                    LinuxTrayAction::ToggleBeanHotMic => {
                        let next_hot = !bean_controller.status_snapshot().hot_mic_standby;
                        let _ = bean_controller.set_hot_mic_standby(next_hot, now);
                        bluez_adapter.flush_controller_cmds(&mut bean_controller);
                    }
                    LinuxTrayAction::UnpairBean => {
                        let _ = bean_controller.unpair(now);
                        bluez_adapter.flush_controller_cmds(&mut bean_controller);
                    }
                    LinuxTrayAction::ToggleDictation => match orchestrator.state() {
                        VoxSessionState::Idle
                        | VoxSessionState::CommittedWatch { .. }
                        | VoxSessionState::Notice { .. } => {
                            let (ctx_profile, surrounding) =
                                probe_active_desktop_context().into_domain_context();
                            {
                                let mut guard = router.lock().expect("router mutex poisoned");
                                guard.active_profile = ctx_profile.clone();
                                guard.active_is_secure = surrounding.is_secure_field;
                            }
                            let src = if bean_controller.is_ready_for_capture() {
                                AudioCaptureSourceKind::AnkerBeanBle
                            } else {
                                AudioCaptureSourceKind::LocalMicrophone
                            };
                            arm_capture_tap_for_new_session(
                                &capture_tap,
                                src,
                                &surrounding,
                                &ctx_profile,
                            );
                            external_wav_fed_in_session = false;
                            let _ = orchestrator
                                .trigger_down(now, ctx_profile, surrounding)
                                .and_then(|_| orchestrator.trigger_up(now))
                                .and_then(|_| orchestrator.trigger_double_tap(now));
                            if let Some(sid) = orchestrator.state().active_session_id() {
                                let mut guard = router.lock().expect("router mutex poisoned");
                                guard.active_session_id = sid.as_u64();
                            }
                        }
                        VoxSessionState::Capturing {
                            mode, started_at, ..
                        } => match mode {
                            TriggerMode::PushToTalk => {
                                let seal_at = Millis::new(
                                    now.as_u64().max(started_at.as_u64().saturating_add(250)),
                                );
                                let _ = orchestrator.trigger_up(seal_at);
                            }
                            TriggerMode::ToggleToTalk | TriggerMode::HandsFreeLocked => {
                                let _ = orchestrator.enter_pressed(now);
                            }
                        },
                        VoxSessionState::Polishing { .. } | VoxSessionState::Injecting { .. } => {
                            if let Ok(mut tap) = capture_tap.lock() {
                                tap.disarm();
                            }
                            let _ = orchestrator.cancel(now);
                        }
                    },
                    LinuxTrayAction::OpenDebugInspector => {
                        let bean_summary = BeanStatusSummary::from_drive_outcome(
                            &bean_controller.status_snapshot(),
                        );
                        let hud_snap = orchestrator.hud_snapshot(now);
                        let is_sec = router
                            .lock()
                            .map(|g| g.active_is_secure)
                            .unwrap_or(false)
                            || hud_snap.secure_lock;
                        hud.sync_debug_inspector(
                            &version_inspector_label,
                            &hardware_inspector_label,
                            &format_session_state_label(orchestrator.state()),
                            &last_audio_backend,
                            hud_snap.rms_db.as_f32(),
                            is_sec,
                            &pipeline_overrides,
                            polish_ctrl.has_qwen_model(),
                            installed_linux_asr_bitmask(&model_bundles.models_root),
                            installed_linux_qwen_bitmask(&model_bundles.models_root),
                            &bean_summary,
                            &inspector_workbench,
                            debug_capture_store.records(),
                            true,
                        );
                        last_debug_store_rev = debug_capture_store.revision();
                        hud.open_debug_inspector();
                    }
                    LinuxTrayAction::CycleQwenMode => {
                        let next_mode = cycle_qwen_polish_mode(pipeline_overrides.qwen_mode);
                        polish_ctrl.set_mode(next_mode);
                        pipeline_overrides.qwen_mode = next_mode;
                        let _ =
                            save_pipeline_overrides_atomic(&overrides_path, &pipeline_overrides);
                    }
                    LinuxTrayAction::SetAsrModel(sel) => {
                        if let Ok(valid) = validate_linux_asr_model(sel) {
                            if orchestrator.is_mic_active() {
                                if let Ok(mut tap) = capture_tap.lock() {
                                    tap.disarm();
                                }
                                let _ = orchestrator.cancel(now);
                            }
                            if let Ok(applied) = speech_ctrl
                                .lock()
                                .expect("speech ctrl mutex poisoned")
                                .set_asr_model(valid)
                            {
                                pipeline_overrides.asr_model = applied;
                                let _ = save_pipeline_overrides_atomic(
                                    &overrides_path,
                                    &pipeline_overrides,
                                );
                            }
                        }
                    }
                    LinuxTrayAction::SetQwenMode(mode) => {
                        polish_ctrl.set_mode(mode);
                        pipeline_overrides.qwen_mode = mode;
                        let _ =
                            save_pipeline_overrides_atomic(&overrides_path, &pipeline_overrides);
                    }
                    LinuxTrayAction::SetQwenBackend(sel) => {
                        if let Ok(applied) = polish_ctrl.set_qwen_backend(sel) {
                            pipeline_overrides.qwen_backend = applied;
                            let _ = save_pipeline_overrides_atomic(
                                &overrides_path,
                                &pipeline_overrides,
                            );
                        }
                    }
                    LinuxTrayAction::DownloadModel(bundle) => {
                        let bit = bundle.pareto_download_bit();
                        if bit == 0 || (inspector_workbench.downloading_bundle_mask & bit) == 0 {
                            inspector_workbench.downloading_bundle_mask |= bit;
                            inspector_workbench.status_message =
                                format!("Downloading {} in background…", bundle.as_slug());
                            let worker_tx = tx.clone();
                            let target_models_root = model_bundles.models_root.clone();
                            thread::spawn(move || {
                                let explicit =
                                    target_models_root.is_dir().then_some(target_models_root.as_path());
                                let res = download_optional_model_bundle(bundle, explicit, true);
                                let _ = worker_tx.send(DaemonLoopMsg::InspectorDownloadFinished {
                                    bundle,
                                    result: res,
                                });
                            });
                        }
                    }
                    LinuxTrayAction::ClearDebugHistory => {
                        let _ = debug_capture_store.clear_all();
                        inspector_workbench.status_message.clear();
                    }
                }
            }

            while let Some(insp_cmd) = hud.poll_inspector_command() {
                match insp_cmd {
                    LinuxInspectorCommand::RunMultiModelEval {
                        utterance_id,
                        expected_transcript,
                        magpie_url,
                        magpie_models,
                    } => {
                        if inspector_workbench.eval_busy {
                            continue;
                        }
                        let Some(rec) = debug_capture_store.find_record(utterance_id).cloned() else {
                            inspector_workbench.status_message =
                                format!("Utterance #{utterance_id} is no longer in capture ring.");
                            continue;
                        };
                        let (mag_asrs, mag_polishes) =
                            parse_inspector_magpie_models_entry(&magpie_models);
                        if !magpie_url.trim().is_empty() {
                            workbench_cfg.magpie.base_url = magpie_url.trim().to_owned();
                            inspector_workbench.magpie_url = workbench_cfg.magpie.base_url.clone();
                        }
                        workbench_cfg.selected_magpie_asr_models = mag_asrs.clone();
                        workbench_cfg.selected_magpie_polish_models = mag_polishes.clone();
                        inspector_workbench.magpie_models = magpie_models;
                        let _ = voxflow_eval::save_workbench_config(
                            Some(&state_dir_for_wb),
                            &workbench_cfg,
                        );

                        let mut asr_specs = vec!["installed".to_owned()];
                        for m_asr in mag_asrs {
                            if m_asr.starts_with("magpie") {
                                asr_specs.push(m_asr);
                            } else {
                                asr_specs.push(format!("magpie:{m_asr}"));
                            }
                        }
                        let mut polish_specs = vec!["installed".to_owned()];
                        for m_pol in mag_polishes {
                            polish_specs.push(format!("magpie:{m_pol}"));
                        }

                        let expected_opt = (!expected_transcript.trim().is_empty())
                            .then(|| expected_transcript.trim().to_owned());
                        let opts = LinuxEvalWavOptions {
                            wav_path: PathBuf::from(&rec.wav_path),
                            app_id: Some(rec.app_id),
                            raw_unconditioned: false,
                            expected_transcript: expected_opt.clone(),
                            asr_specs,
                            polish_specs,
                            magpie_url: Some(workbench_cfg.magpie.base_url.clone()),
                            magpie_key: Some(workbench_cfg.magpie.api_key.clone()),
                            svg_out: None,
                            html_out: None,
                            models_dir: Some(model_bundles.models_root.clone()),
                            utterance_id_hint: Some(utterance_id),
                            skip_capture_store_persist: true,
                        };
                        inspector_workbench.eval_busy = true;
                        inspector_workbench.status_message = format!(
                            "Evaluating utterance #{utterance_id} across installed Pareto & Magpie models…"
                        );
                        let worker_tx = tx.clone();
                        thread::spawn(move || {
                            let res = run_linux_eval_wav(&opts);
                            let _ = worker_tx.send(DaemonLoopMsg::InspectorEvalFinished {
                                utterance_id,
                                expected_transcript: expected_opt,
                                result: res,
                            });
                        });
                    }
                    LinuxInspectorCommand::SaveFeedbackCase {
                        utterance_id,
                        expected_transcript,
                        error_tags,
                        include_app_context,
                        upload_hf,
                        hf_repo,
                    } => {
                        if inspector_workbench.feedback_busy {
                            continue;
                        }
                        let Some(rec) = debug_capture_store.find_record(utterance_id).cloned() else {
                            inspector_workbench.status_message =
                                format!("Utterance #{utterance_id} is no longer in capture ring.");
                            continue;
                        };
                        let parsed_tags = match parse_feedback_error_tags_csv(&error_tags) {
                            Ok(t) => t,
                            Err(err) => {
                                inspector_workbench.status_message = err.to_string();
                                continue;
                            }
                        };
                        if !hf_repo.trim().is_empty() {
                            workbench_cfg.hf_dataset_repo = Some(hf_repo.trim().to_owned());
                            inspector_workbench.hf_repo = hf_repo.trim().to_owned();
                            let _ = voxflow_eval::save_workbench_config(
                                Some(&state_dir_for_wb),
                                &workbench_cfg,
                            );
                        }
                        let resolved_expected = if !expected_transcript.trim().is_empty() {
                            expected_transcript.trim().to_owned()
                        } else if !rec.expected_transcript.trim().is_empty() {
                            rec.expected_transcript.trim().to_owned()
                        } else {
                            rec.polished_transcript.clone()
                        };
                        let tag_slugs: Vec<String> = parsed_tags
                            .iter()
                            .map(|&t| feedback_error_tag_slug(t).to_owned())
                            .collect();
                        let hotwords: Vec<String> =
                            lexicon.entries().iter().map(|e| e.canonical.clone()).collect();
                        let slm_model_id = (!matches!(
                            rec.qwen_mode,
                            QwenPolishMode::OffDeterministicOnly | QwenPolishMode::BypassRaw
                        ))
                        .then(|| rec.qwen_backend.as_slug().to_owned());
                        let save_req = voxflow_eval::SaveEvalCaseRequest {
                            eval_set_dir: Some(resolve_linux_eval_set_dir()),
                            case_id: Some(format!(
                                "linux-utt-{}-{}",
                                rec.utterance_id, rec.captured_unix_ms
                            )),
                            is_secure_field: false,
                            include_app_context,
                            dsp_pcm_16k: Vec::new(),
                            dsp_audio_path: Some(PathBuf::from(&rec.wav_path)),
                            raw_mic_pcm_16k: None,
                            raw_mic_audio_path: rec.raw_bean_wav_path.as_ref().map(PathBuf::from),
                            raw_transcript: rec.raw_transcript,
                            polished_output: rec.polished_transcript,
                            expected_exact: resolved_expected.clone(),
                            error_tags: parsed_tags,
                            notes: String::new(),
                            lang: String::new(),
                            context_profile: rec.context_profile,
                            app_name: rec.app_id.clone(),
                            app_id: rec.app_id,
                            window_title: String::new(),
                            cursor_before: String::new(),
                            cursor_after: String::new(),
                            selected_text: None,
                            screen_context: None,
                            hotwords,
                            asr_model_id: rec.asr_model.as_slug().to_owned(),
                            slm_model_id,
                            asr_latency_ms: Some(rec.asr_latency_ms as f64),
                            polish_latency_ms: Some(rec.polish_latency_ms as f64),
                        };
                        let repo_for_worker = if !hf_repo.trim().is_empty() {
                            Some(hf_repo.trim().to_owned())
                        } else {
                            workbench_cfg.hf_dataset_repo.clone()
                        };
                        inspector_workbench.feedback_busy = true;
                        inspector_workbench.status_message = if upload_hf {
                            format!("Saving & uploading utterance #{utterance_id} via hf CLI…")
                        } else {
                            format!("Saving utterance #{utterance_id} to local eval set…")
                        };
                        let worker_tx = tx.clone();
                        thread::spawn(move || {
                            let res = (|| -> VoxResult<(
                                voxflow_eval::SavedEvalCaseReceipt,
                                Option<voxflow_eval::HfUploadReceipt>,
                            )> {
                                let saved = voxflow_eval::save_feedback_case(&save_req)?;
                                let hf = if upload_hf {
                                    Some(voxflow_eval::upload_case_to_hf_dataset(
                                        &saved.case_dir,
                                        repo_for_worker.as_deref(),
                                    )?)
                                } else {
                                    None
                                };
                                Ok((saved, hf))
                            })();
                            let _ = worker_tx.send(DaemonLoopMsg::InspectorFeedbackFinished {
                                utterance_id,
                                expected_transcript: resolved_expected,
                                tag_slugs,
                                result: res,
                            });
                        });
                    }
                }
            }
        }

        bluez_adapter.pump(&mut bean_controller, now);
        let (bean_outcome, bean_suppresses_local_mic) = step_bean_and_orchestrator(
            &mut bean_controller,
            &mut orchestrator,
            external_wav_fed_in_session,
            live_audio.is_some(),
            now,
            || {
                let (ctx_profile, surrounding) =
                    probe_active_desktop_context().into_domain_context();
                if let Ok(mut guard) = router.lock() {
                    guard.active_profile = ctx_profile.clone();
                    guard.active_is_secure = surrounding.is_secure_field;
                }
                arm_capture_tap_for_new_session(
                    &capture_tap,
                    AudioCaptureSourceKind::AnkerBeanBle,
                    &surrounding,
                    &ctx_profile,
                );
                (ctx_profile, surrounding)
            },
        );
        if bean_outcome.bean_capturing_audio && !external_wav_fed_in_session {
            if let Ok(mut tap) = capture_tap.lock() {
                tap.set_source(AudioCaptureSourceKind::AnkerBeanBle);
            }
        }
        if bean_outcome.button_start_requested {
            external_wav_fed_in_session = false;
            if let Some(sid) = orchestrator.state().active_session_id() {
                if let Ok(mut guard) = router.lock() {
                    guard.active_session_id = sid.as_u64();
                }
            }
        }
        bluez_adapter.flush_controller_cmds(&mut bean_controller);

        if orchestrator.is_mic_active() {
            if bean_suppresses_local_mic {
                if live_audio.is_some() {
                    live_audio = None;
                }
                last_audio_backend = "bean_ble:d3200".to_owned();
            } else {
                if live_audio.is_none() && !external_wav_fed_in_session {
                    ensure_pipewire_microphone_source();
                    if let Ok(engine) = AudioCaptureEngine::open_default_or_mock(Millis::new(600)) {
                        last_audio_backend = match engine.backend_kind() {
                            CaptureBackendKind::HardwareCpal { device_name } => {
                                format!("cpal:{device_name}")
                            }
                            CaptureBackendKind::HeadlessMock { reason } => {
                                format!("headless_mock:{reason}")
                            }
                        };
                        let _ = engine.front_end().arm_capture();
                        live_audio = Some(engine);
                    }
                }

                if let Some(ref engine) = live_audio {
                    let fe = engine.front_end();
                    if fe.is_device_lost() {
                        let _ = orchestrator.mic_disconnected(now);
                        live_audio = None;
                        last_audio_backend = "closed_device_lost".to_owned();
                    } else {
                        loop {
                            let popped = fe.ring.pop_samples(&mut pcm_drain_buf);
                            if popped == 0 {
                                break;
                            }
                            let bars = fe.step_waveform_bars(0.016);
                            orchestrator.set_custom_meter_bars(Some(bars));
                            let _ = orchestrator.push_audio(
                                &pcm_drain_buf[..popped],
                                SampleRateHz::PCM_16KHZ,
                                now,
                            );
                        }
                    }
                }
            }
        } else {
            if live_audio.is_some() {
                live_audio = None;
            }
            external_wav_fed_in_session = false;
            last_audio_backend = if bean_controller.is_ready_for_capture() {
                if bean_outcome.hot_mic_standby {
                    "bean_ble:hot_mic_standby".to_owned()
                } else {
                    "bean_ble:ready_idle".to_owned()
                }
            } else {
                "closed_idle".to_owned()
            };
        }

        let _ = orchestrator.tick_timer(now);
        persist_observations_to_lexicon(&mut orchestrator, &mut lexicon, &lexicon_path);
        flush_completed_debug_capture(
            &capture_tap,
            &mut debug_capture_store,
            &mut bean_controller,
            orchestrator.state(),
            pipeline_overrides.qwen_mode,
            pipeline_overrides.qwen_backend,
        );

        if let Some(ref hud) = hud_handle {
            let tray_key = (
                bean_outcome.phase,
                bean_outcome.hot_mic_standby,
                bean_outcome.bean_battery_pct,
                bean_outcome.status_text.clone(),
            );
            if last_tray_sync.as_ref() != Some(&tray_key) {
                hud.set_bean_tray_state(
                    bean_outcome.phase,
                    bean_outcome.hot_mic_standby,
                    bean_outcome.bean_battery_pct,
                    &bean_outcome.status_text,
                );
                last_tray_sync = Some(tray_key);
            }

            let session_lbl = format_session_state_label(orchestrator.state());
            let hud_snap_now = orchestrator.hud_snapshot(now);
            let is_sec_now = router
                .lock()
                .map(|g| g.active_is_secure)
                .unwrap_or(false)
                || hud_snap_now.secure_lock;
            let asr_mask_now = installed_linux_asr_bitmask(&model_bundles.models_root);
            let qwen_mask_now = installed_linux_qwen_bitmask(&model_bundles.models_root);
            let ui_key = DebugUiSyncKey {
                asr_model_tag: pipeline_overrides.asr_model.discriminant_u32(),
                qwen_mode_tag: pipeline_overrides.qwen_mode.discriminant_u32(),
                qwen_backend_tag: pipeline_overrides.qwen_backend.discriminant_u32(),
                asr_mask: asr_mask_now,
                qwen_mask: qwen_mask_now,
                downloading_bundle_mask: inspector_workbench.downloading_bundle_mask,
                eval_busy: inspector_workbench.eval_busy,
                feedback_busy: inspector_workbench.feedback_busy,
                bean_phase: bean_outcome.phase,
                bean_battery_pct: bean_outcome.bean_battery_pct,
                is_secure: is_sec_now,
                session_label: session_lbl.clone(),
                audio_backend: last_audio_backend.clone(),
                workbench_status: inspector_workbench.status_message.clone(),
            };
            let rows_changed = debug_capture_store.revision() != last_debug_store_rev;
            let now_inst = Instant::now();
            let rms_due = orchestrator.is_mic_active()
                && last_debug_rms_sync
                    .is_none_or(|t| now_inst.duration_since(t) >= Duration::from_millis(80));
            if rows_changed || last_debug_ui_key.as_ref() != Some(&ui_key) || rms_due {
                let bean_summary = BeanStatusSummary::from_drive_outcome(&bean_outcome);
                hud.sync_debug_inspector(
                    &version_inspector_label,
                    &hardware_inspector_label,
                    &session_lbl,
                    &last_audio_backend,
                    hud_snap_now.rms_db.as_f32(),
                    is_sec_now,
                    &pipeline_overrides,
                    polish_ctrl.has_qwen_model(),
                    asr_mask_now,
                    qwen_mask_now,
                    &bean_summary,
                    &inspector_workbench,
                    debug_capture_store.records(),
                    rows_changed,
                );
                last_debug_store_rev = debug_capture_store.revision();
                last_debug_ui_key = Some(ui_key);
                last_debug_rms_sync = Some(now_inst);
            }

            let pending_snap = {
                let mut guard = router.lock().expect("router mutex poisoned");
                if guard.hud_dirty {
                    guard.hud_dirty = false;
                    guard.latest_hud.clone()
                } else {
                    None
                }
            };
            if let Some(ref snap) = pending_snap {
                let _ = hud.apply_snapshot(snap, orchestrator.state());
            }
            hud.pump_events();
        }
    }

    let _ = fs::remove_file(&socket_cleanup_path);
    Ok(())
}
