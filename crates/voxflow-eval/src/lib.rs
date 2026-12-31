#![forbid(unsafe_code)]

//! Pure-Rust multi-model ASR + SLM evaluation matrix, `yetone/magpie` speech/chat gateway client,
//! 235-clip open-source corpus hydrator, Weight-vs-Accuracy Pareto SVG/HTML renderer, and
//! privacy-guarded local/HuggingFace feedback case packager.

pub mod chart;
pub mod corpus;
pub mod crypto_util;
pub mod feedback;
pub mod magpie;
pub mod matrix;
pub mod scoring;
pub mod weights;

pub use chart::{
    build_pareto_chart, render_pareto_html, render_pareto_svg, ChartCloudRef, ChartCloudSeed,
    ChartLocalPoint, ChartLocalSeed, ChartYMetric, ParetoBenchmarkChart,
};
pub use corpus::{
    clean_disfluency_verbatim, hydrate_open_corpus, load_corpus_manifest,
    map_voice_arena_domain_to_profile, save_corpus_manifest, strip_cjk_interword_spaces,
    EvalClipManifestEntry, FetchCorpusOptions, HydrateCorpusReport, OpenCorpusSlice,
};
pub use crypto_util::{
    base64_decode, base64_encode, ensure_dir_with_mode, read_eval_audio_16k_mono,
    resolve_default_eval_set_dir, resolve_default_state_dir, sha256_file, sha256_hex,
    transcode_bytes_to_canonical_16k_wav, unix_now_ms, write_bytes_atomic,
    write_lossless_16k_flac_or_wav, Sha256Hasher,
};
pub use feedback::{
    list_saved_feedback_cases, save_feedback_case, scrub_sensitive_paths_and_tokens,
    upload_case_to_hf_dataset, FeedbackErrorTag, HfUploadReceipt, SaveEvalCaseRequest,
    SavedEvalCaseMetadata, SavedEvalCaseReceipt,
};
pub use magpie::{
    discover_magpie_models, load_workbench_config, polish_via_magpie, save_workbench_config,
    transcribe_via_magpie, DebugWorkbenchConfig, MagpieAudioTransport, MagpieDiscoveryReport,
    MagpieGatewayConfig, MagpieModelEntry, MagpieTranscribeRequest, MagpieTranscribeResponse,
    DEBUG_WORKBENCH_CONFIG_FILENAME, DEFAULT_MAGPIE_API_KEY, DEFAULT_MAGPIE_BASE_URL,
    DEFAULT_MAGPIE_TIMEOUT_MS,
};
pub use matrix::{
    run_corpus_eval_matrix, run_utterance_eval_matrix, AsrStageEvalResult, CorpusEvalReport,
    CorpusEvalRequest, CorpusPipelineSummary, EvalMatrixCellResult, HostEvalBridge,
    UtteranceEvalReport, UtteranceEvalRequest,
};
pub use scoring::{
    compute_cer, compute_mer, compute_wer, is_cjk_or_east_asian_scalar, score_pipeline_utterance,
    score_utterance, tokenize_mixed_cjk_latin, tokenize_normalized_chars,
    tokenize_normalized_words, ScoreTextRequest, TextErrorScore, UtteranceEvalMetrics,
};
pub use weights::{
    compute_asr_bundle_bytes, compute_model_bundle_bytes, compute_slm_bundle_bytes,
    discover_coreml_models_dir, EvalAsrTarget, EvalPolishTarget, PipelineWeightSummary,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use voxflow_audio::{encode_wav_bytes, SampleRateHz, WavSampleFormat};
    use voxflow_types::{AppContextProfile, AsrModelSelection, QwenBackendSelection, VoxError};

    static ENV_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn make_sine_16k(duration_ms: u32, amp: f32) -> Vec<f32> {
        let n = ((16_000_u64 * u64::from(duration_ms)) / 1_000) as usize;
        (0..n)
            .map(|i| {
                let t = (i as f32) / 16_000.0;
                amp * (2.0 * core::f32::consts::PI * 440.0 * t).sin()
            })
            .collect()
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String, Vec<u8>) {
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4_096];
        let mut header_end = None;
        let mut content_len = 0_usize;

        loop {
            let Ok(n) = stream.read(&mut chunk) else {
                break;
            };
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if header_end.is_none() {
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = Some(pos);
                    let hdr = String::from_utf8_lossy(&buf[..pos]);
                    for line in hdr.lines() {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                content_len = v.trim().parse::<usize>().unwrap_or(0);
                            }
                        }
                    }
                }
            }
            if let Some(pos) = header_end {
                if buf.len() >= pos + 4 + content_len {
                    break;
                }
            }
        }

        let sep = header_end.unwrap_or(buf.len());
        let hdr_str = String::from_utf8_lossy(&buf[..sep]).into_owned();
        let req_line = hdr_str.lines().next().unwrap_or("").to_owned();
        let body = if sep + 4 <= buf.len() {
            buf[sep + 4..].to_vec()
        } else {
            Vec::new()
        };
        (req_line, hdr_str, body)
    }

    fn write_http_response(
        stream: &mut std::net::TcpStream,
        status: u16,
        content_type: &str,
        body: &[u8],
    ) {
        let head = format!(
            "HTTP/1.1 {status} OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
    }

    #[test]
    fn mixed_cjk_latin_mer_cer_wer_and_dual_reference_scoring() {
        let code_switch_ref = "把云端CI推到GitHub发个Release";
        let code_switch_hyp = "把云端 ci 推到 github，发个 release！";
        let toks = tokenize_mixed_cjk_latin(code_switch_ref);
        assert_eq!(
            toks,
            vec!["把", "云", "端", "ci", "推", "到", "github", "发", "个", "release"]
        );

        let exact_metrics = score_utterance(code_switch_hyp, code_switch_ref, None);
        assert_eq!(exact_metrics.mer.ref_len, 10);
        assert_eq!(exact_metrics.mer.total_edits(), 0);
        assert!((exact_metrics.mer.error_rate_pct - 0.0).abs() < 1e-9);
        assert!((exact_metrics.mer.accuracy_pct - 100.0).abs() < 1e-9);
        assert!(exact_metrics.zero_edit);

        let one_sub_hyp = "把云端CD推到GitHub发个Release";
        let sub_metrics = score_utterance(one_sub_hyp, code_switch_ref, None);
        assert_eq!(sub_metrics.mer.substitutions, 1);
        assert_eq!(sub_metrics.mer.insertions, 0);
        assert_eq!(sub_metrics.mer.deletions, 0);
        assert!((sub_metrics.mer.error_rate_pct - 10.0).abs() < 1e-6);
        assert!((sub_metrics.mer.accuracy_pct - 90.0).abs() < 1e-6);
        assert!(!sub_metrics.zero_edit);

        let zh_only = score_utterance("今天下午５点发版。", "今天下午5点发版", None);
        assert!(zh_only.zero_edit);
        assert_eq!(zh_only.cer.ref_len, 8);
        assert_eq!(zh_only.cer.total_edits(), 0);

        let en_only = score_utterance(
            "I'm shipping $58,000 today.",
            "i’m shipping 58000 today",
            None,
        );
        assert!(en_only.zero_edit);
        assert_eq!(en_only.wer.ref_len, 4);
        assert_eq!(en_only.wer.total_edits(), 0);

        let dual = score_pipeline_utterance(
            "um send it at three wait no four pm",
            "Send it at 4 PM.",
            "Send it at 4 PM.",
            Some("um send it at three wait no four pm"),
        );
        assert!(dual.zero_edit);
        assert!((dual.mer.accuracy_pct - 100.0).abs() < 1e-9);
        let vmer = dual.verbatim_mer.expect("verbatim_mer present");
        assert_eq!(vmer.total_edits(), 0);
        assert!((vmer.accuracy_pct - 100.0).abs() < 1e-9);
    }

    #[test]
    fn magpie_auto_transport_selection_and_mock_http_gateway_matrix() {
        assert_eq!(
            MagpieAudioTransport::auto_for_model("qwen-cn/qwen3-asr-flash"),
            MagpieAudioTransport::ChatInputAudio { use_data_uri: true }
        );
        assert_eq!(
            MagpieAudioTransport::auto_for_model("qwen3-omni-flash"),
            MagpieAudioTransport::ChatInputAudio { use_data_uri: true }
        );
        assert_eq!(
            MagpieAudioTransport::auto_for_model("google/gemini-2.5-flash"),
            MagpieAudioTransport::ChatInputAudio {
                use_data_uri: false
            }
        );
        assert_eq!(
            MagpieAudioTransport::auto_for_model("google/models/gemini-transcribe-1"),
            MagpieAudioTransport::AudioTranscriptions
        );
        assert_eq!(
            MagpieAudioTransport::auto_for_model("openai/gpt-4o-transcribe"),
            MagpieAudioTransport::AudioTranscriptions
        );
        assert_eq!(
            MagpieAudioTransport::auto_for_model("volcengine/doubao-seed-asr-2.0"),
            MagpieAudioTransport::AudioTranscriptions
        );

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock Magpie listener");
        let addr = listener.local_addr().unwrap();
        let seen_transcriptions = Arc::new(AtomicUsize::new(0));
        let seen_qwen_data_uri = Arc::new(AtomicUsize::new(0));
        let seen_gemini_bare_b64 = Arc::new(AtomicUsize::new(0));
        let seen_polish = Arc::new(AtomicUsize::new(0));

        let st_tx = Arc::clone(&seen_transcriptions);
        let st_qwen = Arc::clone(&seen_qwen_data_uri);
        let st_gem = Arc::clone(&seen_gemini_bare_b64);
        let st_pol = Arc::clone(&seen_polish);

        let server = thread::spawn(move || {
            for _ in 0..8 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let (req_line, hdrs, body) = read_http_request(&mut stream);
                assert!(
                    hdrs.to_ascii_lowercase()
                        .contains("authorization: bearer magpie-voxflow"),
                    "missing magpie-voxflow bearer auth in:\n{hdrs}"
                );

                if req_line.starts_with("GET /api/hello ") {
                    write_http_response(
                        &mut stream,
                        200,
                        "application/json",
                        br#"{"name":"magpie","version":"0.9.4"}"#,
                    );
                } else if req_line.starts_with("GET /v1/models?kind=transcription ") {
                    write_http_response(
                        &mut stream,
                        200,
                        "application/json",
                        br#"{"data":[{"id":"openai/gpt-4o-transcribe","owned_by":"openai"}]}"#,
                    );
                } else if req_line.starts_with("GET /v1/models ") {
                    write_http_response(
                        &mut stream,
                        200,
                        "application/json",
                        br#"{"data":[{"id":"qwen-cn/qwen3-asr-flash"},{"id":"google/gemini-2.5-flash"},{"id":"openai/gpt-4.1-mini"}]}"#,
                    );
                } else if req_line.starts_with("POST /v1/audio/transcriptions ") {
                    assert!(
                        body.windows(4).any(|w| w == b"RIFF"),
                        "multipart body must contain RIFF WAV bytes"
                    );
                    st_tx.fetch_add(1, Ordering::SeqCst);
                    write_http_response(
                        &mut stream,
                        200,
                        "application/json",
                        r#"{"text":"嗯把借口文档推到给特哈布","language":"zh"}"#.as_bytes(),
                    );
                } else if req_line.starts_with("POST /v1/chat/completions ") {
                    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    let model = parsed.get("model").and_then(|v| v.as_str()).unwrap_or("");
                    if model == "qwen-cn/qwen3-asr-flash" {
                        let audio_data = parsed["messages"][0]["content"][1]["input_audio"]["data"]
                            .as_str()
                            .unwrap();
                        assert!(
                            audio_data.starts_with("data:audio/wav;base64,"),
                            "qwen3-asr-flash must send data: URI"
                        );
                        let b64 = audio_data.trim_start_matches("data:audio/wav;base64,");
                        let wav = base64_decode(b64).unwrap();
                        assert!(wav.starts_with(b"RIFF"));
                        st_qwen.fetch_add(1, Ordering::SeqCst);
                        write_http_response(
                            &mut stream,
                            200,
                            "application/json",
                            r#"{"choices":[{"message":{"content":"把接口文档推到 GitHub"}}]}"#.as_bytes(),
                        );
                    } else if model == "google/gemini-2.5-flash" {
                        let audio_data = parsed["messages"][0]["content"][1]["input_audio"]["data"]
                            .as_str()
                            .unwrap();
                        assert!(
                            !audio_data.starts_with("data:"),
                            "gemini-2.5-flash must send bare base64 without data: prefix"
                        );
                        let wav = base64_decode(audio_data).unwrap();
                        assert!(wav.starts_with(b"RIFF"));
                        st_gem.fetch_add(1, Ordering::SeqCst);
                        write_http_response(
                            &mut stream,
                            200,
                            "application/json",
                            r#"{"choices":[{"message":{"content":"把接口文档推到 GitHub。"}}]}"#.as_bytes(),
                        );
                    } else {
                        st_pol.fetch_add(1, Ordering::SeqCst);
                        write_http_response(
                            &mut stream,
                            200,
                            "application/json",
                            r#"{"choices":[{"message":{"content":"<think>check</think>把接口文档推到 GitHub。"}}]}"#.as_bytes(),
                        );
                    }
                }
            }
        });

        let cfg = MagpieGatewayConfig {
            base_url: format!("http://{addr}/v1"),
            api_key: DEFAULT_MAGPIE_API_KEY.to_owned(),
            timeout_ms: 5_000,
        };
        let disc = discover_magpie_models(&cfg).expect("discover magpie models");
        assert_eq!(disc.gateway_name.as_deref(), Some("magpie"));
        assert_eq!(disc.gateway_version.as_deref(), Some("0.9.4"));
        assert_eq!(disc.transcription_models.len(), 1);
        assert_eq!(disc.audio_chat_models.len(), 2);
        assert_eq!(disc.chat_models.len(), 3);

        let pcm = make_sine_16k(200, 0.25);
        let qwen_tx = transcribe_via_magpie(
            &cfg,
            &MagpieTranscribeRequest {
                model_id: "qwen-cn/qwen3-asr-flash",
                samples_16k: &pcm,
                transport_override: None,
                language: None,
                hotwords: &[],
            },
        )
        .expect("qwen3-asr-flash chat input_audio");
        assert_eq!(qwen_tx.text, "把接口文档推到 GitHub");

        let gem_tx = transcribe_via_magpie(
            &cfg,
            &MagpieTranscribeRequest {
                model_id: "google/gemini-2.5-flash",
                samples_16k: &pcm,
                transport_override: None,
                language: None,
                hotwords: &[],
            },
        )
        .expect("gemini-2.5-flash bare b64 input_audio");
        assert_eq!(gem_tx.text, "把接口文档推到 GitHub。");

        struct MockHostBridge {
            asr_calls: AtomicUsize,
        }
        impl HostEvalBridge for MockHostBridge {
            fn transcribe_host_asr(
                &self,
                _selection: AsrModelSelection,
                _samples_16k: &[f32],
                _hotwords: &[String],
            ) -> voxflow_types::VoxResult<(String, Option<String>, f64)> {
                self.asr_calls.fetch_add(1, Ordering::SeqCst);
                Ok(("嗯把借口文档推到给特哈布".to_owned(), Some("zh".to_owned()), 14.0))
            }

            fn polish_host_slm(
                &self,
                _backend: QwenBackendSelection,
                _raw_text: &str,
                _profile: &AppContextProfile,
                _selected_text: Option<&str>,
            ) -> voxflow_types::VoxResult<(String, f64)> {
                Ok(("把接口文档推到 GitHub。".to_owned(), 42.0))
            }
        }

        let bridge = MockHostBridge {
            asr_calls: AtomicUsize::new(0),
        };
        let matrix_rep = run_utterance_eval_matrix(
            &UtteranceEvalRequest {
                clip_id: "mock-utt-1".to_owned(),
                samples_16k: pcm,
                audio_path: None,
                audio_needs_conditioning: true,
                asr_targets: vec![
                    EvalAsrTarget::Local {
                        selection: AsrModelSelection::CoreMlSenseVoiceAne,
                    },
                    EvalAsrTarget::Magpie {
                        model_id: "openai/gpt-4o-transcribe".to_owned(),
                        transport: None,
                    },
                ],
                polish_targets: vec![
                    EvalPolishTarget::DeterministicFastPolish,
                    EvalPolishTarget::MagpieChat {
                        model_id: "openai/gpt-4.1-mini".to_owned(),
                    },
                ],
                context_profile: AppContextProfile::ProseDocument,
                locale: "zh-CN".to_owned(),
                selected_text: None,
                hotwords: vec!["GitHub".to_owned()],
                expected_transcript: Some("把接口文档推到 GitHub。".to_owned()),
                verbatim_reference: None,
                magpie_config: cfg,
                models_dir: None,
                coreml_dir: None,
            },
            Some(&bridge),
        )
        .expect("run utterance matrix");

        server.join().unwrap();

        assert_eq!(
            bridge.asr_calls.load(Ordering::SeqCst),
            1,
            "Host ASR must execute strictly once and share cached raw transcript across 2 polish targets"
        );
        assert_eq!(seen_transcriptions.load(Ordering::SeqCst), 1);
        assert_eq!(seen_qwen_data_uri.load(Ordering::SeqCst), 1);
        assert_eq!(seen_gemini_bare_b64.load(Ordering::SeqCst), 1);
        assert_eq!(seen_polish.load(Ordering::SeqCst), 2);
        assert_eq!(matrix_rep.cells.len(), 4);

        let local_cell = &matrix_rep.cells[0];
        assert!(!local_cell.weights.is_cloud_reference);
        assert!(local_cell.weights.total_weight_bytes.unwrap() > 100_000_000);
        assert!(local_cell.metrics.as_ref().unwrap().zero_edit);

        let magpie_cell = &matrix_rep.cells[1];
        assert!(magpie_cell.weights.is_cloud_reference);
        assert_eq!(magpie_cell.weights.total_weight_bytes, None);
    }

    #[test]
    fn pareto_chart_identifies_monotonic_frontier_deoverlaps_labels_and_renders_svg_html() {
        let local_seeds = vec![
            ChartLocalSeed {
                id: "sv-ane-fast".to_owned(),
                label: "SenseVoice ANE + FastPolish".to_owned(),
                weight_bytes: 219_152_384,
                p50_latency_ms: 14.3,
                accuracy_pct: 94.8,
                zero_edit_pct: 71.5,
                verbatim_accuracy_pct: 95.1,
            },
            ChartLocalSeed {
                id: "sv-ncnn-dominated".to_owned(),
                label: "SenseVoice ncnn + FastPolish".to_owned(),
                weight_bytes: 233_874_624,
                p50_latency_ms: 76.9,
                accuracy_pct: 94.5,
                zero_edit_pct: 70.8,
                verbatim_accuracy_pct: 95.1,
            },
            ChartLocalSeed {
                id: "sv-ncnn-bypass-close".to_owned(),
                label: "SenseVoice ncnn + Bypass".to_owned(),
                weight_bytes: 233_874_624,
                p50_latency_ms: 76.5,
                accuracy_pct: 94.4,
                zero_edit_pct: 68.0,
                verbatim_accuracy_pct: 95.1,
            },
            ChartLocalSeed {
                id: "qasr-06-fast".to_owned(),
                label: "Qwen3-ASR-0.6B + FastPolish".to_owned(),
                weight_bytes: 1_156_069_634,
                p50_latency_ms: 770.0,
                accuracy_pct: 96.4,
                zero_edit_pct: 73.8,
                verbatim_accuracy_pct: 96.9,
            },
            ChartLocalSeed {
                id: "qasr17-q4b".to_owned(),
                label: "Qwen3-ASR-1.7B + Qwen3-4B".to_owned(),
                weight_bytes: 5_831_586_236,
                p50_latency_ms: 3_290.0,
                accuracy_pct: 98.4,
                zero_edit_pct: 80.4,
                verbatim_accuracy_pct: 97.9,
            },
        ];
        let cloud_seeds = vec![
            ChartCloudSeed {
                id: "magpie-doubao".to_owned(),
                label: "Doubao Seed-ASR 2.0".to_owned(),
                p50_latency_ms: 520.0,
                accuracy_pct: 98.5,
                zero_edit_pct: 80.8,
                verbatim_accuracy_pct: 98.6,
            },
            ChartCloudSeed {
                id: "magpie-gpt4o".to_owned(),
                label: "GPT-4o Transcribe".to_owned(),
                p50_latency_ms: 980.0,
                accuracy_pct: 98.45,
                zero_edit_pct: 79.9,
                verbatim_accuracy_pct: 98.1,
            },
        ];

        let chart = build_pareto_chart(
            "VoxFlow Pareto Test",
            "Log10 weight vs accuracy",
            235,
            local_seeds,
            cloud_seeds,
        );
        assert_eq!(
            chart.pareto_accuracy_ids,
            vec![
                "sv-ane-fast".to_owned(),
                "qasr-06-fast".to_owned(),
                "qasr17-q4b".to_owned()
            ]
        );

        let dominated = chart
            .local_points
            .iter()
            .find(|p| p.id == "sv-ncnn-dominated")
            .unwrap();
        assert!(!dominated.is_pareto_accuracy);

        let left_ys: Vec<f64> = chart
            .local_points
            .iter()
            .filter(|p| !p.anchor_end)
            .map(|p| p.label_y)
            .collect();
        for i in 0..left_ys.len() {
            for j in (i + 1)..left_ys.len() {
                assert!(
                    (left_ys[i] - left_ys[j]).abs() >= 19.9,
                    "left labels overlapped: {} vs {}",
                    left_ys[i],
                    left_ys[j]
                );
            }
        }
        assert!(
            (chart.cloud_refs[0].label_y - chart.cloud_refs[1].label_y).abs() >= 17.9,
            "cloud rail labels must de-overlap"
        );

        let svg = render_pareto_svg(&chart, ChartYMetric::Accuracy);
        assert!(svg.starts_with("<svg "));
        assert!(svg.trim_end().ends_with("</svg>"));
        assert!(svg.contains("Magpie 闭源云端参考轨"));
        assert!(svg.contains("<path d=\"M "));

        let html = render_pareto_html(&chart);
        assert!(html.contains("<!doctype html>"));
        assert!(html.contains("100% - MER% 上屏准确率"));
        assert!(html.contains("Zero-Edit 整句免改率"));
        assert!(html.contains("100% - Verbatim 逐字准确率"));
        assert!(html.contains("Doubao Seed-ASR 2.0"));
    }

    #[test]
    fn open_corpus_235_quotas_and_idempotent_mock_hydration() {
        let total: usize = OpenCorpusSlice::ALL
            .iter()
            .map(|s| s.default_clip_count())
            .sum();
        assert_eq!(total, 235);

        let commercial_total: usize = OpenCorpusSlice::ALL
            .iter()
            .filter(|s| s.commercial_ok())
            .map(|s| s.default_clip_count())
            .sum();
        assert_eq!(commercial_total, 170);

        assert_eq!(
            strip_cjk_interword_spaces("甚至  出现  交易  几乎  停滞  的  情况"),
            "甚至出现交易几乎停滞的情况"
        );
        assert_eq!(
            strip_cjk_interword_spaces("把 open source 推到 GitHub"),
            "把open source推到GitHub"
        );
        assert_eq!(
            map_voice_arena_domain_to_profile("code"),
            AppContextProfile::CodeIde {
                language_hint: None
            }
        );
        assert_eq!(
            map_voice_arena_domain_to_profile("email"),
            AppContextProfile::Email
        );
        assert_eq!(
            map_voice_arena_domain_to_profile("work_chat"),
            AppContextProfile::ChatMessaging
        );

        let _env_guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let wav_bytes = encode_wav_bytes(
            &make_sine_16k(250, 0.2),
            SampleRateHz::PCM_16KHZ,
            1,
            WavSampleFormat::Pcm16Le,
        )
        .unwrap();
        let audio_downloads = Arc::new(AtomicUsize::new(0));
        let dl_counter = Arc::clone(&audio_downloads);

        let server = thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let (req_line, _, _) = read_http_request(&mut stream);
                if req_line.contains("/rows?") {
                    let body = format!(
                        r#"{{"rows":[{{"row":{{"text":"甚至  出现  交易","audio":[{{"src":"http://{addr}/clip1.wav","type":"audio/wav"}}]}}}},{{"row":{{"spoken_text":"um ship code","intended_text":"Ship code.","domain":"code","audio":[{{"src":"http://{addr}/clip1.wav","type":"audio/wav"}}]}}}}]}}"#
                    );
                    write_http_response(&mut stream, 200, "application/json", body.as_bytes());
                } else if req_line.contains("/clip1.wav") {
                    dl_counter.fetch_add(1, Ordering::SeqCst);
                    write_http_response(&mut stream, 200, "audio/wav", &wav_bytes);
                }
            }
        });

        let tmp_dir = env::temp_dir().join(format!("vf-eval-corpus-test-{}", unix_now_ms()));
        env::set_var("VOXFLOW_HF_DATASETS_SERVER_URL", format!("http://{addr}"));

        let first = hydrate_open_corpus(
            &tmp_dir,
            &FetchCorpusOptions {
                slices_filter: vec![OpenCorpusSlice::ZhCleanAishell],
                max_clips_per_slice: Some(1),
                commercial_only: true,
            },
        )
        .expect("first corpus hydration");
        assert_eq!(first.total_clips, 1);
        assert_eq!(first.downloaded_clips, 1);
        assert_eq!(first.reused_cached_clips, 0);

        let second = hydrate_open_corpus(
            &tmp_dir,
            &FetchCorpusOptions {
                slices_filter: vec![OpenCorpusSlice::ZhCleanAishell],
                max_clips_per_slice: Some(1),
                commercial_only: true,
            },
        )
        .expect("second idempotent corpus hydration");
        env::remove_var("VOXFLOW_HF_DATASETS_SERVER_URL");
        drop(server);

        assert_eq!(second.total_clips, 1);
        assert_eq!(second.downloaded_clips, 0);
        assert_eq!(second.reused_cached_clips, 1);
        assert_eq!(
            audio_downloads.load(Ordering::SeqCst),
            1,
            "second hydrate_open_corpus run must verify SHA-256 and download 0 clips"
        );

        let manifest = load_corpus_manifest(&tmp_dir).unwrap();
        assert_eq!(manifest[0].dictation_polished_ref, "甚至出现交易");
        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn secure_field_hard_reject_flac_roundtrip_context_redaction_and_hf_home_unset_upload() {
        let _env_guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp_eval = env::temp_dir().join(format!("vf-eval-fb-test-{}", unix_now_ms()));

        let secure_req = SaveEvalCaseRequest {
            eval_set_dir: Some(tmp_eval.clone()),
            case_id: Some("must-not-exist".to_owned()),
            is_secure_field: true,
            include_app_context: true,
            dsp_pcm_16k: make_sine_16k(300, 0.3),
            dsp_audio_path: None,
            raw_mic_pcm_16k: None,
            raw_mic_audio_path: None,
            raw_transcript: "secret123".to_owned(),
            polished_output: "secret123".to_owned(),
            expected_exact: "secret123".to_owned(),
            error_tags: vec![FeedbackErrorTag::Homophone],
            notes: String::new(),
            lang: "en-US".to_owned(),
            context_profile: AppContextProfile::ProseDocument,
            app_name: "1Password".to_owned(),
            app_id: "com.1password.1password".to_owned(),
            window_title: "Vault".to_owned(),
            cursor_before: String::new(),
            cursor_after: String::new(),
            selected_text: None,
            screen_context: None,
            hotwords: Vec::new(),
            asr_model_id: "sense-voice".to_owned(),
            slm_model_id: None,
            asr_latency_ms: None,
            polish_latency_ms: None,
        };
        let err = save_feedback_case(&secure_req).expect_err("secure field must be rejected");
        assert!(matches!(
            err,
            VoxError::InvalidValue {
                field: "is_secure_field",
                ..
            }
        ));
        assert!(
            !tmp_eval.exists(),
            "is_secure_field == true must write zero directories and zero bytes"
        );

        let home_str = env::var("HOME").unwrap_or_else(|_| "/Users/tester".to_owned());
        let orig_pcm = make_sine_16k(250, 0.35);
        let non_secure_req = SaveEvalCaseRequest {
            eval_set_dir: Some(tmp_eval.clone()),
            case_id: Some("case-redacted-01".to_owned()),
            is_secure_field: false,
            include_app_context: false,
            dsp_pcm_16k: orig_pcm.clone(),
            dsp_audio_path: None,
            raw_mic_pcm_16k: Some(orig_pcm.clone()),
            raw_mic_audio_path: None,
            raw_transcript: "嗯把借口文档推到给特哈布".to_owned(),
            polished_output: "把借口文档推到 GitHub。".to_owned(),
            expected_exact: "把接口文档推到 GitHub。".to_owned(),
            error_tags: vec![FeedbackErrorTag::Homophone, FeedbackErrorTag::ZhEnCodeSwitch],
            notes: format!(
                "Loaded from {home_str}/private/doc.md using Bearer sk-proj-1234567890abcdef and magpie-secretkey99"
            ),
            lang: "zh-CN".to_owned(),
            context_profile: AppContextProfile::SelectedTextCommand {
                selected_text: "sensitive selected block".to_owned(),
            },
            app_name: "Cursor".to_owned(),
            app_id: "com.todesktop.cursor".to_owned(),
            window_title: "secret-repo".to_owned(),
            cursor_before: "const apiKey = ".to_owned(),
            cursor_after: ";".to_owned(),
            selected_text: Some("sensitive selected block".to_owned()),
            screen_context: Some("private screen".to_owned()),
            hotwords: vec!["GitHub".to_owned()],
            asr_model_id: "ncnn-sense-voice-int8".to_owned(),
            slm_model_id: Some("ncnn-qwen3-0.6b-int8".to_owned()),
            asr_latency_ms: Some(45.2),
            polish_latency_ms: Some(0.1),
        };

        let receipt = save_feedback_case(&non_secure_req).expect("save non-secure feedback case");
        assert!(receipt.dsp_audio_path.is_file());
        assert!(receipt.raw_mic_audio_path.as_ref().unwrap().is_file());
        assert_eq!(receipt.metadata.dsp_audio_file, "dsp_in_16k.flac");

        let flac_bytes = fs::read(&receipt.dsp_audio_path).unwrap();
        assert!(flac_bytes.starts_with(b"fLaC"));
        let afconvert_wav = tmp_eval.join("afconvert-check.wav");
        let via_host =
            transcode_bytes_to_canonical_16k_wav(&flac_bytes, Some("flac"), &afconvert_wav)
                .expect("host afconvert/ffmpeg must decode RFC 9639 dsp_in_16k.flac");
        assert_eq!(via_host.len(), orig_pcm.len());

        let reloaded = read_eval_audio_16k_mono(&receipt.dsp_audio_path)
            .expect("reload lossless FLAC/WAV feedback audio");
        assert_eq!(reloaded.len(), orig_pcm.len());
        for (&a, &b) in orig_pcm.iter().zip(reloaded.iter()) {
            assert!(
                (a - b).abs() < 2.0e-4,
                "lossless 16-bit PCM roundtrip drift: {a} vs {b}"
            );
        }

        let raw_case_json = fs::read_to_string(&receipt.case_json_path).unwrap();
        assert!(!raw_case_json.contains("com.todesktop.cursor"));
        assert!(!raw_case_json.contains("const apiKey"));
        assert!(!raw_case_json.contains("sensitive selected block"));
        assert!(!raw_case_json.contains("sk-proj-1234567890abcdef"));
        assert!(!raw_case_json.contains("magpie-secretkey99"));
        assert!(!raw_case_json.contains(&home_str));
        assert!(raw_case_json.contains("~/private/doc.md"));

        let listed = list_saved_feedback_cases(Some(&tmp_eval)).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].case_id, "case-redacted-01");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mock_hf = tmp_eval.join("mock-hf.sh");
            let hf_log = tmp_eval.join("hf-invocations.log");
            let script = format!(
                "#!/bin/sh\n\
                 if [ -n \"${{HF_HOME:-}}\" ]; then\n\
                   echo \"LEAKED_HF_HOME=$HF_HOME\" >&2\n\
                   exit 42\n\
                 fi\n\
                 echo \"$*\" >> \"{}\"\n\
                 if [ \"$1\" = \"auth\" ] && [ \"$2\" = \"whoami\" ]; then\n\
                   echo \"user=kkwinds\"\n\
                   exit 0\n\
                 fi\n\
                 if [ \"$1\" = \"upload\" ]; then\n\
                   test -f \"$3/case.json\" || exit 43\n\
                   test -f \"$3/metadata.jsonl\" || exit 44\n\
                   exit 0\n\
                 fi\n\
                 exit 1\n",
                hf_log.display()
            );
            fs::write(&mock_hf, script).unwrap();
            fs::set_permissions(&mock_hf, fs::Permissions::from_mode(0o755)).unwrap();

            let fake_hf_home = tmp_eval.join("volume-without-token");
            fs::create_dir_all(&fake_hf_home).unwrap();
            env::set_var("HF_HOME", &fake_hf_home);
            env::set_var("VOXFLOW_HF_BIN", &mock_hf);

            let up = upload_case_to_hf_dataset(&receipt.case_dir, None)
                .expect("upload via mock hf with HF_HOME stripped");

            env::remove_var("VOXFLOW_HF_BIN");
            env::remove_var("HF_HOME");

            assert_eq!(up.repo_id, "kkwinds/voxflow-eval-vault");
            assert_eq!(up.case_id, "case-redacted-01");
            assert_eq!(up.remote_path, "cases/case-redacted-01");
            assert_eq!(
                up.dataset_url,
                "https://huggingface.co/datasets/kkwinds/voxflow-eval-vault"
            );

            let logged = fs::read_to_string(&hf_log).unwrap();
            assert!(logged.contains("auth whoami"));
            assert!(
                logged.contains("upload kkwinds/voxflow-eval-vault")
                    && logged.contains("cases/case-redacted-01 --type dataset --private")
            );
        }

        let _ = fs::remove_dir_all(&tmp_eval);
    }
}
