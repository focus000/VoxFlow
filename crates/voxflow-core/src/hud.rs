use serde::{Deserialize, Serialize};
use voxflow_types::{
    AppContextProfile, Decibels, Millis, NoticeKind, SessionId, TriggerMode, VoxSessionState,
};

use crate::grapheme::tail_slice_ghost_preview;

pub const HUD_GHOST_MAX_LINES: usize = 2;
pub const HUD_GHOST_COLS_PER_LINE: usize = 44;
pub const HUD_CORNER_RADIUS_PT: u16 = 20;

/// Canonical logical-point geometry variants from the VoxFlow design token contract (`03-ux` §5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HudCapsuleGeometry {
    Compact176x40,
    Latched212x40,
    GhostStream380x88,
}

impl HudCapsuleGeometry {
    pub const fn dimensions_pt(self) -> (u16, u16) {
        match self {
            Self::Compact176x40 => (176, 40),
            Self::Latched212x40 => (212, 40),
            Self::GhostStream380x88 => (380, 88),
        }
    }

    pub const fn discriminant_u32(self) -> u32 {
        match self {
            Self::Compact176x40 => 0,
            Self::Latched212x40 => 1,
            Self::GhostStream380x88 => 2,
        }
    }
}

/// Semantic signal state paired with glyph/motion in native capsule shells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HudSignalKind {
    Hidden,
    RecordingVermilion,
    LatchedAmber,
    PolishingCerulean,
    ReadyJade,
    AlertAmber,
}

impl HudSignalKind {
    pub const fn discriminant_u32(self) -> u32 {
        match self {
            Self::Hidden => 0,
            Self::RecordingVermilion => 1,
            Self::LatchedAmber => 2,
            Self::PolishingCerulean => 3,
            Self::ReadyJade => 4,
            Self::AlertAmber => 5,
        }
    }
}

/// Static left-edge context chip rendered without bounce or layout jitter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HudContextBadge {
    Prose,
    CodeIde,
    TerminalCli,
    ChatMessaging,
    Email,
    SelectedTextCommand,
}

impl HudContextBadge {
    pub const fn from_profile(profile: &AppContextProfile) -> Self {
        match profile {
            AppContextProfile::ProseDocument => Self::Prose,
            AppContextProfile::CodeIde { .. } => Self::CodeIde,
            AppContextProfile::TerminalCli => Self::TerminalCli,
            AppContextProfile::ChatMessaging => Self::ChatMessaging,
            AppContextProfile::Email => Self::Email,
            AppContextProfile::SelectedTextCommand { .. } => Self::SelectedTextCommand,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Prose => "Prose",
            Self::CodeIde => "Code",
            Self::TerminalCli => "CLI",
            Self::ChatMessaging => "Chat",
            Self::Email => "Mail",
            Self::SelectedTextCommand => "Rewrite",
        }
    }

    pub const fn discriminant_u32(self) -> u32 {
        match self {
            Self::Prose => 0,
            Self::CodeIde => 1,
            Self::TerminalCli => 2,
            Self::ChatMessaging => 3,
            Self::Email => 4,
            Self::SelectedTextCommand => 5,
        }
    }
}

/// Formats elapsed duration for `tabular-nums` display (`"0:00"`, `"0:09"`, `"1:00"`).
pub fn format_tabular_elapsed(elapsed: Millis) -> String {
    let total_secs = elapsed.as_u64() / 1_000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

/// Synthesizes 9 perceptual formant-weighted waveform bars clamped strictly to `[0.0, 1.0]`.
pub fn synthesize_meter_bars(rms_db: Decibels, phase_ms: Millis) -> [f32; 9] {
    let base = rms_db.normalized_meter_level();
    if !base.is_finite() || base <= 0.0 {
        return [0.0; 9];
    }

    const ENVELOPE: [f32; 9] = [0.46, 0.64, 0.82, 0.96, 1.00, 0.94, 0.80, 0.62, 0.44];
    let t = (phase_ms.as_u64() % 10_000) as f32 * 0.012;
    let mut bars = [0.0f32; 9];
    for (idx, slot) in bars.iter_mut().enumerate() {
        let wave = ((t + (idx as f32) * 0.85).sin() * 0.14) + 0.86;
        let raw = base * ENVELOPE[idx] * wave;
        *slot = if base >= 0.08 {
            raw.clamp(0.08 * ENVELOPE[idx], 1.0)
        } else {
            raw.clamp(0.0, 1.0)
        };
    }
    bars
}

/// Clamps caller-supplied 9-band DSP levels strictly into finite `[0.0, 1.0]`.
pub fn sanitize_meter_bars(bars: [f32; 9]) -> [f32; 9] {
    let mut out = [0.0f32; 9];
    for (dst, src) in out.iter_mut().zip(bars.iter()) {
        *dst = if src.is_finite() {
            src.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }
    out
}

/// Human-readable UI copy for non-blocking 4-second HUD notices (`unslop`-clean).
pub fn format_notice_message(kind: &NoticeKind) -> String {
    match kind {
        NoticeKind::TargetRejectedCopiedToClipboard => {
            "Target field rejected text. Copied to clipboard.".to_owned()
        }
        NoticeKind::MicDisconnectedCommittedPartial => {
            "Mic disconnected. Committed captured speech.".to_owned()
        }
        NoticeKind::MicrophonePermissionRequired => {
            "Microphone permission required for voice input.".to_owned()
        }
        NoticeKind::LexiconPromoted { term } => format!("Learned dictionary term: {term}"),
        NoticeKind::EngineNotice { message } => message.clone(),
    }
}

/// Immutable UI projection derived purely from [`VoxSessionState`] without scattered flags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudViewModel {
    pub visible: bool,
    pub can_take_focus: bool,
    pub session_id: Option<SessionId>,
    pub trigger_mode: Option<TriggerMode>,
    pub geometry: HudCapsuleGeometry,
    pub width_pt: u16,
    pub height_pt: u16,
    pub corner_radius_pt: u16,
    pub signal: HudSignalKind,
    pub context_badge: HudContextBadge,
    pub badge_label: String,
    pub secure_lock: bool,
    pub elapsed: Millis,
    pub elapsed_tabular: String,
    pub rms_db: Decibels,
    pub bars: [f32; 9],
    pub ghost_text: String,
    pub ghost_has_top_fade: bool,
    pub ghost_visual_lines: usize,
}

impl HudViewModel {
    /// Projects `VoxSessionState` at monotonic timestamp `now` into a render-ready [`HudViewModel`].
    pub fn project(
        state: &VoxSessionState,
        now: Millis,
        override_bars: Option<[f32; 9]>,
        fallback_secure_lock: bool,
    ) -> Self {
        match state {
            VoxSessionState::Idle => Self::hidden(HudContextBadge::Prose, false),
            VoxSessionState::CommittedWatch {
                id, secure_bypass, ..
            } => {
                let mut vm = Self::hidden(HudContextBadge::Prose, *secure_bypass);
                vm.session_id = Some(*id);
                vm
            }
            VoxSessionState::Capturing {
                id,
                mode,
                started_at,
                context,
                surrounding,
                rms_db,
                partial_raw,
                ..
            } => {
                let elapsed = now.elapsed_since(*started_at);
                let show_ghost_in_capsule =
                    !surrounding.supports_inline_preedit && !partial_raw.is_empty();
                let geometry = if show_ghost_in_capsule {
                    HudCapsuleGeometry::GhostStream380x88
                } else {
                    match mode {
                        TriggerMode::PushToTalk => HudCapsuleGeometry::Compact176x40,
                        TriggerMode::ToggleToTalk | TriggerMode::HandsFreeLocked => {
                            HudCapsuleGeometry::Latched212x40
                        }
                    }
                };
                let (width_pt, height_pt) = geometry.dimensions_pt();
                let signal = match mode {
                    TriggerMode::PushToTalk => HudSignalKind::RecordingVermilion,
                    TriggerMode::ToggleToTalk | TriggerMode::HandsFreeLocked => {
                        HudSignalKind::LatchedAmber
                    }
                };
                let badge = HudContextBadge::from_profile(context);
                let preview = if show_ghost_in_capsule {
                    tail_slice_ghost_preview(
                        partial_raw,
                        HUD_GHOST_MAX_LINES,
                        HUD_GHOST_COLS_PER_LINE,
                    )
                } else {
                    Default::default()
                };
                let bars = override_bars
                    .map(sanitize_meter_bars)
                    .unwrap_or_else(|| synthesize_meter_bars(*rms_db, now));

                Self {
                    visible: true,
                    can_take_focus: false,
                    session_id: Some(*id),
                    trigger_mode: Some(*mode),
                    geometry,
                    width_pt,
                    height_pt,
                    corner_radius_pt: HUD_CORNER_RADIUS_PT,
                    signal,
                    context_badge: badge,
                    badge_label: badge.label().to_owned(),
                    secure_lock: surrounding.is_secure_field,
                    elapsed,
                    elapsed_tabular: format_tabular_elapsed(elapsed),
                    rms_db: *rms_db,
                    bars,
                    ghost_text: preview.text,
                    ghost_has_top_fade: preview.has_top_fade,
                    ghost_visual_lines: preview.visual_lines,
                }
            }
            VoxSessionState::Polishing {
                id,
                return_to_hands_free,
                context,
                surrounding,
                raw_transcript,
            } => {
                let show_ghost_in_capsule =
                    !surrounding.supports_inline_preedit && !raw_transcript.text.is_empty();
                let geometry = if show_ghost_in_capsule {
                    HudCapsuleGeometry::GhostStream380x88
                } else if *return_to_hands_free {
                    HudCapsuleGeometry::Latched212x40
                } else {
                    HudCapsuleGeometry::Compact176x40
                };
                let (width_pt, height_pt) = geometry.dimensions_pt();
                let badge = HudContextBadge::from_profile(context);
                let preview = if show_ghost_in_capsule {
                    tail_slice_ghost_preview(
                        &raw_transcript.text,
                        HUD_GHOST_MAX_LINES,
                        HUD_GHOST_COLS_PER_LINE,
                    )
                } else {
                    Default::default()
                };

                Self {
                    visible: true,
                    can_take_focus: false,
                    session_id: Some(*id),
                    trigger_mode: if *return_to_hands_free {
                        Some(TriggerMode::HandsFreeLocked)
                    } else {
                        None
                    },
                    geometry,
                    width_pt,
                    height_pt,
                    corner_radius_pt: HUD_CORNER_RADIUS_PT,
                    signal: HudSignalKind::PolishingCerulean,
                    context_badge: badge,
                    badge_label: badge.label().to_owned(),
                    secure_lock: surrounding.is_secure_field,
                    elapsed: raw_transcript.audio_duration,
                    elapsed_tabular: format_tabular_elapsed(raw_transcript.audio_duration),
                    rms_db: Decibels::SILENCE_FLOOR,
                    bars: [0.16; 9],
                    ghost_text: preview.text,
                    ghost_has_top_fade: preview.has_top_fade,
                    ghost_visual_lines: preview.visual_lines,
                }
            }
            VoxSessionState::Injecting {
                id,
                return_to_hands_free,
                raw_transcript,
                ..
            } => {
                let geometry = if *return_to_hands_free {
                    HudCapsuleGeometry::Latched212x40
                } else {
                    HudCapsuleGeometry::Compact176x40
                };
                let (width_pt, height_pt) = geometry.dimensions_pt();
                Self {
                    visible: true,
                    can_take_focus: false,
                    session_id: Some(*id),
                    trigger_mode: if *return_to_hands_free {
                        Some(TriggerMode::HandsFreeLocked)
                    } else {
                        None
                    },
                    geometry,
                    width_pt,
                    height_pt,
                    corner_radius_pt: HUD_CORNER_RADIUS_PT,
                    signal: HudSignalKind::PolishingCerulean,
                    context_badge: HudContextBadge::Prose,
                    badge_label: HudContextBadge::Prose.label().to_owned(),
                    secure_lock: fallback_secure_lock,
                    elapsed: raw_transcript.audio_duration,
                    elapsed_tabular: format_tabular_elapsed(raw_transcript.audio_duration),
                    rms_db: Decibels::SILENCE_FLOOR,
                    bars: [0.0; 9],
                    ghost_text: String::new(),
                    ghost_has_top_fade: false,
                    ghost_visual_lines: 0,
                }
            }
            VoxSessionState::Notice { kind, expires_at } => {
                let remaining = expires_at.elapsed_since(now);
                let msg = format_notice_message(kind);
                let preview = tail_slice_ghost_preview(
                    &msg,
                    HUD_GHOST_MAX_LINES,
                    HUD_GHOST_COLS_PER_LINE,
                );
                let geometry = HudCapsuleGeometry::GhostStream380x88;
                let (width_pt, height_pt) = geometry.dimensions_pt();
                let signal = match kind {
                    NoticeKind::LexiconPromoted { .. } => HudSignalKind::ReadyJade,
                    _ => HudSignalKind::AlertAmber,
                };
                Self {
                    visible: true,
                    can_take_focus: false,
                    session_id: None,
                    trigger_mode: None,
                    geometry,
                    width_pt,
                    height_pt,
                    corner_radius_pt: HUD_CORNER_RADIUS_PT,
                    signal,
                    context_badge: HudContextBadge::Prose,
                    badge_label: "Notice".to_owned(),
                    secure_lock: fallback_secure_lock,
                    elapsed: remaining,
                    elapsed_tabular: format_tabular_elapsed(remaining),
                    rms_db: Decibels::SILENCE_FLOOR,
                    bars: [0.0; 9],
                    ghost_text: preview.text,
                    ghost_has_top_fade: preview.has_top_fade,
                    ghost_visual_lines: preview.visual_lines,
                }
            }
        }
    }

    fn hidden(badge: HudContextBadge, secure_lock: bool) -> Self {
        let (width_pt, height_pt) = HudCapsuleGeometry::Compact176x40.dimensions_pt();
        Self {
            visible: false,
            can_take_focus: false,
            session_id: None,
            trigger_mode: None,
            geometry: HudCapsuleGeometry::Compact176x40,
            width_pt,
            height_pt,
            corner_radius_pt: HUD_CORNER_RADIUS_PT,
            signal: HudSignalKind::Hidden,
            context_badge: badge,
            badge_label: badge.label().to_owned(),
            secure_lock,
            elapsed: Millis::ZERO,
            elapsed_tabular: "0:00".to_owned(),
            rms_db: Decibels::SILENCE_FLOOR,
            bars: [0.0; 9],
            ghost_text: String::new(),
            ghost_has_top_fade: false,
            ghost_visual_lines: 0,
        }
    }
}
