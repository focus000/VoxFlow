use serde::{Deserialize, Serialize};

use crate::{
    AppContextProfile, LexiconEntry, PolishRequest, PolishResult, RawTranscript, SampleRateHz,
    SurroundingContext, VoxResult,
};

/// Per-frame output from a neural or energy voice activity detector.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VadDecision {
    pub is_speech: bool,
    pub speech_probability: f32,
    pub utterance_ended: bool,
}

/// Stage-0 Voice Activity Detection contract (e.g., Silero VAD on `ncnn` or CoreML ANE).
pub trait VadEngine: Send {
    fn sample_rate(&self) -> SampleRateHz;
    fn frame_samples(&self) -> usize;
    fn reset(&mut self);
    fn process_frame(&mut self, pcm_f32: &[f32]) -> VoxResult<VadDecision>;
}

/// Dual-path streaming preview + final utterance acoustic speech recognition contract.
pub trait SpeechEngine: Send {
    fn set_hotwords(&mut self, entries: &[LexiconEntry]) -> VoxResult<()>;
    fn reset_stream(&mut self) -> VoxResult<()>;
    fn push_audio(
        &mut self,
        pcm_f32: &[f32],
        sample_rate: SampleRateHz,
    ) -> VoxResult<Option<RawTranscript>>;
    fn finish_utterance(&mut self) -> VoxResult<RawTranscript>;
}

/// `< 80 ms` post-ASR disfluency, backtracking, and context formatting backend.
pub trait PolishBackend: Send + Sync {
    fn polish(&self, request: &PolishRequest) -> VoxResult<PolishResult>;
}

/// Active window, cursor surrounding text, and selected-text snapshot provider.
pub trait ContextProvider: Send + Sync {
    fn snapshot_context(&self) -> VoxResult<(AppContextProfile, SurroundingContext)>;
}

/// Mechanism through which committed text entered the target application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InjectionOutcome {
    CommittedNativeIme,
    CommittedAccessibility,
    CommittedClipboardFallback,
    RejectedCopiedOnly,
}

/// Inline IME preedit and atomic text commit sink across Fcitx5/IBus, Win32 TSF, InputMethodKit, and iOS.
pub trait TextInjector: Send {
    fn update_preedit(&mut self, text: &str) -> VoxResult<()>;
    fn clear_preedit(&mut self) -> VoxResult<()>;
    fn commit_text(&mut self, text: &str, replace_selection: bool) -> VoxResult<InjectionOutcome>;
}
