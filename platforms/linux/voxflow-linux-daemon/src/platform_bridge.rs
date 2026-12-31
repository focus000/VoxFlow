use core::ffi::c_char;

use serde::{Deserialize, Serialize};
use voxflow_core::{
    truncate_utf8_grapheme_safe, HudContextBadge, HudViewModel, PolishTierUsed, TriggerMode,
    VoxError, VoxResult, VoxSessionState,
};
use voxflow_ffi::{
    VfHudSnapshot, VF_BEAN_FIRMWARE_UTF8_CAP, VF_BEAN_MAC_UTF8_CAP, VF_BEAN_STATUS_UTF8_CAP,
    VF_CONTEXT_CHAT_MESSAGING, VF_CONTEXT_CODE_IDE, VF_CONTEXT_EMAIL, VF_CONTEXT_PROSE_DOCUMENT,
    VF_CONTEXT_SELECTED_TEXT_COMMAND, VF_CONTEXT_TERMINAL_CLI, VF_HUD_GHOST_BUF_CAP,
    VF_HUD_LABEL_BUF_CAP, VF_STATE_CAPTURING, VF_STATE_COMMITTED_WATCH, VF_STATE_IDLE,
    VF_STATE_INJECTING, VF_STATE_NOTICE, VF_STATE_POLISHING, VF_TRIGGER_HANDS_FREE_LOCKED,
    VF_TRIGGER_PUSH_TO_TALK, VF_TRIGGER_TOGGLE_TO_TALK,
};
#[cfg(target_os = "linux")]
use voxflow_ffi::VF_OK;
use voxflow_types::{
    AsrModelSelection, AudioCaptureSourceKind, BeanPhaseTag, PipelineOverrideConfig,
    QwenBackendSelection, QwenPolishMode,
};

use crate::debug_inspector::{DebugCaptureRecord, DownloadableModelBundle};
use crate::ipc::BeanStatusSummary;

pub const VF_LINUX_HUD_NONE: u32 = 0;
pub const VF_LINUX_HUD_WAYLAND_LAYER_SHELL: u32 = 1;
pub const VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND: u32 = 2;
pub const VF_LINUX_HUD_X11_OVERRIDE_REDIRECT: u32 = 3;

pub const VF_LINUX_TRAY_ACTION_NONE: u32 = 0;
pub const VF_LINUX_TRAY_ACTION_PAIR_BEAN: u32 = 1;
pub const VF_LINUX_TRAY_ACTION_TOGGLE_BEAN_HOT_MIC: u32 = 2;
pub const VF_LINUX_TRAY_ACTION_UNPAIR_BEAN: u32 = 3;
pub const VF_LINUX_TRAY_ACTION_TOGGLE_DICTATION: u32 = 4;
pub const VF_LINUX_TRAY_ACTION_OPEN_DEBUG: u32 = 5;
pub const VF_LINUX_TRAY_ACTION_CYCLE_QWEN: u32 = 6;
pub const VF_LINUX_TRAY_ACTION_SET_ASR_AUTO: u32 = 7;
pub const VF_LINUX_TRAY_ACTION_SET_ASR_SENSE_VOICE: u32 = 8;
pub const VF_LINUX_TRAY_ACTION_SET_ASR_ZIPFORMER: u32 = 9;
pub const VF_LINUX_TRAY_ACTION_SET_QWEN_AUTO: u32 = 10;
pub const VF_LINUX_TRAY_ACTION_SET_QWEN_FORCE_ON: u32 = 11;
pub const VF_LINUX_TRAY_ACTION_SET_QWEN_OFF: u32 = 12;
pub const VF_LINUX_TRAY_ACTION_SET_QWEN_BYPASS: u32 = 13;
pub const VF_LINUX_TRAY_ACTION_CLEAR_DEBUG_HISTORY: u32 = 14;
pub const VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_0_6B: u32 = 15;
pub const VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_1_7B: u32 = 16;
pub const VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_AUTO: u32 = 17;
pub const VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_0_6B: u32 = 18;
pub const VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_2B: u32 = 19;
pub const VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_4B: u32 = 20;
pub const VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_0_6B: u32 = 21;
pub const VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_1_7B: u32 = 22;
pub const VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN35_2B: u32 = 23;
pub const VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN35_4B: u32 = 24;

pub const VF_LINUX_PARETO_DL_BIT_ASR_0_6B: u32 = 1 << 0;
pub const VF_LINUX_PARETO_DL_BIT_ASR_1_7B: u32 = 1 << 1;
pub const VF_LINUX_PARETO_DL_BIT_QWEN_2B: u32 = 1 << 2;
pub const VF_LINUX_PARETO_DL_BIT_QWEN_4B: u32 = 1 << 3;

pub const VF_LINUX_INSPECTOR_CMD_NONE: u32 = 0;
pub const VF_LINUX_INSPECTOR_CMD_RUN_EVAL: u32 = 1;
pub const VF_LINUX_INSPECTOR_CMD_SAVE_FEEDBACK: u32 = 2;
pub const VF_LINUX_INSPECTOR_CMD_UPLOAD_HF: u32 = 3;

pub const VF_LINUX_DEBUG_VERSION_CAP: usize = 32;
pub const VF_LINUX_DEBUG_HARDWARE_CAP: usize = 160;
pub const VF_LINUX_DEBUG_SESSION_CAP: usize = 64;
pub const VF_LINUX_DEBUG_AUDIO_CAP: usize = 96;
pub const VF_LINUX_DEBUG_APP_CAP: usize = 96;
pub const VF_LINUX_DEBUG_TEXT_CAP: usize = 512;
pub const VF_LINUX_DEBUG_PATH_CAP: usize = 512;
pub const VF_LINUX_DEBUG_MAX_ROWS: usize = 20;
pub const VF_LINUX_DEBUG_MAX_EVAL_CELLS: usize = 16;

/// User action clicked inside the `StatusNotifierItem` GTK system-tray popup menu or GTK3 Debug Inspector window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxTrayAction {
    PairBean,
    ToggleBeanHotMic,
    UnpairBean,
    ToggleDictation,
    OpenDebugInspector,
    CycleQwenMode,
    SetAsrModel(AsrModelSelection),
    SetQwenMode(QwenPolishMode),
    SetQwenBackend(QwenBackendSelection),
    DownloadModel(DownloadableModelBundle),
    ClearDebugHistory,
}

impl LinuxTrayAction {
    pub const fn from_tag(tag: u32) -> Option<Self> {
        match tag {
            VF_LINUX_TRAY_ACTION_PAIR_BEAN => Some(Self::PairBean),
            VF_LINUX_TRAY_ACTION_TOGGLE_BEAN_HOT_MIC => Some(Self::ToggleBeanHotMic),
            VF_LINUX_TRAY_ACTION_UNPAIR_BEAN => Some(Self::UnpairBean),
            VF_LINUX_TRAY_ACTION_TOGGLE_DICTATION => Some(Self::ToggleDictation),
            VF_LINUX_TRAY_ACTION_OPEN_DEBUG => Some(Self::OpenDebugInspector),
            VF_LINUX_TRAY_ACTION_CYCLE_QWEN => Some(Self::CycleQwenMode),
            VF_LINUX_TRAY_ACTION_SET_ASR_AUTO => Some(Self::SetAsrModel(AsrModelSelection::Auto)),
            VF_LINUX_TRAY_ACTION_SET_ASR_SENSE_VOICE => {
                Some(Self::SetAsrModel(AsrModelSelection::NcnnSenseVoiceInt8))
            }
            VF_LINUX_TRAY_ACTION_SET_ASR_ZIPFORMER => {
                Some(Self::SetAsrModel(AsrModelSelection::NcnnZipformerBilingual))
            }
            VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_0_6B => {
                Some(Self::SetAsrModel(AsrModelSelection::NcnnQwen3Asr0_6bInt8))
            }
            VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_1_7B => {
                Some(Self::SetAsrModel(AsrModelSelection::NcnnQwen3Asr1_7bInt8))
            }
            VF_LINUX_TRAY_ACTION_SET_QWEN_AUTO => Some(Self::SetQwenMode(QwenPolishMode::Auto)),
            VF_LINUX_TRAY_ACTION_SET_QWEN_FORCE_ON => {
                Some(Self::SetQwenMode(QwenPolishMode::ForceOn))
            }
            VF_LINUX_TRAY_ACTION_SET_QWEN_OFF => {
                Some(Self::SetQwenMode(QwenPolishMode::OffDeterministicOnly))
            }
            VF_LINUX_TRAY_ACTION_SET_QWEN_BYPASS => {
                Some(Self::SetQwenMode(QwenPolishMode::BypassRaw))
            }
            VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_AUTO => {
                Some(Self::SetQwenBackend(QwenBackendSelection::Auto))
            }
            VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_0_6B => {
                Some(Self::SetQwenBackend(QwenBackendSelection::NcnnQwenInt8))
            }
            VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_2B => {
                Some(Self::SetQwenBackend(QwenBackendSelection::NcnnQwen35_2bInt8))
            }
            VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_4B => {
                Some(Self::SetQwenBackend(QwenBackendSelection::NcnnQwen35_4bInt8))
            }
            VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_0_6B => {
                Some(Self::DownloadModel(DownloadableModelBundle::Qwen3Asr0_6bInt8))
            }
            VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_1_7B => {
                Some(Self::DownloadModel(DownloadableModelBundle::Qwen3Asr1_7bInt8))
            }
            VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN35_2B => {
                Some(Self::DownloadModel(DownloadableModelBundle::Qwen35_2bInt8))
            }
            VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN35_4B => {
                Some(Self::DownloadModel(DownloadableModelBundle::Qwen35_4bInt8))
            }
            VF_LINUX_TRAY_ACTION_CLEAR_DEBUG_HISTORY => Some(Self::ClearDebugHistory),
            _ => None,
        }
    }
}

/// Structured command emitted by the GTK3 Debug Inspector evaluation and feedback bars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinuxInspectorCommand {
    RunMultiModelEval {
        utterance_id: u64,
        expected_transcript: String,
        magpie_url: String,
        magpie_models: String,
    },
    SaveFeedbackCase {
        utterance_id: u64,
        expected_transcript: String,
        error_tags: String,
        include_app_context: bool,
        upload_hf: bool,
        hf_repo: String,
    },
}

/// C99-compatible command payload popped from the GTK3 Debug Inspector queue.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VfLinuxDebugInspectorCommand {
    pub cmd_tag: u32,
    pub utterance_id: u64,
    pub include_app_context: bool,
    pub expected_utf8: [c_char; VF_LINUX_DEBUG_TEXT_CAP],
    pub magpie_url_utf8: [c_char; VF_LINUX_DEBUG_PATH_CAP],
    pub magpie_models_utf8: [c_char; VF_LINUX_DEBUG_TEXT_CAP],
    pub error_tags_utf8: [c_char; VF_LINUX_DEBUG_APP_CAP],
    pub hf_repo_utf8: [c_char; VF_LINUX_DEBUG_APP_CAP],
}

impl Default for VfLinuxDebugInspectorCommand {
    fn default() -> Self {
        Self {
            cmd_tag: VF_LINUX_INSPECTOR_CMD_NONE,
            utterance_id: 0,
            include_app_context: false,
            expected_utf8: [0; VF_LINUX_DEBUG_TEXT_CAP],
            magpie_url_utf8: [0; VF_LINUX_DEBUG_PATH_CAP],
            magpie_models_utf8: [0; VF_LINUX_DEBUG_TEXT_CAP],
            error_tags_utf8: [0; VF_LINUX_DEBUG_APP_CAP],
            hf_repo_utf8: [0; VF_LINUX_DEBUG_APP_CAP],
        }
    }
}

impl VfLinuxDebugInspectorCommand {
    /// Converts a raw C99 inspector command struct into a validated [`LinuxInspectorCommand`].
    pub fn into_domain(self) -> Option<LinuxInspectorCommand> {
        if self.utterance_id == 0 {
            return None;
        }
        let expected_transcript = read_fixed_c_buf(&self.expected_utf8);
        let magpie_url = read_fixed_c_buf(&self.magpie_url_utf8);
        let magpie_models = read_fixed_c_buf(&self.magpie_models_utf8);
        let error_tags = read_fixed_c_buf(&self.error_tags_utf8);
        let hf_repo = read_fixed_c_buf(&self.hf_repo_utf8);

        match self.cmd_tag {
            VF_LINUX_INSPECTOR_CMD_RUN_EVAL => Some(LinuxInspectorCommand::RunMultiModelEval {
                utterance_id: self.utterance_id,
                expected_transcript,
                magpie_url,
                magpie_models,
            }),
            VF_LINUX_INSPECTOR_CMD_SAVE_FEEDBACK => Some(LinuxInspectorCommand::SaveFeedbackCase {
                utterance_id: self.utterance_id,
                expected_transcript,
                error_tags,
                include_app_context: self.include_app_context,
                upload_hf: false,
                hf_repo,
            }),
            VF_LINUX_INSPECTOR_CMD_UPLOAD_HF => Some(LinuxInspectorCommand::SaveFeedbackCase {
                utterance_id: self.utterance_id,
                expected_transcript,
                error_tags,
                include_app_context: self.include_app_context,
                upload_hf: true,
                hf_repo,
            }),
            _ => None,
        }
    }
}

/// C99-compatible multi-model comparison cell rendered inside the GTK3 Debug Inspector results table.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VfLinuxDebugEvalCell {
    pub total_weight_bytes: u64,
    pub total_latency_ms: f64,
    pub accuracy_pct: f64,
    pub is_cloud_reference: bool,
    pub has_metrics: bool,
    pub zero_edit: bool,
    pub pipeline_utf8: [c_char; VF_LINUX_DEBUG_APP_CAP],
    pub transcript_utf8: [c_char; VF_LINUX_DEBUG_TEXT_CAP],
}

impl Default for VfLinuxDebugEvalCell {
    fn default() -> Self {
        Self {
            total_weight_bytes: 0,
            total_latency_ms: 0.0,
            accuracy_pct: 0.0,
            is_cloud_reference: false,
            has_metrics: false,
            zero_edit: false,
            pipeline_utf8: [0; VF_LINUX_DEBUG_APP_CAP],
            transcript_utf8: [0; VF_LINUX_DEBUG_TEXT_CAP],
        }
    }
}

/// Additional workbench metadata synced from the daemon into the GTK3 Debug Inspector.
#[derive(Debug, Clone, Default)]
pub struct InspectorWorkbenchSync {
    pub downloading_bundle_mask: u32,
    pub eval_busy: bool,
    pub feedback_busy: bool,
    pub magpie_url: String,
    pub magpie_models: String,
    pub hf_repo: String,
    pub status_message: String,
    pub default_chart_html_path: String,
}

/// C99-compatible live state snapshot pushed into the GTK3 Debug Inspector window.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VfLinuxDebugInspectorState {
    pub asr_model_tag: u32,
    pub qwen_mode_tag: u32,
    pub qwen_backend_tag: u32,
    pub installed_asr_mask: u32,
    pub installed_qwen_mask: u32,
    pub downloading_bundle_mask: u32,
    pub bean_phase_tag: u32,
    pub bean_battery_pct: i32,
    pub case_battery_pct: i32,
    pub rms_dbfs: f32,
    pub qwen_available: bool,
    pub secure_field_active: bool,
    pub bean_hot_mic_standby: bool,
    pub eval_busy: bool,
    pub feedback_busy: bool,
    pub version_utf8: [c_char; VF_LINUX_DEBUG_VERSION_CAP],
    pub hardware_utf8: [c_char; VF_LINUX_DEBUG_HARDWARE_CAP],
    pub session_state_utf8: [c_char; VF_LINUX_DEBUG_SESSION_CAP],
    pub audio_backend_utf8: [c_char; VF_LINUX_DEBUG_AUDIO_CAP],
    pub bean_mac_utf8: [c_char; VF_BEAN_MAC_UTF8_CAP],
    pub bean_firmware_utf8: [c_char; VF_BEAN_FIRMWARE_UTF8_CAP],
    pub bean_status_utf8: [c_char; VF_BEAN_STATUS_UTF8_CAP],
    pub magpie_url_utf8: [c_char; VF_LINUX_DEBUG_PATH_CAP],
    pub magpie_models_utf8: [c_char; VF_LINUX_DEBUG_TEXT_CAP],
    pub hf_repo_utf8: [c_char; VF_LINUX_DEBUG_APP_CAP],
    pub workbench_status_utf8: [c_char; VF_LINUX_DEBUG_TEXT_CAP],
    pub default_chart_html_utf8: [c_char; VF_LINUX_DEBUG_PATH_CAP],
}

impl Default for VfLinuxDebugInspectorState {
    fn default() -> Self {
        Self {
            asr_model_tag: 0,
            qwen_mode_tag: 0,
            qwen_backend_tag: 0,
            installed_asr_mask: 0,
            installed_qwen_mask: 0,
            downloading_bundle_mask: 0,
            bean_phase_tag: 0,
            bean_battery_pct: -1,
            case_battery_pct: -1,
            rms_dbfs: -96.0,
            qwen_available: false,
            secure_field_active: false,
            bean_hot_mic_standby: false,
            eval_busy: false,
            feedback_busy: false,
            version_utf8: [0; VF_LINUX_DEBUG_VERSION_CAP],
            hardware_utf8: [0; VF_LINUX_DEBUG_HARDWARE_CAP],
            session_state_utf8: [0; VF_LINUX_DEBUG_SESSION_CAP],
            audio_backend_utf8: [0; VF_LINUX_DEBUG_AUDIO_CAP],
            bean_mac_utf8: [0; VF_BEAN_MAC_UTF8_CAP],
            bean_firmware_utf8: [0; VF_BEAN_FIRMWARE_UTF8_CAP],
            bean_status_utf8: [0; VF_BEAN_STATUS_UTF8_CAP],
            magpie_url_utf8: [0; VF_LINUX_DEBUG_PATH_CAP],
            magpie_models_utf8: [0; VF_LINUX_DEBUG_TEXT_CAP],
            hf_repo_utf8: [0; VF_LINUX_DEBUG_APP_CAP],
            workbench_status_utf8: [0; VF_LINUX_DEBUG_TEXT_CAP],
            default_chart_html_utf8: [0; VF_LINUX_DEBUG_PATH_CAP],
        }
    }
}

/// C99-compatible recent utterance row rendered inside the GTK3 Debug Inspector `GtkTreeView`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VfLinuxDebugUtteranceRow {
    pub utterance_id: u64,
    pub duration_ms: u64,
    pub latency_ms: u64,
    pub source_tag: u32,
    pub asr_model_tag: u32,
    pub qwen_mode_tag: u32,
    pub qwen_backend_tag: u32,
    pub polish_tier_tag: u32,
    pub eval_cell_count: u32,
    pub rms_dbfs: f32,
    pub app_profile_utf8: [c_char; VF_LINUX_DEBUG_APP_CAP],
    pub raw_utf8: [c_char; VF_LINUX_DEBUG_TEXT_CAP],
    pub polished_utf8: [c_char; VF_LINUX_DEBUG_TEXT_CAP],
    pub wav_path_utf8: [c_char; VF_LINUX_DEBUG_PATH_CAP],
    pub expected_utf8: [c_char; VF_LINUX_DEBUG_TEXT_CAP],
    pub error_tags_utf8: [c_char; VF_LINUX_DEBUG_APP_CAP],
    pub saved_case_dir_utf8: [c_char; VF_LINUX_DEBUG_PATH_CAP],
    pub hf_dataset_url_utf8: [c_char; VF_LINUX_DEBUG_PATH_CAP],
    pub chart_html_path_utf8: [c_char; VF_LINUX_DEBUG_PATH_CAP],
    pub eval_cells: [VfLinuxDebugEvalCell; VF_LINUX_DEBUG_MAX_EVAL_CELLS],
}

impl Default for VfLinuxDebugUtteranceRow {
    fn default() -> Self {
        Self {
            utterance_id: 0,
            duration_ms: 0,
            latency_ms: 0,
            source_tag: 0,
            asr_model_tag: 0,
            qwen_mode_tag: 0,
            qwen_backend_tag: 0,
            polish_tier_tag: 0,
            eval_cell_count: 0,
            rms_dbfs: -96.0,
            app_profile_utf8: [0; VF_LINUX_DEBUG_APP_CAP],
            raw_utf8: [0; VF_LINUX_DEBUG_TEXT_CAP],
            polished_utf8: [0; VF_LINUX_DEBUG_TEXT_CAP],
            wav_path_utf8: [0; VF_LINUX_DEBUG_PATH_CAP],
            expected_utf8: [0; VF_LINUX_DEBUG_TEXT_CAP],
            error_tags_utf8: [0; VF_LINUX_DEBUG_APP_CAP],
            saved_case_dir_utf8: [0; VF_LINUX_DEBUG_PATH_CAP],
            hf_dataset_url_utf8: [0; VF_LINUX_DEBUG_PATH_CAP],
            chart_html_path_utf8: [0; VF_LINUX_DEBUG_PATH_CAP],
            eval_cells: [VfLinuxDebugEvalCell::default(); VF_LINUX_DEBUG_MAX_EVAL_CELLS],
        }
    }
}

/// Display server backend selected for the Linux non-activating floating HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxHudBackend {
    HeadlessNone,
    WaylandLayerShell,
    SuppressedMutterWayland,
    X11OverrideRedirect,
}

impl LinuxHudBackend {
    pub const fn from_tag(tag: u32) -> Self {
        match tag {
            VF_LINUX_HUD_WAYLAND_LAYER_SHELL => Self::WaylandLayerShell,
            VF_LINUX_HUD_SUPPRESSED_MUTTER_WAYLAND => Self::SuppressedMutterWayland,
            VF_LINUX_HUD_X11_OVERRIDE_REDIRECT => Self::X11OverrideRedirect,
            _ => Self::HeadlessNone,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HeadlessNone => "headless_none",
            Self::WaylandLayerShell => "wayland_wlr_layer_shell_v1",
            Self::SuppressedMutterWayland => "suppressed_gnome_mutter_wayland_guard",
            Self::X11OverrideRedirect => "x11_override_redirect_argb_clickthrough",
        }
    }
}

/// Structured X11/Xvfb and Wayland-guard HUD self-test verification report.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VfLinuxHudSelfTestReport {
    pub backend_tag: u32,
    pub override_redirect: bool,
    pub has_rgba_32bit_visual: bool,
    pub has_notification_type_atom: bool,
    pub has_above_state_atom: bool,
    pub input_shape_is_empty: bool,
    pub focus_preserved_across_all_states: bool,
    pub saw_176x40: bool,
    pub saw_212x40: bool,
    pub saw_380x88: bool,
    pub unmapped_on_idle: bool,
    pub mutter_guard_verified: bool,
    pub wayland_layer_shell_guard_verified: bool,
}

#[cfg(target_os = "linux")]
extern "C" {
    fn vf_linux_classify_hud_backend(
        wayland_display: *const c_char,
        x11_display: *const c_char,
        layer_shell_supported: bool,
    ) -> u32;
    fn vf_linux_desktop_init(out_backend_tag: *mut u32) -> i32;
    fn vf_linux_desktop_apply_hud(snapshot: *const VfHudSnapshot) -> i32;
    fn vf_linux_desktop_pump_events();
    fn vf_linux_desktop_set_bean_tray_state(
        bean_phase_tag: u32,
        hot_mic_standby: bool,
        bean_battery_pct: i32,
        bean_status_utf8: *const c_char,
    );
    fn vf_linux_desktop_poll_tray_action() -> u32;
    fn vf_linux_desktop_poll_inspector_command(out_cmd: *mut VfLinuxDebugInspectorCommand) -> bool;
    fn vf_linux_desktop_sync_debug_inspector(
        state: *const VfLinuxDebugInspectorState,
        rows: *const VfLinuxDebugUtteranceRow,
        row_count: usize,
        rows_changed: bool,
    );
    fn vf_linux_desktop_open_debug_inspector();
    fn vf_linux_desktop_shutdown();
    fn vf_linux_x11_send_paste_shortcut(terminal_shift: bool) -> i32;
    fn vf_linux_hud_self_test(out_report: *mut VfLinuxHudSelfTestReport) -> i32;
}

fn write_fixed_c_buf<const N: usize>(dst: &mut [c_char; N], text: &str) -> usize {
    dst.fill(0);
    if N <= 1 || text.is_empty() {
        return 0;
    }
    let safe = truncate_utf8_grapheme_safe(text, N - 1);
    for (idx, byte) in safe.as_bytes().iter().enumerate() {
        dst[idx] = *byte as c_char;
    }
    safe.len()
}

fn read_fixed_c_buf<const N: usize>(src: &[c_char; N]) -> String {
    let mut bytes = Vec::with_capacity(N);
    for &ch in src {
        if ch == 0 {
            break;
        }
        bytes.push(ch as u8);
    }
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

/// Converts a domain [`HudViewModel`] and [`VoxSessionState`] into the C99 [`VfHudSnapshot`] struct.
pub fn hud_view_model_to_ffi(vm: &HudViewModel, state: &VoxSessionState) -> VfHudSnapshot {
    let mut out = VfHudSnapshot::default();
    out.visible = vm.visible;
    out.can_take_focus = false;
    out.secure_lock = vm.secure_lock;
    out.ghost_has_top_fade = vm.ghost_has_top_fade;
    out.state_tag = match state {
        VoxSessionState::Idle => VF_STATE_IDLE,
        VoxSessionState::Capturing { .. } => VF_STATE_CAPTURING,
        VoxSessionState::Polishing { .. } => VF_STATE_POLISHING,
        VoxSessionState::Injecting { .. } => VF_STATE_INJECTING,
        VoxSessionState::CommittedWatch { .. } => VF_STATE_COMMITTED_WATCH,
        VoxSessionState::Notice { .. } => VF_STATE_NOTICE,
    };
    out.trigger_mode = match vm.trigger_mode.unwrap_or(TriggerMode::PushToTalk) {
        TriggerMode::PushToTalk => VF_TRIGGER_PUSH_TO_TALK,
        TriggerMode::ToggleToTalk => VF_TRIGGER_TOGGLE_TO_TALK,
        TriggerMode::HandsFreeLocked => VF_TRIGGER_HANDS_FREE_LOCKED,
    };
    out.geometry_tag = vm.geometry.discriminant_u32();
    out.signal_tag = vm.signal.discriminant_u32();
    out.context_badge_tag = match vm.context_badge {
        HudContextBadge::Prose => VF_CONTEXT_PROSE_DOCUMENT,
        HudContextBadge::CodeIde => VF_CONTEXT_CODE_IDE,
        HudContextBadge::TerminalCli => VF_CONTEXT_TERMINAL_CLI,
        HudContextBadge::ChatMessaging => VF_CONTEXT_CHAT_MESSAGING,
        HudContextBadge::Email => VF_CONTEXT_EMAIL,
        HudContextBadge::SelectedTextCommand => VF_CONTEXT_SELECTED_TEXT_COMMAND,
    };
    out.width_pt = vm.width_pt;
    out.height_pt = vm.height_pt;
    out.corner_radius_pt = vm.corner_radius_pt;
    out.ghost_visual_lines = vm.ghost_visual_lines as u16;
    out.session_id = vm.session_id.map_or(0, |s| s.as_u64());
    out.elapsed_ms = vm.elapsed.as_u64();
    out.rms_dbfs = vm.rms_db.as_f32();
    out.bars = vm.bars;

    let _ = write_fixed_c_buf::<VF_HUD_LABEL_BUF_CAP>(&mut out.elapsed_label, &vm.elapsed_tabular);
    let _ = write_fixed_c_buf::<VF_HUD_LABEL_BUF_CAP>(&mut out.badge_label, &vm.badge_label);
    out.ghost_utf8_len =
        write_fixed_c_buf::<VF_HUD_GHOST_BUF_CAP>(&mut out.ghost_utf8, &vm.ghost_text);
    out
}

/// Pure display-backend classifier selecting Wayland `zwlr_layer_shell_v1`, suppressing non-layer-shell Wayland compositors, or selecting X11.
pub fn classify_hud_backend(
    wayland_display: Option<&str>,
    x11_display: Option<&str>,
    layer_shell_supported: bool,
) -> LinuxHudBackend {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        let wl = wayland_display.and_then(|s| CString::new(s).ok());
        let x11 = x11_display.and_then(|s| CString::new(s).ok());
        let tag = unsafe {
            vf_linux_classify_hud_backend(
                wl.as_ref().map_or(core::ptr::null(), |c| c.as_ptr()),
                x11.as_ref().map_or(core::ptr::null(), |c| c.as_ptr()),
                layer_shell_supported,
            )
        };
        LinuxHudBackend::from_tag(tag)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let has_wayland = wayland_display.is_some_and(|s| !s.is_empty());
        let has_x11 = x11_display.is_some_and(|s| !s.is_empty());
        if has_wayland {
            if layer_shell_supported {
                LinuxHudBackend::WaylandLayerShell
            } else {
                LinuxHudBackend::SuppressedMutterWayland
            }
        } else if has_x11 {
            LinuxHudBackend::X11OverrideRedirect
        } else {
            LinuxHudBackend::HeadlessNone
        }
    }
}

const fn bean_phase_to_ffi_tag(phase: BeanPhaseTag) -> u32 {
    match phase {
        BeanPhaseTag::Unpaired => 0,
        BeanPhaseTag::Scanning => 1,
        BeanPhaseTag::Connecting => 2,
        BeanPhaseTag::Handshaking => 3,
        BeanPhaseTag::AwaitingCaseButton => 4,
        BeanPhaseTag::AuthLocked => 5,
        BeanPhaseTag::ReadyIdle => 6,
        BeanPhaseTag::StartingStream => 7,
        BeanPhaseTag::StreamingLive => 8,
        BeanPhaseTag::DrainingTail => 9,
    }
}

/// Safe RAII handle driving the Linux GTK/Wayland/X11 HUD and StatusNotifierItem system tray.
pub struct DesktopHudHandle {
    backend: LinuxHudBackend,
}

impl DesktopHudHandle {
    pub fn init() -> VoxResult<Self> {
        #[cfg(target_os = "linux")]
        {
            let mut tag = VF_LINUX_HUD_NONE;
            let rc = unsafe { vf_linux_desktop_init(&mut tag) };
            if rc != VF_OK {
                return Err(VoxError::ContextUnavailable {
                    detail: format!("failed initializing Linux desktop HUD bridge (code {rc})"),
                });
            }
            Ok(Self {
                backend: LinuxHudBackend::from_tag(tag),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            Ok(Self {
                backend: LinuxHudBackend::HeadlessNone,
            })
        }
    }

    pub const fn backend(&self) -> LinuxHudBackend {
        self.backend
    }

    pub fn apply_snapshot(&self, vm: &HudViewModel, state: &VoxSessionState) -> VoxResult<()> {
        #[cfg(target_os = "linux")]
        {
            let ffi_snap = hud_view_model_to_ffi(vm, state);
            let rc = unsafe { vf_linux_desktop_apply_hud(&ffi_snap) };
            if rc != VF_OK {
                return Err(VoxError::ContextUnavailable {
                    detail: format!("failed updating Linux HUD snapshot (code {rc})"),
                });
            }
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (vm, state);
            Ok(())
        }
    }

    pub fn pump_events(&self) {
        #[cfg(target_os = "linux")]
        unsafe {
            vf_linux_desktop_pump_events();
        }
    }

    pub fn set_bean_tray_state(
        &self,
        phase: BeanPhaseTag,
        hot_mic_standby: bool,
        bean_battery_pct: Option<u8>,
        status_text: &str,
    ) {
        let phase_tag = bean_phase_to_ffi_tag(phase);
        #[cfg(target_os = "linux")]
        {
            let status_c = std::ffi::CString::new(status_text).ok();
            let status_ptr = status_c.as_ref().map_or(core::ptr::null(), |c| c.as_ptr());
            let pct = bean_battery_pct.map_or(-1_i32, i32::from);
            unsafe {
                vf_linux_desktop_set_bean_tray_state(phase_tag, hot_mic_standby, pct, status_ptr);
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (phase_tag, hot_mic_standby, bean_battery_pct, status_text);
        }
    }

    pub fn poll_tray_action(&self) -> Option<LinuxTrayAction> {
        #[cfg(target_os = "linux")]
        {
            let tag = unsafe { vf_linux_desktop_poll_tray_action() };
            LinuxTrayAction::from_tag(tag)
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    pub fn poll_inspector_command(&self) -> Option<LinuxInspectorCommand> {
        #[cfg(target_os = "linux")]
        {
            let mut raw = VfLinuxDebugInspectorCommand::default();
            let got = unsafe { vf_linux_desktop_poll_inspector_command(&mut raw) };
            if got {
                raw.into_domain()
            } else {
                None
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    pub fn open_debug_inspector(&self) {
        #[cfg(target_os = "linux")]
        unsafe {
            vf_linux_desktop_open_debug_inspector();
        }
    }

    pub fn sync_debug_inspector(
        &self,
        version: &str,
        hardware_label: &str,
        session_label: &str,
        audio_backend: &str,
        rms_dbfs: f32,
        secure_field_active: bool,
        overrides: &PipelineOverrideConfig,
        qwen_available: bool,
        installed_asr_mask: u32,
        installed_qwen_mask: u32,
        bean: &BeanStatusSummary,
        workbench: &InspectorWorkbenchSync,
        captures: &[DebugCaptureRecord],
        rows_changed: bool,
    ) {
        let mut ffi_state = VfLinuxDebugInspectorState {
            asr_model_tag: overrides.asr_model.discriminant_u32(),
            qwen_mode_tag: overrides.qwen_mode.discriminant_u32(),
            qwen_backend_tag: overrides.qwen_backend.discriminant_u32(),
            installed_asr_mask,
            installed_qwen_mask,
            downloading_bundle_mask: workbench.downloading_bundle_mask,
            bean_phase_tag: bean_phase_to_ffi_tag(bean.phase),
            bean_battery_pct: bean.bean_battery_pct.map_or(-1_i32, i32::from),
            case_battery_pct: bean.case_battery_pct.map_or(-1_i32, i32::from),
            rms_dbfs,
            qwen_available,
            secure_field_active,
            bean_hot_mic_standby: bean.hot_mic_standby,
            eval_busy: workbench.eval_busy,
            feedback_busy: workbench.feedback_busy,
            ..VfLinuxDebugInspectorState::default()
        };
        let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_VERSION_CAP>(&mut ffi_state.version_utf8, version);
        let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_HARDWARE_CAP>(&mut ffi_state.hardware_utf8, hardware_label);
        let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_SESSION_CAP>(&mut ffi_state.session_state_utf8, session_label);
        let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_AUDIO_CAP>(&mut ffi_state.audio_backend_utf8, audio_backend);
        if let Some(ref mac) = bean.paired_mac {
            let _ = write_fixed_c_buf::<VF_BEAN_MAC_UTF8_CAP>(&mut ffi_state.bean_mac_utf8, mac);
        }
        let _ = write_fixed_c_buf::<VF_BEAN_FIRMWARE_UTF8_CAP>(&mut ffi_state.bean_firmware_utf8, &bean.firmware);
        let _ = write_fixed_c_buf::<VF_BEAN_STATUS_UTF8_CAP>(&mut ffi_state.bean_status_utf8, &bean.status_text);
        let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_PATH_CAP>(&mut ffi_state.magpie_url_utf8, &workbench.magpie_url);
        let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_TEXT_CAP>(&mut ffi_state.magpie_models_utf8, &workbench.magpie_models);
        let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_APP_CAP>(&mut ffi_state.hf_repo_utf8, &workbench.hf_repo);
        let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_TEXT_CAP>(&mut ffi_state.workbench_status_utf8, &workbench.status_message);
        let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_PATH_CAP>(
            &mut ffi_state.default_chart_html_utf8,
            &workbench.default_chart_html_path,
        );

        let count = if rows_changed {
            captures.len().min(VF_LINUX_DEBUG_MAX_ROWS)
        } else {
            0
        };
        let mut ffi_rows: Vec<VfLinuxDebugUtteranceRow> = Vec::with_capacity(count);
        for rec in captures.iter().take(count) {
            let mut row = VfLinuxDebugUtteranceRow::default();
            row.utterance_id = rec.utterance_id;
            row.duration_ms = rec.duration_ms;
            row.latency_ms = rec.latency_ms;
            row.source_tag = match rec.source {
                AudioCaptureSourceKind::LocalMicrophone => 0,
                AudioCaptureSourceKind::AnkerBeanBle => 1,
                AudioCaptureSourceKind::ReplayWav => 2,
            };
            row.asr_model_tag = rec.asr_model.discriminant_u32();
            row.qwen_mode_tag = rec.qwen_mode.discriminant_u32();
            row.qwen_backend_tag = rec.qwen_backend.discriminant_u32();
            row.polish_tier_tag = match rec.polish_tier {
                PolishTierUsed::BypassPassthrough => 0,
                PolishTierUsed::Tier1DeterministicAst => 1,
                PolishTierUsed::Tier2NeuralEditTagger => 2,
                PolishTierUsed::Tier3SpeculativeSlm => 3,
            };
            row.rms_dbfs = rec.rms_dbfs;
            let app_prof = format!("{} · {:?}", rec.app_id, rec.context_profile);
            let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_APP_CAP>(&mut row.app_profile_utf8, &app_prof);
            let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_TEXT_CAP>(&mut row.raw_utf8, &rec.raw_transcript);
            let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_TEXT_CAP>(&mut row.polished_utf8, &rec.polished_transcript);
            let playback_wav = rec
                .raw_bean_wav_path
                .as_deref()
                .unwrap_or(rec.wav_path.as_str());
            let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_PATH_CAP>(&mut row.wav_path_utf8, playback_wav);
            let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_TEXT_CAP>(&mut row.expected_utf8, &rec.expected_transcript);
            let joined_tags = rec.error_tags.join(", ");
            let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_APP_CAP>(&mut row.error_tags_utf8, &joined_tags);
            if let Some(ref case_dir) = rec.saved_case_dir {
                let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_PATH_CAP>(&mut row.saved_case_dir_utf8, case_dir);
            }
            if let Some(ref hf_url) = rec.hf_dataset_url {
                let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_PATH_CAP>(&mut row.hf_dataset_url_utf8, hf_url);
            }
            if let Some(ref chart_path) = rec.last_chart_html_path {
                let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_PATH_CAP>(&mut row.chart_html_path_utf8, chart_path);
            }

            let cell_n = rec.eval_cells.len().min(VF_LINUX_DEBUG_MAX_EVAL_CELLS);
            row.eval_cell_count = cell_n as u32;
            for (c_idx, cell) in rec.eval_cells.iter().take(cell_n).enumerate() {
                let dst = &mut row.eval_cells[c_idx];
                dst.is_cloud_reference = cell.weights.is_cloud_reference;
                dst.total_weight_bytes = cell.weights.total_weight_bytes.unwrap_or(0);
                dst.total_latency_ms = cell.total_latency_ms;
                if let Some(ref m) = cell.metrics {
                    dst.has_metrics = true;
                    dst.accuracy_pct = m.mer.accuracy_pct;
                    dst.zero_edit = m.zero_edit;
                }
                let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_APP_CAP>(&mut dst.pipeline_utf8, &cell.pipeline_label);
                let _ = write_fixed_c_buf::<VF_LINUX_DEBUG_TEXT_CAP>(
                    &mut dst.transcript_utf8,
                    &cell.polished_transcript,
                );
            }

            ffi_rows.push(row);
        }

        #[cfg(target_os = "linux")]
        unsafe {
            let rows_ptr = if count > 0 {
                ffi_rows.as_ptr()
            } else {
                core::ptr::null()
            };
            vf_linux_desktop_sync_debug_inspector(&ffi_state, rows_ptr, count, rows_changed);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (&ffi_state, &ffi_rows, count, rows_changed);
        }
    }
}

impl Drop for DesktopHudHandle {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        unsafe {
            vf_linux_desktop_shutdown();
        }
    }
}

/// Sends `Ctrl+V` or `Ctrl+Shift+V` over native X11 `XTest` extension.
pub fn x11_send_paste_shortcut(terminal_shift: bool) -> VoxResult<()> {
    #[cfg(target_os = "linux")]
    {
        let rc = unsafe { vf_linux_x11_send_paste_shortcut(terminal_shift) };
        if rc == VF_OK {
            Ok(())
        } else {
            Err(VoxError::InjectionRejected {
                detail: format!("X11 XTest paste synthesis failed with status {rc}"),
            })
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = terminal_shift;
        Err(VoxError::ContextUnavailable {
            detail: "X11 XTest only supported on Linux".to_owned(),
        })
    }
}

/// Executes the live X11/Xvfb HUD geometry, attribute, and `NoFocusSteal` verification suite.
pub fn run_hud_self_test() -> VoxResult<VfLinuxHudSelfTestReport> {
    #[cfg(target_os = "linux")]
    {
        let mut report = VfLinuxHudSelfTestReport::default();
        let rc = unsafe { vf_linux_hud_self_test(&mut report) };
        if rc == VF_OK {
            Ok(report)
        } else {
            Err(VoxError::ContextUnavailable {
                detail: format!("HUD self-test failed (status={rc}, report={report:?})"),
            })
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(VoxError::ContextUnavailable {
            detail: "Linux HUD self-test requires Linux X11/Xvfb".to_owned(),
        })
    }
}
