use std::collections::HashMap;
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
    VoxError, VoxOrchestrator, VoxResult,
};
use voxflow_dict::UserLexicon;
use voxflow_hw::auto_profile;
use voxflow_polish::FastPolishEngine;

use crate::fallback::{copy_to_system_clipboard, inject_fallback_text};
use crate::ipc::{
    read_ipc_frame, resolve_lexicon_path, resolve_socket_path, write_ipc_event, IpcContextPayload,
    IpcEvent, IpcRequest, WireFraming,
};
use crate::platform_bridge::{DesktopHudHandle, LinuxHudBackend};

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

/// Collects zero-config host hardware capabilities, runtime tier profile, and lexicon status.
pub fn query_local_status(socket_override: Option<&Path>) -> VoxResult<DaemonStatusSummary> {
    let (capabilities, profile) = auto_profile()?;
    let socket_path = resolve_socket_path(socket_override);
    let lexicon_path = resolve_lexicon_path();
    let lexicon_entries = UserLexicon::load_from_path(&lexicon_path)
        .map(|l| l.entries().len())
        .unwrap_or(0);

    Ok(DaemonStatusSummary {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        socket_path: socket_path.display().to_string(),
        lexicon_path: lexicon_path.display().to_string(),
        lexicon_entries,
        capabilities,
        profile,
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

/// Runs the resident Linux voice IME daemon serving Unix domain socket IPC, PipeWire/ALSA mic capture,
/// and the non-activating Wayland/X11 floating capsule HUD.
pub fn run_daemon(socket_override: Option<&Path>, disable_hud: bool) -> VoxResult<()> {
    install_signal_handlers();

    let (capabilities, profile) = auto_profile()?;
    let socket_path = resolve_socket_path(socket_override);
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

    let listener = prepare_unix_listener(&socket_path)?;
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

    while !SHUTDOWN_SIGNALED.load(Ordering::Acquire) {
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
                        IpcRequest::Hello { client_kind, .. } => {
                            if client_kind == "fcitx5" || client_kind == "ibus" {
                                let mut guard = router.lock().expect("router mutex poisoned");
                                guard.active_ime_client = Some(client_id);
                            }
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
                        }
                        IpcRequest::DoubleTap { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let _ = orchestrator.trigger_double_tap(at);
                        }
                        IpcRequest::Enter { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let _ = orchestrator.enter_pressed(at);
                        }
                        IpcRequest::Cancel { timestamp_ms } => {
                            let at = Millis::new(timestamp_ms.unwrap_or(now_ms));
                            let _ = orchestrator.cancel(at);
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
                            send_direct_reply(
                                &writer,
                                &IpcEvent::StatusReport {
                                    capabilities: capabilities.clone(),
                                    profile: profile.clone(),
                                    lexicon_path: lexicon_path.display().to_string(),
                                    lexicon_entries: lexicon.entries().len(),
                                    audio_backend: last_audio_backend.clone(),
                                    hud_backend: hud_backend.as_str().to_owned(),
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
        } else if live_audio.is_some() {
            live_audio = None;
            external_wav_fed_in_session = false;
            last_audio_backend = "closed_idle".to_owned();
        }

        let _ = orchestrator.tick_timer(now);
        persist_observations_to_lexicon(&mut orchestrator, &mut lexicon, &lexicon_path);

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
            hud.pump_events();
        }
    }

    let _ = fs::remove_file(&socket_cleanup_path);
    Ok(())
}
