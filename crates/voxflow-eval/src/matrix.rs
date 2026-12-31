use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use voxflow_asr::{NcnnSlmRewriter, NcnnSpeechEngine};
use voxflow_audio::VoxtConditioningChain;
use voxflow_hw::{auto_profile, discover_models_dir, ModelBundlePaths, RuntimeProfile};
use voxflow_polish::FastPolishEngine;
use voxflow_types::{
    AppContextProfile, AsrModelSelection, LexiconEntry, Millis, PolishRequest, QwenBackendSelection,
    QwenPolishMode, RawTranscript, SampleRateHz, SessionId, SpeechEngine, SurroundingContext,
    VoxError, VoxResult,
};

use crate::chart::{build_pareto_chart, ChartCloudSeed, ChartLocalSeed, ParetoBenchmarkChart};
use crate::corpus::{load_corpus_manifest, EvalClipManifestEntry};
use crate::crypto_util::read_eval_audio_16k_mono;
use crate::magpie::{
    polish_via_magpie, transcribe_via_magpie, MagpieGatewayConfig, MagpieTranscribeRequest,
};
use crate::scoring::{score_pipeline_utterance, UtteranceEvalMetrics};
use crate::weights::{
    compute_model_bundle_bytes, discover_coreml_models_dir, EvalAsrTarget, EvalPolishTarget,
    PipelineWeightSummary,
};

/// Downward host bridge allowing macOS Swift `CoreMLANERunner` to plug CoreML ANE and Apple Speech
/// models directly into [`run_utterance_eval_matrix`] and [`run_corpus_eval_matrix`].
pub trait HostEvalBridge {
    /// Runs a platform-hosted ASR model on `16 kHz` mono PCM and returns `(transcript, detected_lang, latency_ms)`.
    fn transcribe_host_asr(
        &self,
        selection: AsrModelSelection,
        samples_16k: &[f32],
        hotwords: &[String],
    ) -> VoxResult<(String, Option<String>, f64)>;

    /// Runs a platform-hosted neural SLM rewriter and returns `(polished_text, latency_ms)`.
    fn polish_host_slm(
        &self,
        backend: QwenBackendSelection,
        raw_text: &str,
        profile: &AppContextProfile,
        selected_text: Option<&str>,
    ) -> VoxResult<(String, f64)>;
}

/// Request specification for single-utterance `(ASR x Polish)` evaluation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UtteranceEvalRequest {
    #[serde(default)]
    pub clip_id: String,
    #[serde(default)]
    pub samples_16k: Vec<f32>,
    #[serde(default)]
    pub audio_path: Option<PathBuf>,
    #[serde(default)]
    pub audio_needs_conditioning: bool,
    pub asr_targets: Vec<EvalAsrTarget>,
    pub polish_targets: Vec<EvalPolishTarget>,
    #[serde(default)]
    pub context_profile: AppContextProfile,
    #[serde(default)]
    pub locale: String,
    #[serde(default)]
    pub selected_text: Option<String>,
    #[serde(default)]
    pub hotwords: Vec<String>,
    #[serde(default)]
    pub expected_transcript: Option<String>,
    #[serde(default)]
    pub verbatim_reference: Option<String>,
    #[serde(default)]
    pub magpie_config: MagpieGatewayConfig,
    #[serde(default)]
    pub models_dir: Option<PathBuf>,
    #[serde(default)]
    pub coreml_dir: Option<PathBuf>,
}

/// Cached per-ASR output inside an utterance evaluation run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AsrStageEvalResult {
    pub asr_target: EvalAsrTarget,
    pub asr_id: String,
    pub asr_label: String,
    pub raw_transcript: String,
    pub detected_language: Option<String>,
    pub asr_latency_ms: f64,
}

/// Single `(ASR, Polish)` cell output inside [`UtteranceEvalReport`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalMatrixCellResult {
    pub pipeline_id: String,
    pub pipeline_label: String,
    pub asr_target: EvalAsrTarget,
    pub polish_target: EvalPolishTarget,
    pub raw_transcript: String,
    pub polished_transcript: String,
    pub detected_language: Option<String>,
    pub asr_latency_ms: f64,
    pub polish_latency_ms: f64,
    pub total_latency_ms: f64,
    pub weights: PipelineWeightSummary,
    pub metrics: Option<UtteranceEvalMetrics>,
}

/// Report returned by [`run_utterance_eval_matrix`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UtteranceEvalReport {
    pub clip_id: String,
    pub audio_duration_ms: u64,
    pub conditioned_audio: bool,
    pub expected_transcript: Option<String>,
    pub verbatim_reference: Option<String>,
    pub asr_runs: Vec<AsrStageEvalResult>,
    pub cells: Vec<EvalMatrixCellResult>,
}

/// Request specification for multi-clip corpus evaluation (`manifest.jsonl` or explicit clip list).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorpusEvalRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub corpus_dir: Option<PathBuf>,
    #[serde(default)]
    pub clips: Vec<EvalClipManifestEntry>,
    #[serde(default)]
    pub max_clips: Option<usize>,
    pub asr_targets: Vec<EvalAsrTarget>,
    pub polish_targets: Vec<EvalPolishTarget>,
    #[serde(default)]
    pub magpie_config: MagpieGatewayConfig,
    #[serde(default)]
    pub models_dir: Option<PathBuf>,
    #[serde(default)]
    pub coreml_dir: Option<PathBuf>,
    #[serde(default)]
    pub svg_out_path: Option<PathBuf>,
    #[serde(default)]
    pub html_out_path: Option<PathBuf>,
}

/// Aggregated latency and accuracy metrics for one `(EvalAsrTarget, EvalPolishTarget)` pipeline across a corpus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorpusPipelineSummary {
    pub pipeline_id: String,
    pub pipeline_label: String,
    pub asr_target: EvalAsrTarget,
    pub polish_target: EvalPolishTarget,
    pub weights: PipelineWeightSummary,
    pub clip_count: usize,
    pub p50_asr_ms: f64,
    pub p50_polish_ms: f64,
    pub p50_latency_ms: f64,
    pub p95_latency_ms: f64,
    pub min_latency_ms: f64,
    pub max_latency_ms: f64,
    pub corpus_mer_pct: f64,
    pub accuracy_pct: f64,
    pub corpus_cer_pct: f64,
    pub corpus_wer_pct: f64,
    pub zero_edit_count: usize,
    pub zero_edit_pct: f64,
    pub verbatim_mer_pct: f64,
    pub verbatim_accuracy_pct: f64,
}

/// Full multi-clip corpus benchmark report including pre-computed [`ParetoBenchmarkChart`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorpusEvalReport {
    pub clip_count: usize,
    pub pipelines: Vec<CorpusPipelineSummary>,
    pub per_clip_reports: Vec<UtteranceEvalReport>,
    pub chart: ParetoBenchmarkChart,
}

fn deduplicate_asr_targets(targets: &[EvalAsrTarget]) -> Vec<EvalAsrTarget> {
    let mut out = Vec::with_capacity(targets.len());
    for t in targets {
        if !out.contains(t) {
            out.push(t.clone());
        }
    }
    out
}

fn deduplicate_polish_targets(targets: &[EvalPolishTarget]) -> Vec<EvalPolishTarget> {
    let mut out = Vec::with_capacity(targets.len());
    for t in targets {
        if !out.contains(t) {
            out.push(t.clone());
        }
    }
    out
}

fn prepare_audio_16k(samples: &[f32], needs_conditioning: bool) -> Vec<f32> {
    let mut pcm = samples.to_vec();
    if needs_conditioning && !pcm.is_empty() {
        let mut chain = VoxtConditioningChain::new(SampleRateHz::PCM_16KHZ);
        chain.process_in_place(&mut pcm);
    }
    pcm
}

fn resolve_runtime_and_bundles(
    explicit_models_dir: Option<&Path>,
) -> VoxResult<(RuntimeProfile, Option<ModelBundlePaths>)> {
    let (caps, mut profile) = auto_profile()?;
    let tuned_threads = caps.logical_cores.clamp(2, 8);
    if profile.batch_threads < tuned_threads {
        profile.batch_threads = tuned_threads;
    }
    let models_root = match explicit_models_dir {
        Some(p) if !p.as_os_str().is_empty() => Some(p.to_path_buf()),
        _ => discover_models_dir().ok(),
    };
    let bundles = models_root.map(|root| ModelBundlePaths::resolve(&root, &profile));
    Ok((profile, bundles))
}

fn load_ncnn_asr_engine(
    selection: AsrModelSelection,
    profile: &RuntimeProfile,
    bundles: &ModelBundlePaths,
) -> VoxResult<NcnnSpeechEngine> {
    match selection {
        AsrModelSelection::NcnnSenseVoiceInt8 | AsrModelSelection::Auto => {
            if !bundles.sense_voice_bin.is_file() {
                return Err(VoxError::ModelLoad {
                    model_id: "sense-voice-int8".to_owned(),
                    detail: format!("missing '{}'", bundles.sense_voice_bin.display()),
                });
            }
            NcnnSpeechEngine::sense_voice_only(profile.clone(), bundles)
        }
        AsrModelSelection::NcnnZipformerBilingual => {
            if !bundles.has_streaming_zipformer() {
                return Err(VoxError::ModelLoad {
                    model_id: "streaming-zipformer-small".to_owned(),
                    detail: format!(
                        "missing streaming-zipformer-small bundle under '{}'",
                        bundles.models_root.display()
                    ),
                });
            }
            NcnnSpeechEngine::zipformer_only(profile.clone(), bundles)
        }
        AsrModelSelection::NcnnQwen3Asr0_6bInt8 => {
            if !bundles.has_qwen3_asr_0_6b() {
                return Err(VoxError::ModelLoad {
                    model_id: "qwen3-asr-0.6b-int8".to_owned(),
                    detail: format!(
                        "missing qwen3-asr-0.6b-int8 bundle under '{}'",
                        bundles.models_root.display()
                    ),
                });
            }
            let mut eng = NcnnSpeechEngine::from_bundle(profile.clone(), bundles)?;
            eng.set_model_selection(AsrModelSelection::NcnnQwen3Asr0_6bInt8)?;
            Ok(eng)
        }
        AsrModelSelection::NcnnQwen3Asr1_7bInt8 => {
            if !bundles.has_qwen3_asr_1_7b() {
                return Err(VoxError::ModelLoad {
                    model_id: "qwen3-asr-1.7b-int8".to_owned(),
                    detail: format!(
                        "missing qwen3-asr-1.7b-int8 bundle under '{}'",
                        bundles.models_root.display()
                    ),
                });
            }
            let mut eng = NcnnSpeechEngine::from_bundle(profile.clone(), bundles)?;
            eng.set_model_selection(AsrModelSelection::NcnnQwen3Asr1_7bInt8)?;
            Ok(eng)
        }
        AsrModelSelection::CoreMlSenseVoiceAne | AsrModelSelection::AppleOnDeviceSpeech => {
            Err(VoxError::ModelLoad {
                model_id: selection.as_slug().to_owned(),
                detail: "host platform ASR selection requires HostEvalBridge".to_owned(),
            })
        }
    }
}

fn transcribe_with_ncnn_engine(
    engine: &mut NcnnSpeechEngine,
    samples_16k: &[f32],
    hotwords: &[String],
) -> VoxResult<(String, Option<String>, f64)> {
    let entries: Vec<LexiconEntry> = hotwords.iter().map(LexiconEntry::simple).collect();
    engine.set_hotwords(&entries)?;
    engine.reset_stream()?;
    let t0 = Instant::now();
    for chunk in samples_16k.chunks(1_280) {
        let _ = engine.push_audio(chunk, SampleRateHz::PCM_16KHZ)?;
    }
    let tx = engine.finish_utterance()?;
    let ms = t0.elapsed().as_secs_f64() * 1_000.0;
    Ok((tx.text, tx.detected_language, ms))
}

fn execute_asr_on_clips(
    asr_target: &EvalAsrTarget,
    clips_pcm: &[(&str, &[f32], &[String], Option<&str>)],
    magpie_cfg: &MagpieGatewayConfig,
    profile: &RuntimeProfile,
    bundles: Option<&ModelBundlePaths>,
    host_bridge: Option<&dyn HostEvalBridge>,
) -> VoxResult<Vec<(String, Option<String>, f64)>> {
    match asr_target {
        EvalAsrTarget::Magpie {
            model_id,
            transport,
        } => {
            let mut out = Vec::with_capacity(clips_pcm.len());
            for &(_cid, pcm, hotwords, lang) in clips_pcm {
                let resp = transcribe_via_magpie(
                    magpie_cfg,
                    &MagpieTranscribeRequest {
                        model_id,
                        samples_16k: pcm,
                        transport_override: *transport,
                        language: lang,
                        hotwords,
                    },
                )?;
                out.push((resp.text, resp.detected_language, resp.latency_ms));
            }
            Ok(out)
        }
        EvalAsrTarget::Local { selection } => {
            let use_host = match selection {
                AsrModelSelection::CoreMlSenseVoiceAne | AsrModelSelection::AppleOnDeviceSpeech => {
                    true
                }
                AsrModelSelection::Auto => host_bridge.is_some() && cfg!(target_os = "macos"),
                _ => false,
            };
            if use_host {
                let bridge = host_bridge.ok_or_else(|| VoxError::ModelLoad {
                    model_id: selection.as_slug().to_owned(),
                    detail: format!(
                        "ASR target '{}' requires macOS CoreML/Speech HostEvalBridge",
                        selection.as_slug()
                    ),
                })?;
                let mut out = Vec::with_capacity(clips_pcm.len());
                for &(_cid, pcm, hotwords, _lang) in clips_pcm {
                    out.push(bridge.transcribe_host_asr(*selection, pcm, hotwords)?);
                }
                return Ok(out);
            }

            let b = bundles.ok_or_else(|| VoxError::ModelLoad {
                model_id: selection.as_slug().to_owned(),
                detail: "no local ncnn models directory discovered".to_owned(),
            })?;
            let mut engine = load_ncnn_asr_engine(*selection, profile, b)?;
            let mut out = Vec::with_capacity(clips_pcm.len());
            for &(_cid, pcm, hotwords, _lang) in clips_pcm {
                out.push(transcribe_with_ncnn_engine(&mut engine, pcm, hotwords)?);
            }
            Ok(out)
        }
    }
}

fn build_polish_request(
    raw_text: &str,
    profile: &AppContextProfile,
    locale: &str,
    selected_text: Option<&str>,
    hotwords: &[String],
) -> PolishRequest {
    PolishRequest {
        session_id: SessionId::INITIAL,
        raw: RawTranscript::from_plain_text(raw_text, true),
        profile: profile.clone(),
        surrounding: SurroundingContext {
            locale: locale.to_owned(),
            selected_text: selected_text.map(str::to_owned),
            supports_inline_preedit: true,
            ..SurroundingContext::default()
        },
        lexicon: hotwords.iter().map(LexiconEntry::simple).collect(),
        budget: Millis::new(10_000),
    }
}

fn load_ncnn_polish_engine_strict(
    backend: QwenBackendSelection,
    profile: &RuntimeProfile,
    bundles: Option<&ModelBundlePaths>,
) -> VoxResult<FastPolishEngine> {
    let b = bundles.ok_or_else(|| VoxError::ModelLoad {
        model_id: backend.as_slug().to_owned(),
        detail: "no local ncnn models directory discovered".to_owned(),
    })?;
    let rewriter = NcnnSlmRewriter::from_models_dir_for_backend(profile, &b.models_root, backend)
        .ok_or_else(|| VoxError::ModelLoad {
            model_id: backend.as_slug().to_owned(),
            detail: format!(
                "ncnn SLM bundle '{}' is not installed under '{}'",
                backend.as_slug(),
                b.models_root.display()
            ),
        })?;
    Ok(FastPolishEngine::with_slm_hook(rewriter))
}

fn polish_with_host_bridge(
    bridge: &dyn HostEvalBridge,
    backend: QwenBackendSelection,
    req: &PolishRequest,
) -> VoxResult<(String, f64)> {
    let t0 = Instant::now();
    let selected = match &req.profile {
        AppContextProfile::SelectedTextCommand { selected_text } => Some(selected_text.as_str()),
        _ => req.surrounding.selected_text.as_deref(),
    };
    if req.raw.text.trim().is_empty() {
        return Ok((String::new(), 0.0));
    }
    let (host_out, host_ms) =
        bridge.polish_host_slm(backend, &req.raw.text, &req.profile, selected)?;

    let fast = FastPolishEngine::new()
        .polish_with_mode(req, QwenPolishMode::OffDeterministicOnly)?;
    let clean = voxflow_polish::strip_meta_commentary(host_out.trim());
    if clean.trim().is_empty() {
        return Ok((fast.polished_text, host_ms));
    }
    let script = voxflow_ctx::infer_chinese_script(
        &req.surrounding.locale,
        req.surrounding.chinese_script,
    );
    let locked = voxflow_polish::enforce_chinese_script(clean.trim(), script);
    let report = voxflow_polish::SafetyValidator::validate(
        req,
        &req.raw.text,
        &locked,
        &fast.polished_text,
        true,
    );
    let total_ms = (t0.elapsed().as_secs_f64() * 1_000.0).max(host_ms);
    Ok((report.approved_text, total_ms))
}

fn format_pipeline_id(asr: &EvalAsrTarget, polish: &EvalPolishTarget) -> String {
    format!("{}+{}", asr.id_slug(), polish.id_slug())
}

fn format_pipeline_label(asr: &EvalAsrTarget, polish: &EvalPolishTarget) -> String {
    if matches!(polish, EvalPolishTarget::BypassRaw) && asr.is_magpie() {
        asr.display_label()
    } else {
        format!("{} + {}", asr.display_label(), polish.display_label())
    }
}

/// Evaluates a single utterance across an arbitrary `(ASR x Polish)` matrix, running each unique
/// [`EvalAsrTarget`] strictly once and caching its raw transcript for all [`EvalPolishTarget`]s.
pub fn run_utterance_eval_matrix(
    req: &UtteranceEvalRequest,
    host_bridge: Option<&dyn HostEvalBridge>,
) -> VoxResult<UtteranceEvalReport> {
    if req.asr_targets.is_empty() {
        return Err(VoxError::InvalidValue {
            field: "asr_targets",
            reason: "asr_targets must contain at least 1 ASR target".to_owned(),
        });
    }
    if req.polish_targets.is_empty() {
        return Err(VoxError::InvalidValue {
            field: "polish_targets",
            reason: "polish_targets must contain at least 1 polish target".to_owned(),
        });
    }

    let raw_samples = if !req.samples_16k.is_empty() {
        req.samples_16k.clone()
    } else if let Some(ref path) = req.audio_path {
        read_eval_audio_16k_mono(path)?
    } else {
        return Err(VoxError::InvalidValue {
            field: "samples_16k",
            reason: "either samples_16k or audio_path must be provided".to_owned(),
        });
    };

    let pcm_16k = prepare_audio_16k(&raw_samples, req.audio_needs_conditioning);
    let audio_duration_ms = ((pcm_16k.len() as u64) * 1_000) / 16_000;
    let clip_id = if req.clip_id.trim().is_empty() {
        "utterance-1".to_owned()
    } else {
        req.clip_id.trim().to_owned()
    };

    let (profile, bundles) = resolve_runtime_and_bundles(req.models_dir.as_deref())?;
    let models_dir_ref = req
        .models_dir
        .as_deref()
        .or_else(|| bundles.as_ref().map(|b| b.models_root.as_path()));
    let coreml_dir = req
        .coreml_dir
        .clone()
        .or_else(|| discover_coreml_models_dir(models_dir_ref));

    let unique_asrs = deduplicate_asr_targets(&req.asr_targets);
    let unique_polishes = deduplicate_polish_targets(&req.polish_targets);

    let lang_hint = (!req.locale.trim().is_empty()).then_some(req.locale.as_str());
    let single_clip_slice = [(
        clip_id.as_str(),
        pcm_16k.as_slice(),
        req.hotwords.as_slice(),
        lang_hint,
    )];

    let mut asr_runs = Vec::with_capacity(unique_asrs.len());
    for asr in &unique_asrs {
        let mut res = execute_asr_on_clips(
            asr,
            &single_clip_slice,
            &req.magpie_config,
            &profile,
            bundles.as_ref(),
            host_bridge,
        )?;
        let (raw_transcript, detected_language, asr_latency_ms) = res.remove(0);
        asr_runs.push(AsrStageEvalResult {
            asr_target: asr.clone(),
            asr_id: asr.id_slug(),
            asr_label: asr.display_label(),
            raw_transcript,
            detected_language,
            asr_latency_ms,
        });
    }

    let fast_engine = FastPolishEngine::new();
    let mut ncnn_slm_cache: HashMap<QwenBackendSelection, FastPolishEngine> = HashMap::new();
    let mut cells = Vec::with_capacity(unique_asrs.len() * unique_polishes.len());

    for polish in &unique_polishes {
        if let EvalPolishTarget::LocalSlm { backend } = polish {
            let needs_ncnn = match backend {
                QwenBackendSelection::NcnnQwenInt8
                | QwenBackendSelection::NcnnQwen35_2bInt8
                | QwenBackendSelection::NcnnQwen35_4bInt8 => true,
                QwenBackendSelection::Auto => !(host_bridge.is_some() && cfg!(target_os = "macos")),
                QwenBackendSelection::CoreMlQwenAne | QwenBackendSelection::CoreMlQwen3_4bAne => {
                    false
                }
            };
            if needs_ncnn && !ncnn_slm_cache.contains_key(backend) {
                let eng = load_ncnn_polish_engine_strict(*backend, &profile, bundles.as_ref())?;
                ncnn_slm_cache.insert(*backend, eng);
            }
        }

        for asr_run in &asr_runs {
            let preq = build_polish_request(
                &asr_run.raw_transcript,
                &req.context_profile,
                &req.locale,
                req.selected_text.as_deref(),
                &req.hotwords,
            );
            let (polished_transcript, polish_latency_ms) = match polish {
                EvalPolishTarget::BypassRaw => {
                    let t0 = Instant::now();
                    let r = fast_engine.polish_with_mode(&preq, QwenPolishMode::BypassRaw)?;
                    (r.polished_text, t0.elapsed().as_secs_f64() * 1_000.0)
                }
                EvalPolishTarget::DeterministicFastPolish => {
                    let t0 = Instant::now();
                    let r = fast_engine
                        .polish_with_mode(&preq, QwenPolishMode::OffDeterministicOnly)?;
                    (r.polished_text, t0.elapsed().as_secs_f64() * 1_000.0)
                }
                EvalPolishTarget::LocalSlm { backend } => {
                    if let Some(ncnn_eng) = ncnn_slm_cache.get(backend) {
                        let t0 = Instant::now();
                        let r = ncnn_eng.polish_with_mode(&preq, QwenPolishMode::ForceOn)?;
                        (r.polished_text, t0.elapsed().as_secs_f64() * 1_000.0)
                    } else {
                        let bridge = host_bridge.ok_or_else(|| VoxError::ModelLoad {
                            model_id: backend.as_slug().to_owned(),
                            detail: format!(
                                "SLM target '{}' requires macOS CoreML HostEvalBridge",
                                backend.as_slug()
                            ),
                        })?;
                        polish_with_host_bridge(bridge, *backend, &preq)?
                    }
                }
                EvalPolishTarget::MagpieChat { model_id } => polish_via_magpie(
                    &req.magpie_config,
                    model_id,
                    &asr_run.raw_transcript,
                    &req.context_profile,
                    &req.hotwords,
                )?,
            };

            let total_latency_ms = asr_run.asr_latency_ms + polish_latency_ms;
            let weights = compute_model_bundle_bytes(
                models_dir_ref,
                coreml_dir.as_deref(),
                &asr_run.asr_target,
                polish,
            );
            let metrics = req
                .expected_transcript
                .as_deref()
                .filter(|e| !e.trim().is_empty())
                .map(|expected| {
                    score_pipeline_utterance(
                        &asr_run.raw_transcript,
                        &polished_transcript,
                        expected,
                        req.verbatim_reference.as_deref(),
                    )
                });

            cells.push(EvalMatrixCellResult {
                pipeline_id: format_pipeline_id(&asr_run.asr_target, polish),
                pipeline_label: format_pipeline_label(&asr_run.asr_target, polish),
                asr_target: asr_run.asr_target.clone(),
                polish_target: polish.clone(),
                raw_transcript: asr_run.raw_transcript.clone(),
                polished_transcript,
                detected_language: asr_run.detected_language.clone(),
                asr_latency_ms: asr_run.asr_latency_ms,
                polish_latency_ms,
                total_latency_ms,
                weights,
                metrics,
            });
        }
    }

    Ok(UtteranceEvalReport {
        clip_id,
        audio_duration_ms,
        conditioned_audio: req.audio_needs_conditioning,
        expected_transcript: req.expected_transcript.clone(),
        verbatim_reference: req.verbatim_reference.clone(),
        asr_runs,
        cells,
    })
}

fn percentile_sorted(sorted: &[f64], pct: usize) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let n = sorted.len();
    if pct == 50 {
        if n % 2 == 1 {
            sorted[n / 2]
        } else {
            (sorted[n / 2 - 1] + sorted[n / 2]) * 0.5
        }
    } else {
        let idx = ((n * pct).saturating_sub(1) / 100).min(n - 1);
        sorted[idx]
    }
}

/// Evaluates a multi-clip dataset across `(ASR x Polish)`, loading each local model at most once,
/// computing micro-averaged corpus `100% - MER%`, `Zero-Edit %`, and `100% - Verbatim MER%`,
/// and emitting a [`ParetoBenchmarkChart`].
pub fn run_corpus_eval_matrix(
    req: &CorpusEvalRequest,
    host_bridge: Option<&dyn HostEvalBridge>,
) -> VoxResult<CorpusEvalReport> {
    if req.asr_targets.is_empty() || req.polish_targets.is_empty() {
        return Err(VoxError::InvalidValue {
            field: "corpus_eval_targets",
            reason: "both asr_targets and polish_targets must be non-empty".to_owned(),
        });
    }

    let base_dir = req.corpus_dir.clone().unwrap_or_else(|| PathBuf::from("."));
    let mut clips = if !req.clips.is_empty() {
        req.clips.clone()
    } else if let Some(ref dir) = req.corpus_dir {
        load_corpus_manifest(dir)?
    } else {
        return Err(VoxError::InvalidValue {
            field: "corpus_dir",
            reason: "either corpus_dir or clips must be provided".to_owned(),
        });
    };
    if let Some(cap) = req.max_clips {
        clips.truncate(cap);
    }
    if clips.is_empty() {
        return Err(VoxError::InvalidValue {
            field: "clips",
            reason: "corpus contains zero evaluation clips".to_owned(),
        });
    }

    let mut prepared_pcms: Vec<Vec<f32>> = Vec::with_capacity(clips.len());
    for clip in &clips {
        let audio_path = if Path::new(&clip.audio_relpath).is_absolute() {
            PathBuf::from(&clip.audio_relpath)
        } else {
            base_dir.join(&clip.audio_relpath)
        };
        let raw = read_eval_audio_16k_mono(&audio_path)?;
        prepared_pcms.push(prepare_audio_16k(&raw, clip.audio_needs_conditioning));
    }

    let (profile, bundles) = resolve_runtime_and_bundles(req.models_dir.as_deref())?;
    let models_dir_ref = req
        .models_dir
        .as_deref()
        .or_else(|| bundles.as_ref().map(|b| b.models_root.as_path()));
    let coreml_dir = req
        .coreml_dir
        .clone()
        .or_else(|| discover_coreml_models_dir(models_dir_ref));

    let unique_asrs = deduplicate_asr_targets(&req.asr_targets);
    let unique_polishes = deduplicate_polish_targets(&req.polish_targets);

    let clip_views: Vec<(&str, &[f32], &[String], Option<&str>)> = clips
        .iter()
        .zip(prepared_pcms.iter())
        .map(|(c, pcm)| {
            (
                c.clip_id.as_str(),
                pcm.as_slice(),
                c.hotwords.as_slice(),
                (!c.lang.trim().is_empty()).then_some(c.lang.as_str()),
            )
        })
        .collect();

    let mut asr_outputs_by_idx: Vec<Vec<AsrStageEvalResult>> =
        (0..clips.len()).map(|_| Vec::with_capacity(unique_asrs.len())).collect();

    for asr in &unique_asrs {
        let per_clip = execute_asr_on_clips(
            asr,
            &clip_views,
            &req.magpie_config,
            &profile,
            bundles.as_ref(),
            host_bridge,
        )?;
        for (c_idx, (raw_transcript, detected_language, asr_latency_ms)) in
            per_clip.into_iter().enumerate()
        {
            asr_outputs_by_idx[c_idx].push(AsrStageEvalResult {
                asr_target: asr.clone(),
                asr_id: asr.id_slug(),
                asr_label: asr.display_label(),
                raw_transcript,
                detected_language,
                asr_latency_ms,
            });
        }
    }

    let fast_engine = FastPolishEngine::new();
    let mut per_clip_cells: Vec<Vec<EvalMatrixCellResult>> = (0..clips.len())
        .map(|_| Vec::with_capacity(unique_asrs.len() * unique_polishes.len()))
        .collect();

    let mut pipelines = Vec::with_capacity(unique_asrs.len() * unique_polishes.len());
    let mut local_seeds = Vec::new();
    let mut cloud_seeds = Vec::new();

    for polish in &unique_polishes {
        let loaded_ncnn_slm: Option<Arc<FastPolishEngine>> = match polish {
            EvalPolishTarget::LocalSlm { backend } => {
                let needs_ncnn = match backend {
                    QwenBackendSelection::NcnnQwenInt8
                    | QwenBackendSelection::NcnnQwen35_2bInt8
                    | QwenBackendSelection::NcnnQwen35_4bInt8 => true,
                    QwenBackendSelection::Auto => {
                        !(host_bridge.is_some() && cfg!(target_os = "macos"))
                    }
                    QwenBackendSelection::CoreMlQwenAne
                    | QwenBackendSelection::CoreMlQwen3_4bAne => false,
                };
                if needs_ncnn {
                    Some(Arc::new(load_ncnn_polish_engine_strict(
                        *backend,
                        &profile,
                        bundles.as_ref(),
                    )?))
                } else {
                    None
                }
            }
            _ => None,
        };

        for (asr_idx, asr) in unique_asrs.iter().enumerate() {
            let weights = compute_model_bundle_bytes(
                models_dir_ref,
                coreml_dir.as_deref(),
                asr,
                polish,
            );
            let pipeline_id = format_pipeline_id(asr, polish);
            let pipeline_label = format_pipeline_label(asr, polish);

            let mut asr_lats = Vec::with_capacity(clips.len());
            let mut pol_lats = Vec::with_capacity(clips.len());
            let mut tot_lats = Vec::with_capacity(clips.len());

            let mut sum_mer_edits = 0_usize;
            let mut sum_mer_ref = 0_usize;
            let mut sum_cer_edits = 0_usize;
            let mut sum_cer_ref = 0_usize;
            let mut sum_wer_edits = 0_usize;
            let mut sum_wer_ref = 0_usize;
            let mut sum_verb_edits = 0_usize;
            let mut sum_verb_ref = 0_usize;
            let mut zero_edit_count = 0_usize;

            for (c_idx, clip) in clips.iter().enumerate() {
                let asr_run = &asr_outputs_by_idx[c_idx][asr_idx];
                let selected = match &clip.context_profile {
                    AppContextProfile::SelectedTextCommand { selected_text } => {
                        Some(selected_text.as_str())
                    }
                    _ => None,
                };
                let preq = build_polish_request(
                    &asr_run.raw_transcript,
                    &clip.context_profile,
                    &clip.lang,
                    selected,
                    &clip.hotwords,
                );

                let (polished_transcript, polish_latency_ms) = match polish {
                    EvalPolishTarget::BypassRaw => {
                        let t0 = Instant::now();
                        let r = fast_engine.polish_with_mode(&preq, QwenPolishMode::BypassRaw)?;
                        (r.polished_text, t0.elapsed().as_secs_f64() * 1_000.0)
                    }
                    EvalPolishTarget::DeterministicFastPolish => {
                        let t0 = Instant::now();
                        let r = fast_engine
                            .polish_with_mode(&preq, QwenPolishMode::OffDeterministicOnly)?;
                        (r.polished_text, t0.elapsed().as_secs_f64() * 1_000.0)
                    }
                    EvalPolishTarget::LocalSlm { backend } => {
                        if let Some(ref ncnn_eng) = loaded_ncnn_slm {
                            let t0 = Instant::now();
                            let r = ncnn_eng.polish_with_mode(&preq, QwenPolishMode::ForceOn)?;
                            (r.polished_text, t0.elapsed().as_secs_f64() * 1_000.0)
                        } else {
                            let bridge = host_bridge.ok_or_else(|| VoxError::ModelLoad {
                                model_id: backend.as_slug().to_owned(),
                                detail: format!(
                                    "SLM target '{}' requires macOS CoreML HostEvalBridge",
                                    backend.as_slug()
                                ),
                            })?;
                            polish_with_host_bridge(bridge, *backend, &preq)?
                        }
                    }
                    EvalPolishTarget::MagpieChat { model_id } => polish_via_magpie(
                        &req.magpie_config,
                        model_id,
                        &asr_run.raw_transcript,
                        &clip.context_profile,
                        &clip.hotwords,
                    )?,
                };

                let total_latency_ms = asr_run.asr_latency_ms + polish_latency_ms;
                asr_lats.push(asr_run.asr_latency_ms);
                pol_lats.push(polish_latency_ms);
                tot_lats.push(total_latency_ms);

                let metrics = score_pipeline_utterance(
                    &asr_run.raw_transcript,
                    &polished_transcript,
                    &clip.dictation_polished_ref,
                    clip.raw_verbatim_ref.as_deref(),
                );
                sum_mer_edits += metrics.mer.total_edits();
                sum_mer_ref += metrics.mer.ref_len;
                sum_cer_edits += metrics.cer.total_edits();
                sum_cer_ref += metrics.cer.ref_len;
                sum_wer_edits += metrics.wer.total_edits();
                sum_wer_ref += metrics.wer.ref_len;
                if let Some(ref vmer) = metrics.verbatim_mer {
                    sum_verb_edits += vmer.total_edits();
                    sum_verb_ref += vmer.ref_len;
                }
                if metrics.zero_edit {
                    zero_edit_count += 1;
                }

                per_clip_cells[c_idx].push(EvalMatrixCellResult {
                    pipeline_id: pipeline_id.clone(),
                    pipeline_label: pipeline_label.clone(),
                    asr_target: asr.clone(),
                    polish_target: polish.clone(),
                    raw_transcript: asr_run.raw_transcript.clone(),
                    polished_transcript,
                    detected_language: asr_run.detected_language.clone(),
                    asr_latency_ms: asr_run.asr_latency_ms,
                    polish_latency_ms,
                    total_latency_ms,
                    weights: weights.clone(),
                    metrics: Some(metrics),
                });
            }

            asr_lats.sort_by(f64::total_cmp);
            pol_lats.sort_by(f64::total_cmp);
            tot_lats.sort_by(f64::total_cmp);

            let p50_asr_ms = percentile_sorted(&asr_lats, 50);
            let p50_polish_ms = percentile_sorted(&pol_lats, 50);
            let p50_latency_ms = percentile_sorted(&tot_lats, 50);
            let p95_latency_ms = percentile_sorted(&tot_lats, 95);
            let min_latency_ms = tot_lats.first().copied().unwrap_or(0.0);
            let max_latency_ms = tot_lats.last().copied().unwrap_or(0.0);

            let corpus_mer_pct = if sum_mer_ref > 0 {
                (sum_mer_edits as f64 * 100.0) / (sum_mer_ref as f64)
            } else {
                0.0
            };
            let accuracy_pct = (100.0 - corpus_mer_pct).clamp(0.0, 100.0);

            let corpus_cer_pct = if sum_cer_ref > 0 {
                (sum_cer_edits as f64 * 100.0) / (sum_cer_ref as f64)
            } else {
                0.0
            };
            let corpus_wer_pct = if sum_wer_ref > 0 {
                (sum_wer_edits as f64 * 100.0) / (sum_wer_ref as f64)
            } else {
                0.0
            };
            let zero_edit_pct = (zero_edit_count as f64 * 100.0) / (clips.len() as f64);

            let verbatim_mer_pct = if sum_verb_ref > 0 {
                (sum_verb_edits as f64 * 100.0) / (sum_verb_ref as f64)
            } else {
                corpus_mer_pct
            };
            let verbatim_accuracy_pct = (100.0 - verbatim_mer_pct).clamp(0.0, 100.0);

            if let Some(weight_bytes) = weights.total_weight_bytes {
                local_seeds.push(ChartLocalSeed {
                    id: pipeline_id.clone(),
                    label: pipeline_label.clone(),
                    weight_bytes,
                    p50_latency_ms,
                    accuracy_pct,
                    zero_edit_pct,
                    verbatim_accuracy_pct,
                });
            } else {
                cloud_seeds.push(ChartCloudSeed {
                    id: pipeline_id.clone(),
                    label: pipeline_label.clone(),
                    p50_latency_ms,
                    accuracy_pct,
                    zero_edit_pct,
                    verbatim_accuracy_pct,
                });
            }

            pipelines.push(CorpusPipelineSummary {
                pipeline_id,
                pipeline_label,
                asr_target: asr.clone(),
                polish_target: polish.clone(),
                weights,
                clip_count: clips.len(),
                p50_asr_ms,
                p50_polish_ms,
                p50_latency_ms,
                p95_latency_ms,
                min_latency_ms,
                max_latency_ms,
                corpus_mer_pct,
                accuracy_pct,
                corpus_cer_pct,
                corpus_wer_pct,
                zero_edit_count,
                zero_edit_pct,
                verbatim_mer_pct,
                verbatim_accuracy_pct,
            });
        }
    }

    let mut per_clip_reports = Vec::with_capacity(clips.len());
    for (idx, clip) in clips.iter().enumerate() {
        per_clip_reports.push(UtteranceEvalReport {
            clip_id: clip.clip_id.clone(),
            audio_duration_ms: ((prepared_pcms[idx].len() as u64) * 1_000) / 16_000,
            conditioned_audio: clip.audio_needs_conditioning,
            expected_transcript: Some(clip.dictation_polished_ref.clone()),
            verbatim_reference: clip.raw_verbatim_ref.clone(),
            asr_runs: core::mem::take(&mut asr_outputs_by_idx[idx]),
            cells: core::mem::take(&mut per_clip_cells[idx]),
        });
    }

    let title = req
        .title
        .clone()
        .unwrap_or_else(|| "VoxFlow 评测帕累托图 · 权重体积对比端到端上屏准确率".to_owned());
    let subtitle = req.subtitle.clone().unwrap_or_else(|| {
        "横轴为本地驻留量化权重总大小对数坐标，右侧独立参考轨锚定未知权重的 Magpie 闭源模型天花板"
            .to_owned()
    });
    let chart = build_pareto_chart(title, subtitle, clips.len(), local_seeds, cloud_seeds);

    Ok(CorpusEvalReport {
        clip_count: clips.len(),
        pipelines,
        per_clip_reports,
        chart,
    })
}
