use serde::{Deserialize, Serialize};

use crate::{AppContextProfile, Millis, SessionId, SurroundingContext};

/// Word or subword token aligned with acoustic timestamps from streaming or batch ASR.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenSpan {
    pub text: String,
    pub start_ms: Millis,
    pub end_ms: Millis,
    pub confidence: f32,
}

/// Partial or final acoustic recognition output prior to FastPolish refinement.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RawTranscript {
    pub text: String,
    pub tokens: Vec<TokenSpan>,
    pub detected_language: Option<String>,
    pub audio_duration: Millis,
    pub decode_latency: Millis,
    pub is_final: bool,
}

impl RawTranscript {
    pub fn from_plain_text(text: impl Into<String>, is_final: bool) -> Self {
        Self {
            text: text.into(),
            tokens: Vec::new(),
            detected_language: None,
            audio_duration: Millis::ZERO,
            decode_latency: Millis::ZERO,
            is_final,
        }
    }
}

/// Provenance of a personal dictionary term.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LexiconSource {
    #[default]
    ManualUser,
    ImplicitAutoLearned,
    ActiveScreenEphemeral,
}

fn default_lexicon_boost_score() -> f32 {
    2.0
}

fn default_lexicon_observation_count() -> u32 {
    1
}

/// Personal dictionary entry used for `sherpa-ncnn` Aho-Corasick hotword biasing and Tier-1 phonetic snap.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LexiconEntry {
    pub canonical: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub phonetic_keys: Vec<String>,
    #[serde(default)]
    pub pinyin_key: Option<String>,
    #[serde(default = "default_lexicon_boost_score")]
    pub boost_score: f32,
    #[serde(default = "default_lexicon_observation_count")]
    pub observation_count: u32,
    #[serde(default)]
    pub source: LexiconSource,
}

impl LexiconEntry {
    pub fn simple(canonical: impl Into<String>) -> Self {
        Self {
            canonical: canonical.into(),
            aliases: Vec::new(),
            phonetic_keys: Vec::new(),
            pinyin_key: None,
            boost_score: 2.0,
            observation_count: 1,
            source: LexiconSource::ManualUser,
        }
    }
}

/// Post-commit user edit snapshot inside the 15-second implicit dictionary watch window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitObservation {
    pub session_id: SessionId,
    pub committed_at: Millis,
    pub observed_at: Millis,
    pub committed_text: String,
    pub edited_text: String,
    pub locale: String,
}

/// FastPolish execution tier that produced a [`PolishResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PolishTierUsed {
    Tier1DeterministicAst,
    Tier2NeuralEditTagger,
    Tier3SpeculativeSlm,
    BypassPassthrough,
}

/// Self-contained input contract for `< 80 ms` post-ASR disfluency, self-correction, and context polish.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolishRequest {
    pub session_id: SessionId,
    pub raw: RawTranscript,
    pub profile: AppContextProfile,
    pub surrounding: SurroundingContext,
    pub lexicon: Vec<LexiconEntry>,
    pub budget: Millis,
}

/// Output produced by [`crate::PolishBackend::polish`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolishResult {
    pub polished_text: String,
    pub tier_used: PolishTierUsed,
    pub latency: Millis,
    pub applied_lexicon_terms: Vec<String>,
    pub stripped_filler_count: u32,
    pub resolved_backtrack: bool,
}

/// Latency budget thresholds recorded in `eval/vf_eval_25.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalLatencyBudget {
    pub post_asr_refinement_p50: u64,
    pub post_asr_refinement_p95: u64,
    pub end_to_end_after_key_release_p50: u64,
}

/// Single test case entry in `eval/vf_eval_25.json` (`VF-EVAL-01`..`VF-EVAL-25`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalCaseFixture {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub category: String,
    pub lang: String,
    pub profile: String,
    #[serde(default)]
    pub app: String,
    pub app_id: String,
    pub cursor_before: String,
    pub cursor_after: String,
    pub selected_text: Option<String>,
    #[serde(default)]
    pub screen_context: Option<String>,
    #[serde(default)]
    pub audio_profile: Option<String>,
    pub dictionary: Vec<String>,
    pub screen_names: Vec<String>,
    #[serde(default)]
    pub workspace_files: Vec<String>,
    pub raw_transcript: String,
    pub expected_exact: String,
    #[serde(default)]
    pub acceptable_variants: Vec<String>,
    pub must_contain: Vec<String>,
    pub must_not_contain: Vec<String>,
    #[serde(default)]
    pub assertions: String,
}

/// Top-level evaluation fixture deserialized from `eval/vf_eval_25.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalSuiteFixture {
    pub suite: String,
    pub case_count: usize,
    pub latency_budget_ms: EvalLatencyBudget,
    pub cases: Vec<EvalCaseFixture>,
}
