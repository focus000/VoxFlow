use std::env;
use std::path::{Path, PathBuf};

use serde::Serialize;
use voxflow_asr::{NcnnSileroVad, NcnnSpeechEngine};
use voxflow_audio::{read_wav_16khz_mono, VoxtConditioningChain};
use voxflow_bean::{BeanController, BeanDriveOutcome};
use voxflow_core::VoxOrchestrator;
use voxflow_ctx::classify_context;
use voxflow_dict::UserLexicon;
use voxflow_hw::{
    HardwareCapabilities, HardwareCapabilitiesExt, ModelBundlePaths, RuntimeProfile,
    RuntimeProfileExt,
};
use voxflow_types::{
    BeanPhaseTag, Millis, PolishBackend, PolishRequest, RawTranscript, SampleRateHz, SessionId,
    SpeechEngine, SurroundingContext, VoxResult,
};

use crate::ble_winrt::{WinBleEvent, WinBleTransport};
use crate::context_inject_win32::build_windows_signals;
use crate::ipc_protocol::named_pipe_path_for_session;

/// Structured hardware, model, dictionary, and IPC status report emitted by `voxflow-windows --status`.
#[derive(Debug, Clone, Serialize)]
pub struct WindowsStatusReport {
    pub hardware: HardwareCapabilities,
    pub profile: RuntimeProfile,
    pub models_discovered: bool,
    pub models_detail: String,
    pub lexicon_path: String,
    pub lexicon_entries: usize,
    pub tsf_named_pipe: String,
}

/// Structured output emitted by `voxflow-windows --transcribe-wav <path>`.
#[derive(Debug, Clone, Serialize)]
pub struct WavTranscriptionReport {
    pub wav_path: String,
    pub target_app: String,
    pub raw_transcript: String,
    pub polished_text: String,
    pub asr_ms: u64,
    pub polish_ms: u64,
    pub total_ms: u64,
}

/// Resolves `%LOCALAPPDATA%\VoxFlow` on Windows (or `$XDG_DATA_HOME/voxflow` fallback in portable tests).
pub fn resolve_voxflow_data_dir() -> PathBuf {
    if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
        let trimmed = local_app_data.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("VoxFlow");
        }
    }
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("voxflow");
        }
    }
    if let Ok(home) = env::var("HOME") {
        return PathBuf::from(home).join(".local/share/voxflow");
    }
    PathBuf::from("voxflow-data")
}

/// Resolves `%LOCALAPPDATA%\VoxFlow\lexicon.json`.
pub fn resolve_lexicon_json_path() -> PathBuf {
    resolve_voxflow_data_dir().join("lexicon.json")
}

/// Loads `UserLexicon` from `%LOCALAPPDATA%\VoxFlow\lexicon.json` or returns an empty lexicon if not yet created.
pub fn load_or_default_lexicon(path: &Path) -> UserLexicon {
    if path.exists() {
        UserLexicon::load_from_path(path).unwrap_or_default()
    } else {
        UserLexicon::new()
    }
}

/// Configures `libgomp` 300,000-iteration burst spin across `ncnn` layers followed by passive sleep between utterances.
pub fn init_openmp_spin_policy() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        if env::var_os("GOMP_SPINCOUNT").is_none() {
            env::set_var("GOMP_SPINCOUNT", "300000");
        }
    });
}

/// Builds the full zero-config hardware, `ncnn` Vulkan/SIMD tier, model, and TSF pipe status report.
pub fn probe_windows_status_report(win_session_id: u32) -> VoxResult<WindowsStatusReport> {
    init_openmp_spin_policy();
    let caps = HardwareCapabilities::probe()?;
    let profile = RuntimeProfile::auto_select(&caps);
    let (models_discovered, models_detail) = match ModelBundlePaths::auto_discover(&profile) {
        Ok(paths) => (
            true,
            format!(
                "vad={}, zipformer={}, sense_voice={}",
                paths.silero_vad_bin.display(),
                paths.zipformer_encoder_bin.display(),
                paths.sense_voice_bin.display()
            ),
        ),
        Err(err) => (false, err.to_string()),
    };

    let lex_path = resolve_lexicon_json_path();
    let lex = load_or_default_lexicon(&lex_path);

    Ok(WindowsStatusReport {
        hardware: caps,
        profile,
        models_discovered,
        models_detail,
        lexicon_path: lex_path.display().to_string(),
        lexicon_entries: lex.entries().len(),
        tsf_named_pipe: named_pipe_path_for_session(win_session_id),
    })
}

/// Executes end-to-end offline WAV conditioning (`Butterworth 80Hz HPF + Whisper AGC + Limiter`),
/// `ncnn` neural speech recognition (`Silero VAD + Zipformer/SenseVoice`), and `FastPolishEngine`.
pub fn transcribe_and_polish_wav_file(
    wav_path: &Path,
    target_exe: &str,
) -> VoxResult<WavTranscriptionReport> {
    init_openmp_spin_policy();
    let t_total = std::time::Instant::now();
    let mut pcm_16k = read_wav_16khz_mono(wav_path)?;
    let mut dsp = VoxtConditioningChain::new(SampleRateHz::PCM_16KHZ);
    dsp.process_in_place(&mut pcm_16k);

    let caps = HardwareCapabilities::probe()?;
    let profile = RuntimeProfile::auto_select(&caps);
    let lex_path = resolve_lexicon_json_path();
    let lexicon = load_or_default_lexicon(&lex_path);

    let mut speech = NcnnSpeechEngine::from_profile(profile.clone())?;
    if !lexicon.entries().is_empty() {
        speech.set_hotwords(lexicon.entries())?;
    }

    let t_asr = std::time::Instant::now();
    for frame in pcm_16k.chunks(1_600) {
        let _ = speech.push_audio(frame, SampleRateHz::PCM_16KHZ)?;
    }
    let raw: RawTranscript = speech.finish_utterance()?;
    let asr_ms = t_asr.elapsed().as_millis() as u64;

    let signals = build_windows_signals(target_exe, target_exe, "", false);
    let surrounding = SurroundingContext {
        app_name: signals.app_name.clone(),
        app_id: signals.bundle_id.clone(),
        window_title: target_exe.to_owned(),
        locale: "en-US".to_owned(),
        supports_inline_preedit: true,
        ..SurroundingContext::default()
    };
    let ctx_profile = classify_context(&signals, &surrounding);

    let polisher = voxflow_asr::build_local_polish_engine(&profile);
    let t_pol = std::time::Instant::now();
    let polish_res = polisher.polish(&PolishRequest {
        session_id: SessionId::INITIAL,
        raw: raw.clone(),
        profile: ctx_profile,
        surrounding,
        lexicon: lexicon.entries().to_vec(),
        budget: Millis::FAST_POLISH_BUDGET,
    })?;
    let polish_ms = t_pol.elapsed().as_millis() as u64;

    Ok(WavTranscriptionReport {
        wav_path: wav_path.display().to_string(),
        target_app: target_exe.to_owned(),
        raw_transcript: raw.text,
        polished_text: polish_res.polished_text,
        asr_ms,
        polish_ms,
        total_ms: t_total.elapsed().as_millis() as u64,
    })
}

/// Initializes optional `NcnnSileroVad` and `NcnnSpeechEngine` when model files are present.
pub fn try_load_ncnn_engines(
    profile: &RuntimeProfile,
    lexicon: &UserLexicon,
) -> (Option<NcnnSileroVad>, Option<NcnnSpeechEngine>) {
    let vad = NcnnSileroVad::from_profile(profile).ok();
    let mut asr = NcnnSpeechEngine::from_profile(profile.clone()).ok();
    if let Some(ref mut engine) = asr {
        if !lexicon.entries().is_empty() {
            let _ = engine.set_hotwords(lexicon.entries());
        }
    }
    (vad, asr)
}

/// Non-focus-stealing Windows tray balloon toast emitted on Anker Recording Bean phase transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeanBalloonNotice {
    pub title: &'static str,
    pub body: String,
}

/// Per-tick snapshot returned by [`BeanDaemonCoordinator::tick`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeanTickReport {
    pub outcome: BeanDriveOutcome,
    pub bypass_local_wasapi: bool,
    pub balloon_notice: Option<BeanBalloonNotice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeTrackerState {
    Disconnected,
    PromptedCaseButton,
    PromptedAuthLocked,
    ConnectedActive,
}

/// Cross-platform coordinator bridging [`BeanController`], a [`WinBleTransport`], [`VoxOrchestrator`],
/// tray menu actions, `0 ms` WASAPI fallback gating, and pairing transition balloon notices.
pub struct BeanDaemonCoordinator<T: WinBleTransport> {
    controller: BeanController,
    transport: T,
    notice_state: NoticeTrackerState,
}

impl<T: WinBleTransport> BeanDaemonCoordinator<T> {
    /// Creates a coordinator and immediately flushes any auto-reconnect `StartScan` command queued at startup.
    pub fn new(mut controller: BeanController, mut transport: T) -> Self {
        flush_transport_cmds(&mut controller, &mut transport);
        Self {
            controller,
            transport,
            notice_state: NoticeTrackerState::Disconnected,
        }
    }

    /// Borrows the underlying [`BeanController`].
    pub const fn controller(&self) -> &BeanController {
        &self.controller
    }

    /// Mutably borrows the underlying [`WinBleTransport`].
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    /// Starts an 8-second one-click BLE scan when `Unpaired`, or cancels and clears
    /// `bean_pairing_v1.json` in all other phases.
    pub fn handle_pair_or_unpair_action(
        &mut self,
        now_ms: Millis,
    ) -> VoxResult<Option<BeanBalloonNotice>> {
        if self.controller.phase_tag() == BeanPhaseTag::Unpaired {
            self.controller.pair_one_click(now_ms);
            self.notice_state = NoticeTrackerState::Disconnected;
            flush_transport_cmds(&mut self.controller, &mut self.transport);
            Ok(Some(BeanBalloonNotice {
                title: "Searching for Anker Bean",
                body: "Scanning nearby Bluetooth LE devices for Anker Soundcore Work.".to_owned(),
            }))
        } else {
            self.controller.unpair(now_ms)?;
            self.notice_state = NoticeTrackerState::Disconnected;
            flush_transport_cmds(&mut self.controller, &mut self.transport);
            Ok(None)
        }
    }

    /// Toggles `Anker Bean Clamshell Hot-Mic` (`HotMicStandby`) and flushes any GATT start/pause frame.
    pub fn handle_toggle_hot_mic(&mut self, now_ms: Millis) -> VoxResult<bool> {
        let next = !self.controller.status_snapshot().hot_mic_standby;
        self.controller.set_hot_mic_standby(next, now_ms)?;
        flush_transport_cmds(&mut self.controller, &mut self.transport);
        Ok(next)
    }

    /// Imports `d3200-auth.json` / `BeanBindingCredentials` JSON text and resumes authentication.
    pub fn handle_import_credentials_json(
        &mut self,
        json_utf8: &str,
        now_ms: Millis,
    ) -> VoxResult<()> {
        self.controller.import_credentials_json(json_utf8, now_ms)?;
        self.notice_state = NoticeTrackerState::Disconnected;
        flush_transport_cmds(&mut self.controller, &mut self.transport);
        Ok(())
    }

    /// Pumps inbound [`WinBleEvent`] items, drives [`BeanController::drive_orchestrator`], forwards
    /// physical button start/commit and stream-loss events, flushes outbound [`voxflow_bean::BeanTransportCmd`]s,
    /// and computes `0 ms` WASAPI bypass plus transition notices.
    pub fn tick(
        &mut self,
        orchestrator: &mut VoxOrchestrator,
        host_wants_bean_capture: bool,
        now_ms: Millis,
    ) -> BeanTickReport {
        while let Some(event) = self.transport.poll_event() {
            match event {
                WinBleEvent::Discovered {
                    peripheral_id,
                    local_name,
                    rssi,
                    service_matched,
                    manufacturer_bytes,
                } => {
                    self.controller.on_discovered(
                        &peripheral_id,
                        local_name.as_deref(),
                        rssi,
                        service_matched,
                        &manufacturer_bytes,
                        now_ms,
                    );
                }
                WinBleEvent::Connected {
                    peripheral_id,
                    max_write_len,
                } => {
                    self.controller
                        .on_connected(&peripheral_id, max_write_len, now_ms);
                }
                WinBleEvent::MtuUpdated { max_write_len } => {
                    self.controller.on_mtu_updated(max_write_len, now_ms);
                }
                WinBleEvent::Disconnected => {
                    self.controller.on_disconnected(now_ms);
                }
                WinBleEvent::GattNotify { data } => {
                    self.controller.on_gatt_notify(&data, now_ms);
                }
            }
        }

        let mut outcome =
            self.controller
                .drive_orchestrator(orchestrator, host_wants_bean_capture, now_ms);

        if outcome.button_start_requested {
            let _ = orchestrator.trigger_down_auto(now_ms);
            let _ = orchestrator.trigger_up(now_ms);
            let latched =
                self.controller
                    .drive_orchestrator(orchestrator, orchestrator.is_mic_active(), now_ms);
            outcome.phase = latched.phase;
            outcome.bean_capturing_audio |= latched.bean_capturing_audio;
            outcome.button_commit_requested |= latched.button_commit_requested;
            outcome.stream_lost |= latched.stream_lost;
            outcome.status_text = latched.status_text;
        }

        if outcome.button_commit_requested {
            let _ = orchestrator.enter_pressed(now_ms);
        }

        if outcome.stream_lost {
            let _ = orchestrator.mic_disconnected(now_ms);
        }

        flush_transport_cmds(&mut self.controller, &mut self.transport);

        let bypass_local_wasapi =
            self.controller.is_ready_for_capture() || outcome.bean_capturing_audio;
        let balloon_notice = self.transition_balloon_notice(&outcome);

        BeanTickReport {
            outcome,
            bypass_local_wasapi,
            balloon_notice,
        }
    }

    fn transition_balloon_notice(
        &mut self,
        outcome: &BeanDriveOutcome,
    ) -> Option<BeanBalloonNotice> {
        match outcome.phase {
            BeanPhaseTag::ReadyIdle
            | BeanPhaseTag::StartingStream
            | BeanPhaseTag::StreamingLive
            | BeanPhaseTag::DrainingTail => {
                if self.notice_state != NoticeTrackerState::ConnectedActive {
                    self.notice_state = NoticeTrackerState::ConnectedActive;
                    let body = match outcome.bean_battery_pct {
                        Some(pct) => format!(
                            "Anker Soundcore Work connected ({pct}% battery). Ready for dictation."
                        ),
                        None => "Anker Soundcore Work connected and ready for dictation.".to_owned(),
                    };
                    Some(BeanBalloonNotice {
                        title: "Anker Recording Bean Ready",
                        body,
                    })
                } else {
                    None
                }
            }
            BeanPhaseTag::AwaitingCaseButton => {
                if self.notice_state != NoticeTrackerState::PromptedCaseButton {
                    self.notice_state = NoticeTrackerState::PromptedCaseButton;
                    Some(BeanBalloonNotice {
                        title: "Confirm Anker Bean Pairing",
                        body: "Press the Soundcore Work case button to confirm pairing.".to_owned(),
                    })
                } else {
                    None
                }
            }
            BeanPhaseTag::AuthLocked => {
                if self.notice_state != NoticeTrackerState::PromptedAuthLocked {
                    self.notice_state = NoticeTrackerState::PromptedAuthLocked;
                    Some(BeanBalloonNotice {
                        title: "Anker Bean Locked",
                        body: "Copy d3200-auth.json to clipboard and choose Import Bean Key JSON from Clipboard.".to_owned(),
                    })
                } else {
                    None
                }
            }
            BeanPhaseTag::Unpaired
            | BeanPhaseTag::Scanning
            | BeanPhaseTag::Connecting
            | BeanPhaseTag::Handshaking => {
                self.notice_state = NoticeTrackerState::Disconnected;
                None
            }
        }
    }
}

fn flush_transport_cmds<T: WinBleTransport>(controller: &mut BeanController, transport: &mut T) {
    while let Some(cmd) = controller.poll_transport_cmd() {
        transport.send_cmd(cmd);
    }
}

#[cfg(windows)]
pub mod win32_app {
    use super::*;
    use crate::ble_winrt::WinRtBleGattAdapter;
    use crate::context_inject_win32::win32_runtime::{
        Win32ContextProvider, WindowsThreeTierInjector,
    };
    use crate::hook_win32::win32_hook::{set_hook_session_active, Win32GlobalKeyboardHook};
    use crate::hook_win32::{TriggerAction, TriggerGestureTracker};
    use crate::hud_win32::win32_window::{enable_per_monitor_dpi_v2, Win32CapsuleWindow};
    use crate::ipc_protocol::win32_pipe::{current_windows_session_id, TsfNamedPipeServer};
    use crate::ipc_protocol::{TsfServerState, TsfToDaemonMsg, MOD_ALT, MOD_CTRL, MOD_SHIFT};
    use crate::tokens_win32::Win32Tokens;
    use crate::tray_win32::win32_tray::{
        query_windows_theme_preferences, Win32TrayController, WM_TRAY_CALLBACK,
    };
    use crate::tray_win32::{TrayAction, TrayBeanMenuState};
    use crate::win32_abi::*;
    use core::mem::{size_of, zeroed};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use voxflow_audio::AudioCaptureEngine;
    use voxflow_bean::BeanPairingStore;
    use voxflow_core::{
        CommitObservation, HudViewModel, OrchestratorObserver, TriggerMode, VoxOrchestrator,
        VoxSessionState,
    };
    use voxflow_types::{AppContextProfile, VoxError};

    const DAEMON_HOST_CLASS: &str = "VoxFlowWin32DaemonMessageHost";
    const TIMER_ID_TICK: usize = 1;
    const TICK_INTERVAL_MS: UINT = 16;

    static PENDING_TRAY_MESSAGE: AtomicU32 = AtomicU32::new(0);
    static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);

    /// Attaches to the parent PowerShell / `cmd.exe` console when CLI arguments are supplied
    /// under `#![windows_subsystem = "windows"]`.
    pub fn attach_parent_console_if_present() {
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }

    pub fn windows_session_id() -> u32 {
        current_windows_session_id()
    }

    /// Loads `voxflow_tsf.dll` located alongside `voxflow-windows.exe` and invokes
    /// `DllRegisterServer` or `DllUnregisterServer` directly without spawning modal `regsvr32` dialogs.
    pub fn register_or_unregister_tsf_ime(register: bool) -> VoxResult<PathBuf> {
        let exe_path = env::current_exe().map_err(|e| VoxError::InvalidValue {
            field: "current_exe",
            reason: e.to_string(),
        })?;
        let dll_path = exe_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("voxflow_tsf.dll");
        if !dll_path.exists() {
            return Err(VoxError::InvalidValue {
                field: "voxflow_tsf.dll",
                reason: format!("DLL not found at {}", dll_path.display()),
            });
        }

        let wide_dll = to_wide_nul(&dll_path.to_string_lossy());
        unsafe {
            let hmod = LoadLibraryW(wide_dll.as_ptr());
            if hmod.is_null() {
                return Err(VoxError::InvalidValue {
                    field: "LoadLibraryW",
                    reason: format!(
                        "failed loading {} (Win32 error {})",
                        dll_path.display(),
                        GetLastError()
                    ),
                });
            }

            let symbol: &[u8] = if register {
                b"DllRegisterServer\0"
            } else {
                b"DllUnregisterServer\0"
            };
            let proc_opt = GetProcAddress(hmod, symbol.as_ptr());
            let Some(raw_fn) = proc_opt else {
                let _ = FreeLibrary(hmod);
                return Err(VoxError::InvalidValue {
                    field: "GetProcAddress",
                    reason: "TSF registration export missing".to_owned(),
                });
            };

            let entry: unsafe extern "system" fn() -> HRESULT = core::mem::transmute(raw_fn);
            let hr = entry();
            let _ = FreeLibrary(hmod);
            if hr < 0 {
                return Err(VoxError::InvalidValue {
                    field: if register {
                        "DllRegisterServer"
                    } else {
                        "DllUnregisterServer"
                    },
                    reason: format!("HRESULT 0x{:08X}", hr as u32),
                });
            }
        }
        Ok(dll_path)
    }

    struct Win32ObserverSink {
        latest_hud: Arc<Mutex<Option<HudViewModel>>>,
        undo_injector: WindowsThreeTierInjector,
    }

    impl OrchestratorObserver for Win32ObserverSink {
        fn on_hud_update(&mut self, snapshot: &HudViewModel) {
            if let Ok(mut guard) = self.latest_hud.lock() {
                *guard = Some(snapshot.clone());
            }
        }

        fn on_replace_last_commit(&mut self, old_text: &str, new_text: &str) -> VoxResult<()> {
            self.undo_injector.replace_last_commit(old_text, new_text)
        }

        fn on_clipboard_fallback(&mut self, text: &str) -> VoxResult<()> {
            self.undo_injector.copy_to_clipboard_direct(text)
        }

        fn on_commit_observation(&mut self, _observation: &CommitObservation) {}
    }

    /// Launches the resident Windows 10/11 VoxFlow daemon, TSF Named Pipe server, `WH_KEYBOARD_LL`
    /// hook, WASAPI 16 kHz pre-roll capture, non-activating Acrylic HUD capsule, and system tray.
    pub fn run_windows_daemon() -> VoxResult<()> {
        enable_per_monitor_dpi_v2();
        let tokens = Win32Tokens::load_embedded();
        let data_dir = resolve_voxflow_data_dir();
        let lexicon_path = resolve_lexicon_json_path();
        let mut lexicon = load_or_default_lexicon(&lexicon_path);

        let caps = HardwareCapabilities::probe()?;
        let profile = RuntimeProfile::auto_select(&caps);
        let (vad_opt, asr_opt) = try_load_ncnn_engines(&profile, &lexicon);

        let audio = AudioCaptureEngine::open_default_or_mock(Millis::new(600))?;
        let tsf_state = Arc::new(Mutex::new(TsfServerState::default()));
        let active_profile = Arc::new(Mutex::new(AppContextProfile::ProseDocument));

        let (tsf_tx, tsf_rx) = mpsc::channel::<(u64, TsfToDaemonMsg)>();
        let pipe_server = TsfNamedPipeServer::spawn(Arc::clone(&tsf_state), tsf_tx);

        let latest_hud: Arc<Mutex<Option<HudViewModel>>> = Arc::new(Mutex::new(None));
        let ctx_provider =
            Win32ContextProvider::new(Arc::clone(&tsf_state), Arc::clone(&active_profile));
        let injector =
            WindowsThreeTierInjector::new(Arc::clone(&tsf_state), Arc::clone(&active_profile));
        let undo_injector =
            WindowsThreeTierInjector::new(Arc::clone(&tsf_state), Arc::clone(&active_profile));

        let mut builder = VoxOrchestrator::builder()
            .sample_rate(SampleRateHz::PCM_16KHZ)
            .pre_roll_window(Millis::new(600))
            .polish_backend(Box::new(voxflow_asr::build_local_polish_engine(&profile)))
            .context_provider(Box::new(ctx_provider))
            .text_injector(Box::new(injector))
            .observer(Box::new(Win32ObserverSink {
                latest_hud: Arc::clone(&latest_hud),
                undo_injector,
            }));
        if let Some(vad) = vad_opt {
            builder = builder.vad_engine(Box::new(vad));
        }
        if let Some(asr) = asr_opt {
            builder = builder.speech_engine(Box::new(asr));
        }
        let mut orchestrator = builder.build();
        if !lexicon.entries().is_empty() {
            let _ = orchestrator.set_lexicon(lexicon.entries().to_vec());
        }

        let host_hwnd = create_daemon_message_window().map_err(|detail| VoxError::InvalidValue {
            field: "daemon_hwnd",
            reason: detail,
        })?;
        let mut theme = query_windows_theme_preferences();
        let mut capsule = Win32CapsuleWindow::create(tokens.clone()).map_err(|detail| {
            VoxError::InvalidValue {
                field: "capsule_hwnd",
                reason: detail,
            }
        })?;
        let mut tray = Win32TrayController::create(host_hwnd, tokens, theme).map_err(|detail| {
            VoxError::InvalidValue {
                field: "tray_icon",
                reason: detail,
            }
        })?;
        tray.maybe_show_first_launch_welcome(&data_dir);

        let bean_store = BeanPairingStore::in_dir(&data_dir);
        let bean_ctrl = match BeanController::try_new(bean_store.clone()) {
            Ok(ctrl) => ctrl,
            Err(_) => {
                let _ = bean_store.clear();
                BeanController::try_new(bean_store)?
            }
        };
        let mut bean_runtime = BeanDaemonCoordinator::new(bean_ctrl, WinRtBleGattAdapter::spawn());
        let mut was_bypassing_wasapi = bean_runtime.controller().is_ready_for_capture();

        let (_kbd_hook, hook_rx) =
            Win32GlobalKeyboardHook::spawn().map_err(|detail| VoxError::InvalidValue {
                field: "WH_KEYBOARD_LL",
                reason: detail,
            })?;

        let mut gesture = TriggerGestureTracker::new();
        let mut pcm_scratch = vec![0.0_f32; 1_600];
        let mut tick_counter: u32 = 0;

        unsafe {
            let _ = SetTimer(host_hwnd, TIMER_ID_TICK, TICK_INTERVAL_MS, core::ptr::null());
        }

        let mut msg: MSG = unsafe { zeroed() };
        while !QUIT_REQUESTED.load(Ordering::Acquire) {
            let has_msg = unsafe { GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) };
            if has_msg <= 0 {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }

            let now_ms = Millis::new(unsafe { GetTickCount64() });
            let bean_ready = bean_runtime.controller().is_ready_for_capture();

            while let Ok(sample) = hook_rx.try_recv() {
                let (is_active, is_latched) = session_activity_flags(orchestrator.state());
                if let Some(action) = gesture.on_key_transition(
                    sample.vk,
                    sample.is_down,
                    Millis::new(sample.tick_ms),
                    is_active,
                    is_latched,
                ) {
                    apply_trigger_action(&mut orchestrator, &audio, bean_ready, action);
                }
            }

            while let Ok((_cid, tsf_msg)) = tsf_rx.try_recv() {
                match tsf_msg {
                    TsfToDaemonMsg::KeyEvent {
                        vk,
                        modifiers,
                        is_down,
                    } => {
                        if is_down
                            && vk == b'Z' as u16
                            && (modifiers & MOD_CTRL) != 0
                            && (modifiers & (MOD_ALT | MOD_SHIFT)) == 0
                        {
                            let _ = orchestrator.undo(now_ms);
                        } else {
                            let (is_active, is_latched) =
                                session_activity_flags(orchestrator.state());
                            if let Some(action) = gesture.on_key_transition(
                                vk,
                                is_down,
                                now_ms,
                                is_active,
                                is_latched,
                            ) {
                                apply_trigger_action(&mut orchestrator, &audio, bean_ready, action);
                            }
                        }
                    }
                    TsfToDaemonMsg::ObserveEdit { edited_surrounding } => {
                        let _ = orchestrator.observe_surrounding_edit(now_ms, edited_surrounding);
                    }
                    _ => {}
                }
            }

            let tray_ev = PENDING_TRAY_MESSAGE.swap(0, Ordering::AcqRel);
            if tray_ev == WM_RBUTTONUP || tray_ev == WM_CONTEXTMENU {
                let hf_on = matches!(
                    orchestrator.state(),
                    VoxSessionState::Capturing {
                        mode: TriggerMode::HandsFreeLocked,
                        ..
                    }
                );
                let bean_snap = bean_runtime.controller().status_snapshot();
                let bean_menu = TrayBeanMenuState {
                    phase: bean_snap.phase,
                    battery_pct: bean_snap.bean_battery_pct,
                    case_battery_pct: bean_snap.case_battery_pct,
                    hot_mic_standby: bean_snap.hot_mic_standby,
                    status_line: &bean_snap.status_text,
                };
                if let Some(choice) = tray.show_context_menu(
                    hf_on,
                    orchestrator.recent_history().len(),
                    lexicon.entries().len(),
                    &bean_menu,
                ) {
                    match choice {
                        TrayAction::ToggleHandsFree => {
                            if hf_on {
                                let _ = orchestrator.cancel(now_ms);
                            } else {
                                if !bean_runtime.controller().is_ready_for_capture() {
                                    audio.front_end().arm_capture();
                                }
                                let _ = orchestrator.trigger_down_auto(now_ms);
                                let _ = orchestrator.trigger_double_tap(now_ms);
                            }
                        }
                        TrayAction::ShowSummaryToast => {
                            let body = format!(
                                "Recent transcripts: {} | Learned dictionary terms: {}",
                                orchestrator.recent_history().len(),
                                lexicon.entries().len()
                            );
                            tray.show_balloon_notice("VoxFlow Session Summary", &body);
                        }
                        TrayAction::PairOrUnpairBean => {
                            match bean_runtime.handle_pair_or_unpair_action(now_ms) {
                                Ok(Some(notice)) => {
                                    tray.show_balloon_notice(notice.title, &notice.body);
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    tray.show_balloon_notice("Anker Bean Pairing Error", &err.to_string());
                                }
                            }
                        }
                        TrayAction::ToggleBeanHotMic => {
                            match bean_runtime.handle_toggle_hot_mic(now_ms) {
                                Ok(enabled) => {
                                    let body = if enabled {
                                        "Clamshell Hot-Mic standby enabled for 0 ms pre-roll capture."
                                    } else {
                                        "Clamshell Hot-Mic standby disabled."
                                    };
                                    tray.show_balloon_notice("Anker Recording Bean", body);
                                }
                                Err(err) => {
                                    tray.show_balloon_notice("Anker Recording Bean", &err.to_string());
                                }
                            }
                        }
                        TrayAction::ImportBeanKeyFromClipboard => {
                            match read_plain_unicode_clipboard() {
                                Ok(json_text) => {
                                    match bean_runtime.handle_import_credentials_json(&json_text, now_ms) {
                                        Ok(()) => {
                                            tray.show_balloon_notice(
                                                "Anker Bean Key Imported",
                                                "Authenticating with Anker Soundcore Work.",
                                            );
                                        }
                                        Err(err) => {
                                            tray.show_balloon_notice(
                                                "Invalid Bean Key JSON",
                                                &err.to_string(),
                                            );
                                        }
                                    }
                                }
                                Err(detail) => {
                                    tray.show_balloon_notice("Clipboard Read Failed", &detail);
                                }
                            }
                        }
                        TrayAction::Quit => {
                            QUIT_REQUESTED.store(true, Ordering::Release);
                        }
                    }
                }
            } else if tray_ev == WM_LBUTTONDBLCLK {
                if !bean_runtime.controller().is_ready_for_capture() {
                    audio.front_end().arm_capture();
                }
                let _ = orchestrator.trigger_down_auto(now_ms);
                let _ = orchestrator.trigger_double_tap(now_ms);
            }

            let host_wants_bean_capture = orchestrator.is_mic_active();
            let bean_tick =
                bean_runtime.tick(&mut orchestrator, host_wants_bean_capture, now_ms);
            if let Some(notice) = bean_tick.balloon_notice {
                tray.show_balloon_notice(notice.title, &notice.body);
            }

            if bean_tick.bypass_local_wasapi {
                while audio.front_end().ring.pop_samples(&mut pcm_scratch) > 0 {}
            } else {
                if was_bypassing_wasapi && orchestrator.is_mic_active() {
                    audio.front_end().arm_capture();
                }
                if audio.front_end().is_device_lost() && orchestrator.is_mic_active() {
                    let _ = orchestrator.mic_disconnected(now_ms);
                }

                loop {
                    let popped = audio.front_end().ring.pop_samples(&mut pcm_scratch);
                    if popped == 0 {
                        break;
                    }
                    let _ = orchestrator.push_audio(
                        &pcm_scratch[..popped],
                        SampleRateHz::PCM_16KHZ,
                        now_ms,
                    );
                }

                if orchestrator.is_mic_active() {
                    let bars = audio
                        .front_end()
                        .step_waveform_bars((TICK_INTERVAL_MS as f32) / 1_000.0);
                    orchestrator.set_custom_meter_bars(Some(bars));
                }
            }
            was_bypassing_wasapi = bean_tick.bypass_local_wasapi;
            let _ = orchestrator.tick_timer(now_ms);

            while let Some(obs) = orchestrator.pop_observation() {
                if let Some(_promoted) = lexicon.observe_commit_edit(&obs) {
                    let _ = lexicon.save_atomic(&lexicon_path);
                    let _ = orchestrator.set_lexicon(lexicon.entries().to_vec());
                }
            }

            let (is_active, _) = session_activity_flags(orchestrator.state());
            set_hook_session_active(is_active);

            tick_counter = tick_counter.wrapping_add(1);
            if tick_counter % 60 == 0 {
                theme = query_windows_theme_preferences();
            }

            let caret_hint = tsf_state.lock().ok().map(|st| st.active_caret_rect);
            let vm = if let Ok(mut g) = latest_hud.lock() {
                g.take().unwrap_or_else(|| orchestrator.hud_snapshot(now_ms))
            } else {
                orchestrator.hud_snapshot(now_ms)
            };
            capsule.present(&vm, theme, caret_hint);
            tray.update_state(vm.signal, theme);
        }

        pipe_server.request_stop();
        unsafe {
            let _ = KillTimer(host_hwnd, TIMER_ID_TICK);
            let _ = DestroyWindow(host_hwnd);
        }
        Ok(())
    }

    fn session_activity_flags(state: &VoxSessionState) -> (bool, bool) {
        match state {
            VoxSessionState::Capturing { mode, .. } => (
                true,
                matches!(mode, TriggerMode::ToggleToTalk | TriggerMode::HandsFreeLocked),
            ),
            VoxSessionState::Polishing { .. } | VoxSessionState::Injecting { .. } => (true, false),
            VoxSessionState::Idle
            | VoxSessionState::CommittedWatch { .. }
            | VoxSessionState::Notice { .. } => (false, false),
        }
    }

    fn apply_trigger_action(
        orchestrator: &mut VoxOrchestrator,
        audio: &AudioCaptureEngine,
        bean_capturing_ready: bool,
        action: TriggerAction,
    ) {
        match action {
            TriggerAction::TriggerDown { at } => {
                if !bean_capturing_ready {
                    audio.front_end().arm_capture();
                }
                let _ = orchestrator.trigger_down_auto(at);
            }
            TriggerAction::TriggerUp { at } => {
                let _ = orchestrator.trigger_up(at);
            }
            TriggerAction::DoubleTapHandsFree { at } => {
                let _ = orchestrator.trigger_double_tap(at);
            }
            TriggerAction::CancelEscape { at } => {
                let _ = orchestrator.cancel(at);
            }
            TriggerAction::CommitEnter { at } => {
                let _ = orchestrator.enter_pressed(at);
            }
        }
    }

    fn read_plain_unicode_clipboard() -> Result<String, String> {
        unsafe {
            let mut opened = false;
            for _ in 0..8 {
                if OpenClipboard(core::ptr::null_mut()) != FALSE {
                    opened = true;
                    break;
                }
                Sleep(8);
            }
            if !opened {
                return Err("Clipboard is busy in another application.".to_owned());
            }

            let hdata = GetClipboardData(CF_UNICODETEXT);
            if hdata.is_null() {
                let _ = CloseClipboard();
                return Err("Clipboard does not contain UTF-16 text.".to_owned());
            }

            let byte_len = GlobalSize(hdata);
            if byte_len < size_of::<u16>() || byte_len > 1_048_576 {
                let _ = CloseClipboard();
                return Err("Clipboard text payload is empty or exceeds 1 MiB.".to_owned());
            }

            let raw_ptr = GlobalLock(hdata);
            if raw_ptr.is_null() {
                let _ = CloseClipboard();
                return Err("GlobalLock failed while reading clipboard.".to_owned());
            }

            let u16_units = core::slice::from_raw_parts(
                raw_ptr.cast::<u16>(),
                byte_len / size_of::<u16>(),
            );
            let text = from_wide_slice(u16_units);
            let _ = GlobalUnlock(hdata);
            let _ = CloseClipboard();

            if text.trim().is_empty() {
                Err("Clipboard text is empty.".to_owned())
            } else {
                Ok(text)
            }
        }
    }

    fn create_daemon_message_window() -> Result<HWND, String> {
        unsafe {
            let class_wide = to_wide_nul(DAEMON_HOST_CLASS);
            let hinst = GetModuleHandleW(core::ptr::null());
            let wc = WNDCLASSEXW {
                cb_size: size_of::<WNDCLASSEXW>() as UINT,
                style: 0,
                lpfn_wnd_proc: Some(daemon_host_wnd_proc),
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: hinst,
                h_icon: core::ptr::null_mut(),
                h_cursor: core::ptr::null_mut(),
                hbr_background: core::ptr::null_mut(),
                lpsz_menu_name: core::ptr::null(),
                lpsz_class_name: class_wide.as_ptr(),
                h_icon_sm: core::ptr::null_mut(),
            };
            let _ = RegisterClassExW(&wc);
            let title_wide = to_wide_nul("VoxFlowDaemonHost");
            let hwnd = CreateWindowExW(
                0,
                class_wide.as_ptr(),
                title_wide.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                hinst,
                core::ptr::null_mut(),
            );
            if hwnd.is_null() {
                Err("CreateWindowExW failed for daemon message host".to_owned())
            } else {
                Ok(hwnd)
            }
        }
    }

    unsafe extern "system" fn daemon_host_wnd_proc(
        hwnd: HWND,
        msg: UINT,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY_CALLBACK => {
                let ev = (l_param as u32) & 0xFFFF;
                if matches!(ev, WM_RBUTTONUP | WM_CONTEXTMENU | WM_LBUTTONDBLCLK) {
                    PENDING_TRAY_MESSAGE.store(ev, Ordering::Release);
                }
                0
            }
            WM_TIMER => 0,
            WM_CLOSE | WM_DESTROY => {
                QUIT_REQUESTED.store(true, Ordering::Release);
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w_param, l_param),
        }
    }
}
