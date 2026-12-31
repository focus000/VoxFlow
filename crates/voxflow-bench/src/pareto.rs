use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use voxflow_asr::{NcnnSlmRewriter, NcnnSpeechEngine};
use voxflow_audio::read_wav_16khz_mono;
use voxflow_hw::{auto_profile, ModelBundlePaths, RuntimeProfile};
use voxflow_polish::Tier3SlmRewriter;
use voxflow_types::{
    AsrModelSelection, LexiconEntry, QwenBackendSelection, SampleRateHz, SpeechEngine, VoxError,
    VoxResult,
};

use crate::stats::{LatencyStats, ProcessMemorySnapshot, Sha256Hasher};

/// Single non-streaming ASR vertex benchmark result across `N >= 5` warm interleaved runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParetoAsrVertexResult {
    pub model_slug: String,
    pub clip_id: String,
    pub audio_duration_s: f64,
    pub push_stream_ms: LatencyStats,
    pub keyup_finalize_ms: LatencyStats,
    pub total_e2e_ms: LatencyStats,
    pub rtf: f64,
    pub background_pieces_decoded: usize,
    pub sample_transcript: String,
    pub consumed_bytes: u64,
    pub consumed_sha256: String,
    pub error_count: usize,
    pub limiter: String,
}

/// Homophone-correction SLM benchmark result across `N >= 5` warm trials.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParetoSlmVertexResult {
    pub backend_slug: String,
    pub input_text: String,
    pub output_text: String,
    pub latency_ms: LatencyStats,
    pub consumed_bytes: u64,
    pub consumed_sha256: String,
    pub error_count: usize,
    pub limiter: String,
}

/// Structured report for `voxflow-bench pareto-bench`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParetoBenchReport {
    pub cpu_brand: String,
    pub physical_big_cores: u32,
    pub logical_cores: u32,
    pub hardware_tier: String,
    pub warm_trials: usize,
    pub base_non_streaming_rss_mib: f64,
    pub asr_vertices: Vec<ParetoAsrVertexResult>,
    pub slm_vertices: Vec<ParetoSlmVertexResult>,
    pub total_errors: usize,
    pub peak_memory: ProcessMemorySnapshot,
}

fn discover_bench_bundles(profile: &RuntimeProfile) -> VoxResult<ModelBundlePaths> {
    let workspace_models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
    if std::env::var_os("VOXFLOW_MODELS_DIR").is_none()
        && workspace_models.join("test-wavs/Obama.wav").is_file()
    {
        return Ok(ModelBundlePaths::resolve(&workspace_models, profile));
    }
    ModelBundlePaths::auto_discover(profile)
}

fn load_16k_wav(path: &Path) -> VoxResult<Vec<f32>> {
    read_wav_16khz_mono(path)
}

fn run_single_utterance(
    engine: &mut NcnnSpeechEngine,
    pcm_16k: &[f32],
) -> VoxResult<(u128, u128, u128, usize, String)> {
    engine.reset_stream()?;
    let t_total = Instant::now();
    let t_push = Instant::now();
    for chunk in pcm_16k.chunks(1_280) {
        let partial = engine.push_audio(chunk, SampleRateHz::PCM_16KHZ)?;
        if partial.is_some() {
            return Err(VoxError::Inference {
                stage: "pareto_non_streaming_invariant",
                detail: "non-streaming Pareto engine emitted unexpected live partial".to_owned(),
            });
        }
    }
    let push_ns = t_push.elapsed().as_nanos();
    let bg_pieces = engine.finalized_piece_count();
    let t_fin = Instant::now();
    let tx = engine.finish_utterance()?;
    let fin_ns = t_fin.elapsed().as_nanos();
    let total_ns = t_total.elapsed().as_nanos();
    Ok((push_ns, fin_ns, total_ns, bg_pieces, tx.text))
}

/// Executes `N >= 5` warm interleaved trials across all installed non-streaming ASR and SLM Pareto vertices.
pub fn run_pareto_bench(warm_trials: usize) -> VoxResult<ParetoBenchReport> {
    let trials = warm_trials.max(5);
    let (caps, profile) = auto_profile()?;
    let bundles = discover_bench_bundles(&profile)?;

    let zh_pcm = load_16k_wav(&bundles.models_root.join("sense-voice-int8/test_wavs/zh.wav"))?;
    let en_pcm = load_16k_wav(&bundles.models_root.join("sense-voice-int8/test_wavs/en.wav"))?;
    let obama_all = load_16k_wav(&bundles.models_root.join("test-wavs/Obama.wav"))?;
    let obama_start = (20 * 16_000).min(obama_all.len());
    let obama_end = (obama_start + 35 * 16_000).min(obama_all.len());
    let obama_35s = obama_all[obama_start..obama_end].to_vec();

    let hotwords = [
        LexiconEntry::simple("VoxFlow"),
        LexiconEntry::simple("CoreML"),
        LexiconEntry::simple("chieftain"),
    ];

    let mut sense_engine = NcnnSpeechEngine::sense_voice_only(profile.clone(), &bundles)?;
    sense_engine.set_hotwords(&hotwords)?;
    let _ = run_single_utterance(&mut sense_engine, &zh_pcm)?;
    let base_non_streaming_rss_mib = ProcessMemorySnapshot::capture().vm_rss_mib;

    let mut engines: Vec<(AsrModelSelection, NcnnSpeechEngine, &'static str)> = vec![(
        AsrModelSelection::NcnnSenseVoiceInt8,
        sense_engine,
        "INT8 SANM encoder GEMM + L3/DRAM weight bandwidth across batch_threads",
    )];

    if bundles.has_qwen3_asr_0_6b() {
        let mut e06 = NcnnSpeechEngine::from_bundle(profile.clone(), &bundles)?;
        e06.set_model_selection(AsrModelSelection::NcnnQwen3Asr0_6bInt8)?;
        e06.set_hotwords(&hotwords)?;
        let _ = run_single_utterance(&mut e06, &zh_pcm)?;
        engines.push((
            AsrModelSelection::NcnnQwen3Asr0_6bInt8,
            e06,
            "321 MB Audio-ViT encoder + 28-layer Qwen3-0.6B INT8 autoregressive KV decode (DRAM BW bound)",
        ));
    }

    if bundles.has_qwen3_asr_1_7b() {
        let mut e17 = NcnnSpeechEngine::from_bundle(profile.clone(), &bundles)?;
        e17.set_model_selection(AsrModelSelection::NcnnQwen3Asr1_7bInt8)?;
        e17.set_hotwords(&hotwords)?;
        let _ = run_single_utterance(&mut e17, &zh_pcm)?;
        engines.push((
            AsrModelSelection::NcnnQwen3Asr1_7bInt8,
            e17,
            "591 MB Audio-ViT encoder + 28-layer 1.40 GiB Qwen3-1.7B WQ801 INT8 autoregressive decode (DRAM BW bound)",
        ));
    }

    let clips: [(&str, &[f32], fn(AsrModelSelection, &str) -> bool); 2] = [
        ("zh-5.6s", &zh_pcm, |_sel, text| {
            text.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
        }),
        ("en-chieftain-7.2s", &en_pcm, |sel, text| {
            let lower = text.to_ascii_lowercase();
            let has_qty = lower.contains("fifty") || lower.contains("50");
            if sel == AsrModelSelection::NcnnQwen3Asr1_7bInt8 {
                lower.contains("chieftain") && has_qty
            } else {
                lower.contains("chief") && has_qty
            }
        }),
    ];

    let combo_count = engines.len() * clips.len();
    let mut push_samples: Vec<Vec<u128>> = vec![Vec::with_capacity(trials); combo_count];
    let mut fin_samples: Vec<Vec<u128>> = vec![Vec::with_capacity(trials); combo_count];
    let mut tot_samples: Vec<Vec<u128>> = vec![Vec::with_capacity(trials); combo_count];
    let mut bg_counts = vec![0_usize; combo_count];
    let mut last_texts = vec![String::new(); combo_count];
    let mut errs = vec![0_usize; combo_count];
    let mut hashers: Vec<Sha256Hasher> = (0..combo_count).map(|_| Sha256Hasher::new()).collect();

    for _ in 0..trials {
        for (c_idx, &(_cid, pcm, validator)) in clips.iter().enumerate() {
            for (e_idx, (sel, eng, _lim)) in engines.iter_mut().enumerate() {
                let slot = e_idx * clips.len() + c_idx;
                let (p_ns, f_ns, t_ns, bg, text) = run_single_utterance(eng, pcm)?;
                hashers[slot].update(text.as_bytes());
                if !validator(*sel, &text) {
                    errs[slot] += 1;
                }
                push_samples[slot].push(p_ns);
                fin_samples[slot].push(f_ns);
                tot_samples[slot].push(t_ns);
                bg_counts[slot] = bg;
                last_texts[slot] = text;
            }
        }
    }

    let mut asr_vertices = Vec::with_capacity(combo_count + 1);
    let mut total_errors = 0_usize;

    for (e_idx, (sel, _eng, lim)) in engines.iter().enumerate() {
        for (c_idx, &(cid, pcm, _val)) in clips.iter().enumerate() {
            let slot = e_idx * clips.len() + c_idx;
            let dur_s = (pcm.len() as f64) / 16_000.0;
            let push_st = LatencyStats::from_nanos(&push_samples[slot]);
            let fin_st = LatencyStats::from_nanos(&fin_samples[slot]);
            let tot_st = LatencyStats::from_nanos(&tot_samples[slot]);
            let (consumed_bytes, consumed_sha256) = std::mem::take(&mut hashers[slot]).finalize_hex();
            total_errors += errs[slot];
            asr_vertices.push(ParetoAsrVertexResult {
                model_slug: sel.as_slug().to_owned(),
                clip_id: cid.to_owned(),
                audio_duration_s: dur_s,
                push_stream_ms: push_st,
                keyup_finalize_ms: fin_st.clone(),
                total_e2e_ms: tot_st.clone(),
                rtf: (tot_st.median_ms / 1_000.0) / dur_s.max(0.01),
                background_pieces_decoded: bg_counts[slot],
                sample_transcript: last_texts[slot].clone(),
                consumed_bytes,
                consumed_sha256,
                error_count: errs[slot],
                limiter: (*lim).to_owned(),
            });
        }
    }

    {
        let (_, sv_eng, sv_lim) = &mut engines[0];
        let _ = run_single_utterance(sv_eng, &obama_35s)?;
        let mut p_vec = Vec::with_capacity(trials);
        let mut f_vec = Vec::with_capacity(trials);
        let mut t_vec = Vec::with_capacity(trials);
        let mut bg_last = 0_usize;
        let mut txt_last = String::new();
        let mut ob_err = 0_usize;
        let mut h = Sha256Hasher::new();
        for _ in 0..trials {
            let (p_ns, f_ns, t_ns, bg, text) = run_single_utterance(sv_eng, &obama_35s)?;
            h.update(text.as_bytes());
            if bg == 0 || text.split_whitespace().count() < 35 {
                ob_err += 1;
            }
            p_vec.push(p_ns);
            f_vec.push(f_ns);
            t_vec.push(t_ns);
            bg_last = bg;
            txt_last = text;
        }
        total_errors += ob_err;
        let dur_s = (obama_35s.len() as f64) / 16_000.0;
        let tot_st = LatencyStats::from_nanos(&t_vec);
        let (cb, cs) = h.finalize_hex();
        asr_vertices.push(ParetoAsrVertexResult {
            model_slug: "ncnn-sense-voice-int8-long-piece-chunker".to_owned(),
            clip_id: "obama-35.0s-multipiece".to_owned(),
            audio_duration_s: dur_s,
            push_stream_ms: LatencyStats::from_nanos(&p_vec),
            keyup_finalize_ms: LatencyStats::from_nanos(&f_vec),
            total_e2e_ms: tot_st.clone(),
            rtf: (tot_st.median_ms / 1_000.0) / dur_s,
            background_pieces_decoded: bg_last,
            sample_transcript: txt_last,
            consumed_bytes: cb,
            consumed_sha256: cs,
            error_count: ob_err,
            limiter: (*sv_lim).to_owned(),
        });
    }

    drop(engines);

    let mut slm_vertices = Vec::new();
    let homophone_prompt = "嗯帮我看一下这个磨型的笑果和借口文档";
    for (backend, expect_homophone, lim) in [
        (
            QwenBackendSelection::NcnnQwen35_4bInt8,
            true,
            "4.80 GiB Qwen3.5-4B INT8 GatedDeltaNet + Attention hybrid token decode (DRAM memory bandwidth bound)",
        ),
        (
            QwenBackendSelection::NcnnQwen35_2bInt8,
            true,
            "1.46 GiB Qwen3.5-2B INT8 GatedDeltaNet + Attention hybrid token decode (DRAM memory bandwidth bound)",
        ),
        (
            QwenBackendSelection::NcnnQwenInt8,
            false,
            "468 MB Qwen3-0.6B INT8 28-layer token decode (L3/DRAM memory bandwidth bound)",
        ),
    ] {
        let Some(rw) =
            NcnnSlmRewriter::from_models_dir_for_backend(&profile, &bundles.models_root, backend)
        else {
            continue;
        };
        let _ = rw.preload()?;
        let _ = rw.polish_dictation(1, homophone_prompt, "zh-CN", 8_000);
        let mut lat_ns = Vec::with_capacity(trials);
        let mut slm_err = 0_usize;
        let mut last_out = String::new();
        let mut h = Sha256Hasher::new();
        for _ in 0..trials {
            let t0 = Instant::now();
            let out = rw
                .polish_dictation(1, homophone_prompt, "zh-CN", 8_000)
                .unwrap_or_default();
            let dt = t0.elapsed().as_nanos();
            h.update(out.as_bytes());
            if out.trim().is_empty()
                || (expect_homophone && (!out.contains("模型") || !out.contains("接口")))
            {
                slm_err += 1;
            }
            lat_ns.push(dt);
            last_out = out;
        }
        total_errors += slm_err;
        let (cb, cs) = h.finalize_hex();
        slm_vertices.push(ParetoSlmVertexResult {
            backend_slug: backend.as_slug().to_owned(),
            input_text: homophone_prompt.to_owned(),
            output_text: last_out,
            latency_ms: LatencyStats::from_nanos(&lat_ns),
            consumed_bytes: cb,
            consumed_sha256: cs,
            error_count: slm_err,
            limiter: lim.to_owned(),
        });
    }

    let report = ParetoBenchReport {
        cpu_brand: caps.cpu_brand,
        physical_big_cores: caps.physical_big_cores,
        logical_cores: caps.logical_cores,
        hardware_tier: format!("{:?}", profile.tier),
        warm_trials: trials,
        base_non_streaming_rss_mib,
        asr_vertices,
        slm_vertices,
        total_errors,
        peak_memory: ProcessMemorySnapshot::capture(),
    };

    if total_errors > 0 {
        eprintln!("{}", render_pareto_bench(&report));
        return Err(VoxError::Inference {
            stage: "pareto_bench_assertions",
            detail: format!("pareto-bench observed {total_errors} transcript/polish accuracy errors"),
        });
    }

    Ok(report)
}

/// Formats [`ParetoBenchReport`] as a tabular plain-text report.
pub fn render_pareto_bench(report: &ParetoBenchReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "=== VoxFlow Non-Streaming Pareto Benchmark (N={} interleaved warm trials) ===\n\
         Host: {} ({} big / {} logical cores, tier={})\n\
         Base Non-Streaming RSS: {:.1} MiB | Peak Suite HWM: {:.1} MiB | Errors: {}\n\n",
        report.warm_trials,
        report.cpu_brand,
        report.physical_big_cores,
        report.logical_cores,
        report.hardware_tier,
        report.base_non_streaming_rss_mib,
        report.peak_memory.vm_hwm_mib,
        report.total_errors
    ));

    out.push_str(&format!(
        "{:<40} | {:<22} | {:>10} | {:>18} | {:>7} | {:>4}\n",
        "ASR Vertex", "Clip", "KeyUp (ms)", "Total Median [Min..Max]", "RTF", "Pcs"
    ));
    out.push_str(&"-".repeat(116));
    out.push('\n');
    for v in &report.asr_vertices {
        out.push_str(&format!(
            "{:<40} | {:<22} | {:>7.1} ms | {:>7.1} [{:.1}..{:.1}] ms | {:>7.4} | {:>4}\n  tx: {}\n  lim: {}\n",
            v.model_slug,
            v.clip_id,
            v.keyup_finalize_ms.median_ms,
            v.total_e2e_ms.median_ms,
            v.total_e2e_ms.min_ms,
            v.total_e2e_ms.max_ms,
            v.rtf,
            v.background_pieces_decoded,
            v.sample_transcript,
            v.limiter
        ));
    }

    if !report.slm_vertices.is_empty() {
        out.push_str("\n--- Post-ASR Homophone & Cleanup SLM Vertices ---\n");
        for s in &report.slm_vertices {
            out.push_str(&format!(
                "{:<28} | median {:.1} ms [{:.1}..{:.1} ms] | out='{}'\n  lim: {}\n",
                s.backend_slug,
                s.latency_ms.median_ms,
                s.latency_ms.min_ms,
                s.latency_ms.max_ms,
                s.output_text,
                s.limiter
            ));
        }
    }
    out
}
