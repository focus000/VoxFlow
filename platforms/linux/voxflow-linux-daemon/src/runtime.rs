use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::BufReader;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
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
use voxflow_core::{
    AppContextProfile, CommitObservation, HardwareCapabilities, HudViewModel, InjectionOutcome,
    Millis, OrchestratorObserver, RuntimeProfile, SampleRateHz, SurroundingContext, TextInjector,
    TriggerMode, VoxError, VoxOrchestrator, VoxResult, VoxSessionState,
};
use voxflow_dict::UserLexicon;
use voxflow_hw::{auto_profile, discover_models_dir, ModelBundlePaths};
use voxflow_polish::FastPolishEngine;

use crate::fallback::{copy_to_system_clipboard, inject_fallback_text, probe_clipboard_readiness};
use crate::ipc::{
    read_ipc_frame, resolve_lexicon_path, resolve_socket_path, write_ipc_event, IpcContextPayload,
    IpcEvent, IpcRequest, WireFraming,
};
use crate::platform_bridge::{
    classify_hud_backend, desktop_pump_events, resolve_trigger_key_config,
    take_tray_cancel_requests, take_tray_toggle_requests, x11_has_xtest, x11_query_active_window,
    x11_window_to_ipc_context, DesktopHudHandle, HotkeyEventKind, LinuxHudBackend,
    X11HotkeyHandle,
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

/// Structured output returned by `--status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatusSummary {
    pub version: String,
    pub socket_path: String,
    pub lexicon_path: String,
    pub lexicon_entries: usize,
    pub capabilities: HardwareCapabilities,
    pub profile: RuntimeProfile,
    #[serde(default)]
    pub daemon_running: bool,
    #[serde(default)]
    pub daemon_pid: Option<u32>,
    #[serde(default)]
    pub session_state: String,
    #[serde(default)]
    pub active_session_id: Option<u64>,
    #[serde(default)]
    pub trigger_key: String,
    #[serde(default)]
    pub hotkey_grabbed: bool,
    #[serde(default)]
    pub hotkey_used_fallback: bool,
    #[serde(default)]
    pub hotkey_detail: String,
    #[serde(default)]
    pub escape_grabbed: bool,
    #[serde(default)]
    pub audio_backend: String,
    #[serde(default)]
    pub hud_backend: String,
    #[serde(default)]
    pub focused_ime_active: bool,
}

/// CLI control action sent to a live running `voxflow-linux-daemon` over the Unix domain socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlAction {
    Toggle,
    Start,
    Stop,
    Cancel,
}

impl ControlAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Cancel => "cancel",
        }
    }
}

/// Acknowledgement returned by a live daemon after executing a [`ControlAction`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlResponse {
    pub action: String,
    pub session_state: String,
    pub active_session_id: Option<u64>,
}

/// Structured live desktop health report returned by `--doctor`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub healthy: bool,
    pub version: String,
    pub socket_path: String,
    pub daemon_reachable: bool,
    pub daemon_pid: Option<u32>,
    pub daemon_session_state: String,
    pub display_server: String,
    pub hud_backend: String,
    pub trigger_key: String,
    pub hotkey_grabbed: bool,
    pub hotkey_used_fallback: bool,
    pub hotkey_detail: String,
    pub audio_backend_kind: String,
    pub audio_device_name: String,
    pub audio_live_rms_dbfs: f32,
    pub audio_hardware_ok: bool,
    pub models_ready: bool,
    pub models_dir: String,
    pub models_detail: String,
    pub clipboard_ready: bool,
    pub clipboard_backend: String,
    pub xtest_ready: bool,
    pub hardware_tier: String,
    pub compute_backend: String,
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

fn read_event_frame<R: std::io::Read>(reader: &mut BufReader<R>) -> VoxResult<Option<IpcEvent>> {
    use std::io::BufRead;
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| VoxError::ContextUnavailable {
            detail: format!("failed reading daemon reply: {e}"),
        })?;
    if n == 0 {
        return Ok(None);
    }
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let ev: IpcEvent = serde_json::from_str(trimmed).map_err(|e| VoxError::InvalidValue {
        field: "ipc_event_json",
        reason: format!("invalid daemon event JSON: {e}"),
    })?;
    Ok(Some(ev))
}

fn query_daemon_ipc(
    socket_path: &Path,
    request: &IpcRequest,
    timeout: Duration,
) -> VoxResult<IpcEvent> {
    use std::io::Write;
    let mut stream = UnixStream::connect(socket_path).map_err(|e| VoxError::ContextUnavailable {
        detail: format!(
            "voxflow-linux-daemon is not reachable at '{}' ({e})",
            socket_path.display()
        ),
    })?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let mut payload = serde_json::to_vec(request).map_err(|e| VoxError::InvalidValue {
        field: "ipc_request",
        reason: e.to_string(),
    })?;
    payload.push(b'\n');
    stream
        .write_all(&payload)
        .and_then(|()| stream.flush())
        .map_err(|e| VoxError::ContextUnavailable {
            detail: format!("failed writing request to daemon socket: {e}"),
        })?;

    let mut reader = BufReader::new(stream);
    for _ in 0..256 {
        let Some(ev) = read_event_frame(&mut reader)? else {
            break;
        };
        if matches!(ev, IpcEvent::HudSnapshot { .. }) {
            continue;
        }
        return Ok(ev);
    }

    Err(VoxError::ContextUnavailable {
        detail: format!("daemon closed socket '{}' without reply", socket_path.display()),
    })
}

fn is_daemon_alive_on_socket(socket_path: &Path) -> bool {
    if !socket_path.exists() {
        return false;
    }
    matches!(
        query_daemon_ipc(socket_path, &IpcRequest::Ping, Duration::from_millis(500)),
        Ok(IpcEvent::Pong)
    )
}

fn detect_display_server_label() -> String {
    let has_wl = env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let has_x11 = env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    match (has_wl, has_x11) {
        (true, true) => "xwayland".to_owned(),
        (true, false) => "wayland".to_owned(),
        (false, true) => "x11".to_owned(),
        (false, false) => "headless".to_owned(),
    }
}

/// Collects zero-config host hardware capabilities, runtime tier profile, lexicon status, and live daemon state.
pub fn query_local_status(socket_override: Option<&Path>) -> VoxResult<DaemonStatusSummary> {
    let (capabilities, profile) = auto_profile()?;
    let socket_path = resolve_socket_path(socket_override);
    let lexicon_path = resolve_lexicon_path();
    let lexicon_entries = UserLexicon::load_from_path(&lexicon_path)
        .map(|l| l.entries().len())
        .unwrap_or(0);
    let (configured_trigger, _) = resolve_trigger_key_config();

    if let Ok(IpcEvent::StatusReport {
        capabilities: live_caps,
        profile: live_prof,
        lexicon_path: live_lex_path,
        lexicon_entries: live_lex_entries,
        audio_backend,
        hud_backend,
        daemon_pid,
        session_state,
        active_session_id,
        trigger_key,
        hotkey_grabbed,
        hotkey_used_fallback,
        hotkey_detail,
        escape_grabbed,
        focused_ime_active,
    }) = query_daemon_ipc(&socket_path, &IpcRequest::Status, Duration::from_millis(1500))
    {
        return Ok(DaemonStatusSummary {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            socket_path: socket_path.display().to_string(),
            lexicon_path: live_lex_path,
            lexicon_entries: live_lex_entries,
            capabilities: live_caps,
            profile: live_prof,
            daemon_running: true,
            daemon_pid: if daemon_pid > 0 { Some(daemon_pid) } else { None },
            session_state,
            active_session_id,
            trigger_key,
            hotkey_grabbed,
            hotkey_used_fallback,
            hotkey_detail,
            escape_grabbed,
            audio_backend,
            hud_backend,
            focused_ime_active,
        });
    }

    let wl = env::var("WAYLAND_DISPLAY").ok();
    let x11 = env::var("DISPLAY").ok();
    let desk = env::var("XDG_CURRENT_DESKTOP").ok();
    let offline_hud = classify_hud_backend(
        wl.as_deref(),
        x11.as_deref(),
        desk.as_deref(),
        false,
    );

    Ok(DaemonStatusSummary {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        socket_path: socket_path.display().to_string(),
        lexicon_path: lexicon_path.display().to_string(),
        lexicon_entries,
        capabilities,
        profile,
        daemon_running: false,
        daemon_pid: None,
        session_state: "offline".to_owned(),
        active_session_id: None,
        trigger_key: configured_trigger,
        hotkey_grabbed: false,
        hotkey_used_fallback: false,
        hotkey_detail: "daemon not running".to_owned(),
        escape_grabbed: false,
        audio_backend: "offline".to_owned(),
        hud_backend: offline_hud.as_str().to_owned(),
        focused_ime_active: false,
    })
}

/// Sends a live dictation control command (`--toggle`, `--start`, `--stop`, `--cancel`) to the running daemon.
pub fn send_control_action(
    socket_override: Option<&Path>,
    action: ControlAction,
) -> VoxResult<ControlResponse> {
    let socket_path = resolve_socket_path(socket_override);
    let request = match action {
        ControlAction::Toggle => IpcRequest::Toggle {
            timestamp_ms: None,
            context: None,
        },
        ControlAction::Start => IpcRequest::Start {
            timestamp_ms: None,
            context: None,
        },
        ControlAction::Stop => IpcRequest::Stop { timestamp_ms: None },
        ControlAction::Cancel => IpcRequest::Cancel { timestamp_ms: None },
    };

    match query_daemon_ipc(&socket_path, &request, Duration::from_secs(15))? {
        IpcEvent::ControlAck {
            op,
            session_state,
            active_session_id,
        } => Ok(ControlResponse {
            action: op,
            session_state,
            active_session_id,
        }),
        IpcEvent::Ack { op } => Ok(ControlResponse {
            action: op,
            session_state: "acknowledged".to_owned(),
            active_session_id: None,
        }),
        IpcEvent::Error { message } => Err(VoxError::ContextUnavailable { detail: message }),
        other => Err(VoxError::ContextUnavailable {
            detail: format!("unexpected reply from daemon: {other:?}"),
        }),
    }
}

/// Executes a live Linux desktop readiness check (`--doctor`) covering daemon socket, X11/Wayland HUD,
/// global hotkey grab, `HardwareCpal` microphone stream + live RMS, `ncnn` models, and GTK clipboard/XTest.
pub fn run_doctor(socket_override: Option<&Path>) -> VoxResult<DoctorReport> {
    let (_caps, profile) = auto_profile()?;
    let socket_path = resolve_socket_path(socket_override);
    let display_server = detect_display_server_label();

    let wl = env::var("WAYLAND_DISPLAY").ok();
    let x11 = env::var("DISPLAY").ok();
    let desk = env::var("XDG_CURRENT_DESKTOP").ok();
    let predicted_hud = classify_hud_backend(wl.as_deref(), x11.as_deref(), desk.as_deref(), false);

    let (
        daemon_reachable,
        daemon_pid,
        daemon_session_state,
        hud_backend,
        trigger_key,
        hotkey_grabbed,
        hotkey_used_fallback,
        hotkey_detail,
    ) = match query_daemon_ipc(&socket_path, &IpcRequest::Status, Duration::from_millis(1500)) {
        Ok(IpcEvent::StatusReport {
            hud_backend,
            daemon_pid,
            session_state,
            trigger_key,
            hotkey_grabbed,
            hotkey_used_fallback,
            hotkey_detail,
            ..
        }) => (
            true,
            if daemon_pid > 0 { Some(daemon_pid) } else { None },
            session_state,
            hud_backend,
            trigger_key,
            hotkey_grabbed,
            hotkey_used_fallback,
            if hotkey_detail.is_empty() && hotkey_grabbed {
                "active on X11 root window".to_owned()
            } else {
                hotkey_detail
            },
        ),
        _ => {
            let hk_probe = X11HotkeyHandle::init_from_config();
            let st = hk_probe.status();
            let key = if st.active_shortcut != "none" && !st.active_shortcut.is_empty() {
                st.active_shortcut.clone()
            } else {
                st.requested_shortcut.clone()
            };
            let detail = if st.grab_succeeded {
                "shortcut available (daemon not currently running)".to_owned()
            } else {
                st.error_detail.clone()
            };
            drop(hk_probe);
            (
                false,
                None,
                "offline".to_owned(),
                predicted_hud.as_str().to_owned(),
                key,
                st.grab_succeeded,
                st.used_fallback,
                detail,
            )
        }
    };

    let (audio_backend_kind, audio_device_name, audio_live_rms_dbfs, audio_hardware_ok) =
        match AudioCaptureEngine::open_default_or_mock(Millis::new(300)) {
            Ok(engine) => {
                thread::sleep(Duration::from_millis(90));
                let rms_db = engine.front_end().latest_rms_db().as_f32();
                match engine.backend_kind() {
                    CaptureBackendKind::HardwareCpal { device_name } => (
                        "HardwareCpal".to_owned(),
                        device_name.clone(),
                        rms_db,
                        true,
                    ),
                    CaptureBackendKind::HeadlessMock { reason } => (
                        "HeadlessMock".to_owned(),
                        reason.clone(),
                        rms_db,
                        false,
                    ),
                }
            }
            Err(err) => ("Error".to_owned(), err.to_string(), -96.0, false),
        };

    let (models_ready, models_dir, models_detail) = match discover_models_dir() {
        Ok(dir) => match ModelBundlePaths::auto_discover(&profile) {
            Ok(_) => (
                true,
                dir.display().to_string(),
                "silero-vad + streaming-zipformer-small + sense-voice-int8 verified".to_owned(),
            ),
            Err(err) => (false, dir.display().to_string(), err.to_string()),
        },
        Err(err) => (false, String::new(), err.to_string()),
    };

    let (clipboard_ready, clipboard_backend) = probe_clipboard_readiness();
    let xtest_ready = x11_has_xtest();

    let hotkey_requirement_ok = hotkey_grabbed || display_server == "wayland";
    let injection_requirement_ok =
        clipboard_ready && (xtest_ready || display_server == "wayland");
    let healthy = daemon_reachable
        && models_ready
        && audio_hardware_ok
        && hotkey_requirement_ok
        && injection_requirement_ok;

    Ok(DoctorReport {
        healthy,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        socket_path: socket_path.display().to_string(),
        daemon_reachable,
        daemon_pid,
        daemon_session_state,
        display_server,
        hud_backend,
        trigger_key,
        hotkey_grabbed,
        hotkey_used_fallback,
        hotkey_detail,
        audio_backend_kind,
        audio_device_name,
        audio_live_rms_dbfs,
        audio_hardware_ok,
        models_ready,
        models_dir,
        models_detail,
        clipboard_ready,
        clipboard_backend,
        xtest_ready,
        hardware_tier: format!("{:?}", profile.tier),
        compute_backend: format!("{:?}", profile.backend),
    })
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

    fn commit_text(
        &mut self,
        final_text: &str,
        _replace_selection: bool,
    ) -> VoxResult<InjectionOutcome> {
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
pub fn transcribe_wav_file(
    wav_path: &Path,
    app_id: Option<&str>,
) -> VoxResult<WavTranscriptionReport> {
    let t_start = Instant::now();
    let (_caps, profile) = auto_profile()?;
    let mut pcm_16k = read_wav_16khz_mono(wav_path)?;
    let audio_duration_ms = (pcm_16k.len() as u64).saturating_mul(1_000) / 16_000;

    let lexicon_path = resolve_lexicon_path();
    let lexicon = UserLexicon::load_from_path(&lexicon_path).unwrap_or_default();

    let vad = NcnnSileroVad::from_profile(&profile)?;
    let speech = NcnnSpeechEngine::from_profile(profile.clone())?;
    let polish = FastPolishEngine::new();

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
        VoxSessionState::CommittedWatch { raw_transcript, .. } => raw_transcript.text.clone(),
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
    focused_ime_client: Option<u64>,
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
            focused_ime_client: None,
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
            if self.focused_ime_client == Some(cid) {
                self.focused_ime_client = None;
            }
            return false;
        };
        let mut guard = match writer_arc.lock() {
            Ok(g) => g,
            Err(_) => {
                self.clients.remove(&cid);
                self.active_ime_client = None;
                if self.focused_ime_client == Some(cid) {
                    self.focused_ime_client = None;
                }
                return false;
            }
        };
        let framing = guard.1;
        if write_ipc_event(&mut guard.0, event, framing).is_err() {
            drop(guard);
            self.clients.remove(&cid);
            self.active_ime_client = None;
            if self.focused_ime_client == Some(cid) {
                self.focused_ime_client = None;
            }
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
            if self.focused_ime_client == Some(cid) {
                self.focused_ime_client = None;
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
}

fn prepare_unix_listener(socket_path: &Path) -> VoxResult<Option<UnixListener>> {
    if let Some(parent) = socket_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| VoxError::ContextUnavailable {
                detail: format!("failed creating socket parent dir '{}': {e}", parent.display()),
            })?;
        }
    }

    if socket_path.exists() {
        if is_daemon_alive_on_socket(socket_path) {
            return Ok(None);
        }
        match UnixStream::connect(socket_path) {
            Ok(_) => {
                return Ok(None);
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
    Ok(Some(listener))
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
        if promoted.is_some()
            || lexicon.entries().len() != before_count
            || is_valid_observation(&obs)
        {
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

fn format_session_state(state: &VoxSessionState) -> String {
    match state {
        VoxSessionState::Idle => "idle".to_owned(),
        VoxSessionState::Capturing { mode, .. } => format!("capturing:{mode:?}"),
        VoxSessionState::Polishing { .. } => "polishing".to_owned(),
        VoxSessionState::Injecting { .. } => "injecting".to_owned(),
        VoxSessionState::CommittedWatch { .. } => "committed_watch".to_owned(),
        VoxSessionState::Notice { .. } => "notice".to_owned(),
    }
}

fn bind_desktop_or_explicit_context(
    router: &Arc<Mutex<RouterShared>>,
    explicit_context: Option<IpcContextPayload>,
) -> (AppContextProfile, SurroundingContext) {
    let focused_ime = router
        .lock()
        .expect("router mutex poisoned")
        .focused_ime_client;
    let payload = explicit_context.unwrap_or_else(|| {
        let win = x11_query_active_window();
        x11_window_to_ipc_context(&win, focused_ime.is_some())
    });
    let (ctx_profile, surrounding) = payload.into_domain_context();
    {
        let mut guard = router.lock().expect("router mutex poisoned");
        guard.active_ime_client = focused_ime;
        guard.active_profile = ctx_profile.clone();
        guard.active_is_secure = surrounding.is_secure_field;
    }
    (ctx_profile, surrounding)
}

fn sync_router_session_id(orchestrator: &VoxOrchestrator, router: &Arc<Mutex<RouterShared>>) {
    if let Some(sid) = orchestrator.state().active_session_id() {
        let mut guard = router.lock().expect("router mutex poisoned");
        guard.active_session_id = sid.as_u64();
    }
}

fn drain_live_audio_into_orchestrator(
    live_audio: &mut Option<AudioCaptureEngine>,
    last_audio_backend: &mut String,
    pcm_drain_buf: &mut [f32],
    orchestrator: &mut VoxOrchestrator,
    now: Millis,
) {
    let Some(ref engine) = *live_audio else {
        return;
    };
    let fe = engine.front_end();
    if fe.is_device_lost() {
        let _ = orchestrator.mic_disconnected(now);
        *live_audio = None;
        *last_audio_backend = "closed_device_lost".to_owned();
        return;
    }
    loop {
        let popped = fe.ring.pop_samples(pcm_drain_buf);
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

fn seal_and_commit_active_capture(
    orchestrator: &mut VoxOrchestrator,
    at: Millis,
) -> VoxResult<()> {
    let mode_opt = match orchestrator.state() {
        VoxSessionState::Capturing { mode, .. } => Some(*mode),
        _ => None,
    };
    let Some(mode) = mode_opt else {
        return Ok(());
    };
    if mode == TriggerMode::PushToTalk {
        orchestrator.trigger_up(at)?;
        if matches!(orchestrator.state(), VoxSessionState::Capturing { .. }) {
            orchestrator.enter_pressed(at)?;
        }
    } else {
        orchestrator.enter_pressed(at)?;
    }
    Ok(())
}

/// Runs the resident Linux voice IME daemon serving Unix domain socket IPC, X11 global hotkeys,
/// PipeWire/PulseAudio/ALSA mic capture, and the non-activating Wayland/X11 floating capsule HUD.
pub fn run_daemon(socket_override: Option<&Path>, disable_hud: bool) -> VoxResult<()> {
    let socket_path = resolve_socket_path(socket_override);
    if is_daemon_alive_on_socket(&socket_path) {
        return Ok(());
    }

    let Some(listener) = prepare_unix_listener(&socket_path)? else {
        return Ok(());
    };

    install_signal_handlers();

    let (capabilities, profile) = auto_profile()?;
    let lexicon_path = resolve_lexicon_path();
    let mut lexicon = UserLexicon::load_from_path(&lexicon_path).unwrap_or_default();

    let hud_handle = if disable_hud {
        None
    } else {
        Some(DesktopHudHandle::init()?)
    };
    let hud_backend = hud_handle
        .as_ref()
        .map_or(LinuxHudBackend::HeadlessNone, DesktopHudHandle::backend);

    let hotkey_handle = X11HotkeyHandle::init_from_config();

    let vad = NcnnSileroVad::from_profile(&profile)?;
    let speech = NcnnSpeechEngine::from_profile(profile.clone())?;
    let polish = FastPolishEngine::new();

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
        .polish_backend(Box::new(polish))
        .text_injector(Box::new(injector))
        .observer(Box::new(observer))
        .build();
    orchestrator.set_lexicon(lexicon.entries().to_vec())?;

    let (tx, rx) = mpsc::channel::<DaemonLoopMsg>();
    let accept_tx = tx.clone();
    let socket_cleanup_path: PathBuf = socket_path.clone();

    thread::spawn(move || {
        let mut next_id = 1_u64;
        for incoming in listener.incoming() {
            let Ok(stream) = incoming else {
                if SHUTDOWN_SIGNALED.load(Ordering::Acquire) {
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
    let mut live_audio: Option<AudioCaptureEngine> = None;
    let mut last_audio_backend = "closed_idle".to_owned();
    let mut pcm_drain_buf = vec![0.0_f32; 2_048];
    let mut external_wav_fed_in_session = false;
    let mut x11_press_anchor: Option<(u64, u64)> = None;

    while !SHUTDOWN_SIGNALED.load(Ordering::Acquire) {
        let msg_opt = rx.recv_timeout(Duration::from_millis(8)).ok();
        let mut queued = Vec::new();
        if let Some(first) = msg_opt {
            queued.push(first);
            while let Ok(more) = rx.try_recv() {
                queued.push(more);
            }
        }

        while let Some(hk_ev) = hotkey_handle.poll_event() {
            let now_ms = epoch.elapsed().as_millis() as u64;
            match hk_ev.kind {
                HotkeyEventKind::Escape => {
                    x11_press_anchor = None;
                    let _ = orchestrator.cancel(Millis::new(now_ms));
                    hotkey_handle.set_escape_grab(false);
                }
                HotkeyEventKind::TriggerDown => {
                    let (ctx_profile, surrounding) = bind_desktop_or_explicit_context(&router, None);
                    external_wav_fed_in_session = false;
                    x11_press_anchor = Some((hk_ev.x11_time_ms, now_ms));
                    let _ = orchestrator.trigger_down(Millis::new(now_ms), ctx_profile, surrounding);
                    sync_router_session_id(&orchestrator, &router);
                }
                HotkeyEventKind::TriggerUp => {
                    let release_ms = if let Some((press_x11, press_daemon)) = x11_press_anchor.take() {
                        if hk_ev.x11_time_ms >= press_x11
                            && (hk_ev.x11_time_ms - press_x11) < 600_000
                        {
                            press_daemon
                                .saturating_add(hk_ev.x11_time_ms - press_x11)
                                .max(now_ms)
                        } else {
                            now_ms
                        }
                    } else {
                        now_ms
                    };
                    drain_live_audio_into_orchestrator(
                        &mut live_audio,
                        &mut last_audio_backend,
                        &mut pcm_drain_buf,
                        &mut orchestrator,
                        Millis::new(release_ms),
                    );
                    let _ = orchestrator.trigger_up(Millis::new(release_ms));
                }
            }
        }

        let tray_cancels = take_tray_cancel_requests();
        if tray_cancels > 0 {
            let now_ms = epoch.elapsed().as_millis() as u64;
            x11_press_anchor = None;
            let _ = orchestrator.cancel(Millis::new(now_ms));
        }

        let tray_toggles = take_tray_toggle_requests();
        for _ in 0..tray_toggles {
            let now_ms = epoch.elapsed().as_millis() as u64;
            let at = Millis::new(now_ms);
            if matches!(orchestrator.state(), VoxSessionState::Capturing { .. }) {
                drain_live_audio_into_orchestrator(
                    &mut live_audio,
                    &mut last_audio_backend,
                    &mut pcm_drain_buf,
                    &mut orchestrator,
                    at,
                );
                let _ = seal_and_commit_active_capture(&mut orchestrator, at);
            } else {
                let (ctx_profile, surrounding) = bind_desktop_or_explicit_context(&router, None);
                external_wav_fed_in_session = false;
                let _ = orchestrator.swipe_up_lock(at, ctx_profile, surrounding);
                sync_router_session_id(&orchestrator, &router);
            }
        }

        for msg in queued {
            let now_ms = epoch.elapsed().as_millis() as u64;
            match msg {
                DaemonLoopMsg::ClientConnected { client_id, writer } => {
                    let mut guard = router.lock().expect("router mutex poisoned");
                    guard.clients.insert(client_id, writer);
                }
                DaemonLoopMsg::ClientDisconnected { client_id } => {
                    let mut was_active = false;
                    {
                        let mut guard = router.lock().expect("router mutex poisoned");
                        guard.clients.remove(&client_id);
                        if guard.focused_ime_client == Some(client_id) {
                            guard.focused_ime_client = None;
                        }
                        if guard.active_ime_client == Some(client_id) {
                            guard.active_ime_client = None;
                            was_active = true;
                        }
                    }
                    if was_active && orchestrator.is_mic_active() {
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
                            guard.focused_ime_client = Some(client_id);
                            guard.active_ime_client = Some(client_id);
                        }
                        IpcRequest::FocusOut { .. } => {
                            let mut guard = router.lock().expect("router mutex poisoned");
                            if guard.focused_ime_client == Some(client_id) {
                                guard.focused_ime_client = None;
                            }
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
                            let (ctx_profile, surrounding): (
                                AppContextProfile,
                                SurroundingContext,
                            ) = context.into_domain_context();
                            {
                                let mut guard = router.lock().expect("router mutex poisoned");
                                guard.active_ime_client = Some(client_id);
                                guard.active_profile = ctx_profile.clone();
                                guard.active_is_secure = surrounding.is_secure_field;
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
                            sync_router_session_id(&orchestrator, &router);
                        }
                        IpcRequest::TriggerUp { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            drain_live_audio_into_orchestrator(
                                &mut live_audio,
                                &mut last_audio_backend,
                                &mut pcm_drain_buf,
                                &mut orchestrator,
                                at,
                            );
                            if let Err(err) = orchestrator.trigger_up(at) {
                                send_direct_reply(
                                    &writer,
                                    &IpcEvent::Error {
                                        message: err.to_string(),
                                    },
                                );
                            }
                        }
                        IpcRequest::DoubleTap { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let _ = orchestrator.trigger_double_tap(at);
                        }
                        IpcRequest::Toggle {
                            timestamp_ms,
                            context,
                        } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let res = if matches!(
                                orchestrator.state(),
                                VoxSessionState::Capturing { .. }
                            ) {
                                drain_live_audio_into_orchestrator(
                                    &mut live_audio,
                                    &mut last_audio_backend,
                                    &mut pcm_drain_buf,
                                    &mut orchestrator,
                                    at,
                                );
                                seal_and_commit_active_capture(&mut orchestrator, at)
                            } else {
                                let (ctx_profile, surrounding) =
                                    bind_desktop_or_explicit_context(&router, context);
                                external_wav_fed_in_session = false;
                                let r = orchestrator
                                    .swipe_up_lock(at, ctx_profile, surrounding)
                                    .map(|_| ());
                                sync_router_session_id(&orchestrator, &router);
                                r
                            };
                            match res {
                                Ok(()) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::ControlAck {
                                        op: "toggle".to_owned(),
                                        session_state: format_session_state(orchestrator.state()),
                                        active_session_id: orchestrator
                                            .state()
                                            .active_session_id()
                                            .map(|s| s.as_u64()),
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
                        IpcRequest::Start {
                            timestamp_ms,
                            context,
                        } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let (ctx_profile, surrounding) =
                                bind_desktop_or_explicit_context(&router, context);
                            if !matches!(orchestrator.state(), VoxSessionState::Capturing { .. }) {
                                external_wav_fed_in_session = false;
                            }
                            match orchestrator.swipe_up_lock(at, ctx_profile, surrounding) {
                                Ok(_) => {
                                    sync_router_session_id(&orchestrator, &router);
                                    send_direct_reply(
                                        &writer,
                                        &IpcEvent::ControlAck {
                                            op: "start".to_owned(),
                                            session_state: format_session_state(
                                                orchestrator.state(),
                                            ),
                                            active_session_id: orchestrator
                                                .state()
                                                .active_session_id()
                                                .map(|s| s.as_u64()),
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
                        IpcRequest::Stop { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            drain_live_audio_into_orchestrator(
                                &mut live_audio,
                                &mut last_audio_backend,
                                &mut pcm_drain_buf,
                                &mut orchestrator,
                                at,
                            );
                            match seal_and_commit_active_capture(&mut orchestrator, at) {
                                Ok(()) => send_direct_reply(
                                    &writer,
                                    &IpcEvent::ControlAck {
                                        op: "stop".to_owned(),
                                        session_state: format_session_state(orchestrator.state()),
                                        active_session_id: orchestrator
                                            .state()
                                            .active_session_id()
                                            .map(|s| s.as_u64()),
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
                        IpcRequest::Enter { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            drain_live_audio_into_orchestrator(
                                &mut live_audio,
                                &mut last_audio_backend,
                                &mut pcm_drain_buf,
                                &mut orchestrator,
                                at,
                            );
                            let _ = orchestrator.enter_pressed(at);
                        }
                        IpcRequest::Cancel { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            x11_press_anchor = None;
                            let _ = orchestrator.cancel(at);
                            hotkey_handle.set_escape_grab(false);
                            send_direct_reply(
                                &writer,
                                &IpcEvent::ControlAck {
                                    op: "cancel".to_owned(),
                                    session_state: format_session_state(orchestrator.state()),
                                    active_session_id: None,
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
                        IpcRequest::Status => {
                            let hk_status = hotkey_handle.status();
                            let trigger_key = if hk_status.active_shortcut != "none"
                                && !hk_status.active_shortcut.is_empty()
                            {
                                hk_status.active_shortcut
                            } else {
                                hk_status.requested_shortcut
                            };
                            let focused_ime_active = router
                                .lock()
                                .expect("router mutex poisoned")
                                .focused_ime_client
                                .is_some();
                            send_direct_reply(
                                &writer,
                                &IpcEvent::StatusReport {
                                    capabilities: capabilities.clone(),
                                    profile: profile.clone(),
                                    lexicon_path: lexicon_path.display().to_string(),
                                    lexicon_entries: lexicon.entries().len(),
                                    audio_backend: last_audio_backend.clone(),
                                    hud_backend: hud_backend.as_str().to_owned(),
                                    daemon_pid: std::process::id(),
                                    session_state: format_session_state(orchestrator.state()),
                                    active_session_id: orchestrator
                                        .state()
                                        .active_session_id()
                                        .map(|s| s.as_u64()),
                                    trigger_key,
                                    hotkey_grabbed: hk_status.grab_succeeded,
                                    hotkey_used_fallback: hk_status.used_fallback,
                                    hotkey_detail: hk_status.error_detail,
                                    escape_grabbed: hk_status.escape_grabbed,
                                    focused_ime_active,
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
                            SHUTDOWN_SIGNALED.store(true, Ordering::Release);
                        }
                    }
                }
            }
        }

        let now = Millis::new(epoch.elapsed().as_millis() as u64);

        if orchestrator.is_mic_active() {
            if live_audio.is_none() && !external_wav_fed_in_session {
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

            drain_live_audio_into_orchestrator(
                &mut live_audio,
                &mut last_audio_backend,
                &mut pcm_drain_buf,
                &mut orchestrator,
                now,
            );
        } else if live_audio.is_some() {
            live_audio = None;
            external_wav_fed_in_session = false;
            last_audio_backend = "closed_idle".to_owned();
        }

        let _ = orchestrator.tick_timer(now);
        persist_observations_to_lexicon(&mut orchestrator, &mut lexicon, &lexicon_path);

        let want_escape_grab = matches!(
            orchestrator.state(),
            VoxSessionState::Capturing { .. } | VoxSessionState::Polishing { .. }
        );
        hotkey_handle.set_escape_grab(want_escape_grab);

        if let Some(ref hud) = hud_handle {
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
        }
        desktop_pump_events();
    }

    hotkey_handle.set_escape_grab(false);
    let _ = fs::remove_file(&socket_cleanup_path);
    Ok(())
}
