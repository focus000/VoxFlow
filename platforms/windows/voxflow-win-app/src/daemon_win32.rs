use std::env;
use std::path::{Path, PathBuf};

use serde::Serialize;
use voxflow_asr::{NcnnSileroVad, NcnnSpeechEngine};
use voxflow_audio::{read_wav_16khz_mono, VoxtConditioningChain};
use voxflow_ctx::classify_context;
use voxflow_dict::UserLexicon;
use voxflow_hw::{
    HardwareCapabilities, HardwareCapabilitiesExt, ModelBundlePaths, RuntimeProfile,
    RuntimeProfileExt,
};
use voxflow_types::{
    Millis, PolishBackend, PolishRequest, RawTranscript, SampleRateHz, SessionId, SpeechEngine,
    SurroundingContext, VoxResult,
};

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

#[cfg(windows)]
pub mod win32_app {
    use super::*;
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
    use crate::tray_win32::TrayAction;
    use crate::win32_abi::*;
    use core::mem::{size_of, zeroed};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use voxflow_audio::AudioCaptureEngine;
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

            while let Ok(sample) = hook_rx.try_recv() {
                let (is_active, is_latched) = session_activity_flags(orchestrator.state());
                if let Some(action) = gesture.on_key_transition(
                    sample.vk,
                    sample.is_down,
                    Millis::new(sample.tick_ms),
                    is_active,
                    is_latched,
                ) {
                    apply_trigger_action(&mut orchestrator, &audio, action);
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
                                apply_trigger_action(&mut orchestrator, &audio, action);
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
                if let Some(choice) = tray.show_context_menu(
                    hf_on,
                    orchestrator.recent_history().len(),
                    lexicon.entries().len(),
                ) {
                    match choice {
                        TrayAction::ToggleHandsFree => {
                            if hf_on {
                                let _ = orchestrator.cancel(now_ms);
                            } else {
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
                        TrayAction::Quit => {
                            QUIT_REQUESTED.store(true, Ordering::Release);
                        }
                    }
                }
            } else if tray_ev == WM_LBUTTONDBLCLK {
                let _ = orchestrator.trigger_down_auto(now_ms);
                let _ = orchestrator.trigger_double_tap(now_ms);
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
        action: TriggerAction,
    ) {
        match action {
            TriggerAction::TriggerDown { at } => {
                audio.front_end().arm_capture();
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
