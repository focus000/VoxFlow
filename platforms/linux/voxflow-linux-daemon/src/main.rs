use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use voxflow_eval::FeedbackErrorTag;
use voxflow_linux_daemon::debug_inspector::{
    download_optional_model_bundle, format_ab_wav_table, format_linux_eval_corpus_table,
    format_linux_eval_wav_table, format_linux_feedback_case_report, parse_feedback_error_tags_csv,
    run_linux_eval_corpus, run_linux_eval_wav, run_wav_ab_matrix_with_options,
    save_and_optional_upload_feedback_case, validate_linux_asr_model, validate_linux_qwen_backend,
    DebugStatusSummary, DownloadableModelBundle, LinuxEvalCorpusOptions, LinuxEvalWavOptions,
    LinuxSaveFeedbackOptions,
};
use voxflow_linux_daemon::ipc::resolve_voxflow_state_dir;
use voxflow_linux_daemon::platform_bridge::run_hud_self_test;
use voxflow_linux_daemon::runtime::{
    notify_daemon_reload_captures, query_debug_status, query_local_status, run_daemon,
    send_cli_bean_action, send_cli_session_action, send_cli_set_asr_model,
    send_cli_set_qwen_backend, send_cli_set_qwen_mode, transcribe_wav_file, CliBeanAction,
    CliSessionAction,
};
use voxflow_types::{AsrModelSelection, QwenBackendSelection, QwenPolishMode};

#[derive(Debug, PartialEq, Eq)]
enum CliCommand {
    Daemon {
        socket: Option<PathBuf>,
        no_hud: bool,
    },
    SessionControl {
        action: CliSessionAction,
        socket: Option<PathBuf>,
        json: bool,
    },
    BeanControl {
        action: CliBeanAction,
        socket: Option<PathBuf>,
        json: bool,
    },
    Status {
        socket: Option<PathBuf>,
        json: bool,
    },
    DebugStatus {
        socket: Option<PathBuf>,
        json: bool,
    },
    SetAsrModel {
        asr_model: AsrModelSelection,
        socket: Option<PathBuf>,
        json: bool,
    },
    SetQwenMode {
        qwen_mode: QwenPolishMode,
        socket: Option<PathBuf>,
        json: bool,
    },
    SetQwenBackend {
        qwen_backend: QwenBackendSelection,
        socket: Option<PathBuf>,
        json: bool,
    },
    DownloadModel {
        bundle: DownloadableModelBundle,
        models_dir: Option<PathBuf>,
        json: bool,
    },
    AbWav {
        wav_path: PathBuf,
        app_id: Option<String>,
        raw_wav: bool,
        json: bool,
    },
    EvalWav {
        options: LinuxEvalWavOptions,
        socket: Option<PathBuf>,
        json: bool,
    },
    EvalCorpus {
        options: LinuxEvalCorpusOptions,
        json: bool,
    },
    SaveFeedbackCase {
        options: LinuxSaveFeedbackOptions,
        socket: Option<PathBuf>,
        json: bool,
    },
    TranscribeWav {
        wav_path: PathBuf,
        app_id: Option<String>,
        json: bool,
    },
    SelfTestHud {
        json: bool,
    },
    Version,
    Help,
}

fn parse_hot_mic_toggle(raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        other => Err(format!(
            "--bean-hot-mic expects 'on' or 'off', got '{other}'"
        )),
    }
}

fn parse_linux_asr_slug(raw: &str) -> Result<AsrModelSelection, String> {
    let parsed = AsrModelSelection::from_slug(raw).map_err(|e| e.to_string())?;
    validate_linux_asr_model(parsed).map_err(|e| e.to_string())
}

fn parse_qwen_slug(raw: &str) -> Result<QwenPolishMode, String> {
    QwenPolishMode::from_slug(raw).map_err(|e| e.to_string())
}

fn parse_linux_qwen_backend_slug(raw: &str) -> Result<QwenBackendSelection, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let parsed = if trimmed == "qwen3-0.6b-int8" {
        QwenBackendSelection::NcnnQwenInt8
    } else {
        QwenBackendSelection::from_slug(&trimmed).map_err(|e| e.to_string())?
    };
    validate_linux_qwen_backend(parsed).map_err(|e| e.to_string())
}

fn parse_download_model_slug(raw: &str) -> Result<DownloadableModelBundle, String> {
    DownloadableModelBundle::from_slug(raw).map_err(|e| e.to_string())
}

fn parse_error_tags_arg(raw: &str, into: &mut Vec<FeedbackErrorTag>) -> Result<(), String> {
    let parsed = parse_feedback_error_tags_csv(raw).map_err(|e| e.to_string())?;
    for tag in parsed {
        if !into.contains(&tag) {
            into.push(tag);
        }
    }
    Ok(())
}

fn resolve_default_linux_corpus_dir() -> PathBuf {
    let repo_models = Path::new("models/eval-corpus");
    if repo_models.is_dir() {
        repo_models.to_path_buf()
    } else {
        resolve_voxflow_state_dir().join("eval-corpus")
    }
}

fn parse_cli_args(args: &[String]) -> Result<CliCommand, String> {
    if args.is_empty() {
        return Ok(CliCommand::Daemon {
            socket: None,
            no_hud: false,
        });
    }

    let mut mode: Option<&str> = None;
    let mut control_action: Option<CliSessionAction> = None;
    let mut bean_action: Option<CliBeanAction> = None;
    let mut asr_model: Option<AsrModelSelection> = None;
    let mut qwen_mode: Option<QwenPolishMode> = None;
    let mut qwen_backend: Option<QwenBackendSelection> = None;
    let mut download_bundle: Option<DownloadableModelBundle> = None;
    let mut models_dir: Option<PathBuf> = None;
    let mut socket: Option<PathBuf> = None;
    let mut wav_path: Option<PathBuf> = None;
    let mut corpus_dir: Option<PathBuf> = None;
    let mut max_clips: Option<usize> = None;
    let mut app_id: Option<String> = None;
    let mut expected_transcript: Option<String> = None;
    let mut asr_specs: Vec<String> = Vec::new();
    let mut polish_specs: Vec<String> = Vec::new();
    let mut magpie_url: Option<String> = None;
    let mut magpie_key: Option<String> = None;
    let mut svg_out: Option<PathBuf> = None;
    let mut html_out: Option<PathBuf> = None;
    let mut raw_wav = false;
    let mut feedback_target: Option<String> = None;
    let mut error_tags: Vec<FeedbackErrorTag> = Vec::new();
    let mut notes = String::new();
    let mut include_context = false;
    let mut upload_hf = false;
    let mut hf_repo: Option<String> = None;
    let mut eval_set_dir: Option<PathBuf> = None;
    let mut json = false;
    let mut no_hud = false;

    let mut idx = 0;
    while idx < args.len() {
        let arg = args[idx].as_str();
        if let Some(inline_val) = arg.strip_prefix("--bean-hot-mic=") {
            let enabled = parse_hot_mic_toggle(inline_val)?;
            mode = Some("bean");
            bean_action = Some(CliBeanAction::SetHotMic { enabled });
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--set-asr-model=") {
            asr_model = Some(parse_linux_asr_slug(inline_val)?);
            mode = Some("set-asr-model");
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--set-qwen=") {
            qwen_mode = Some(parse_qwen_slug(inline_val)?);
            mode = Some("set-qwen");
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--set-qwen-backend=") {
            qwen_backend = Some(parse_linux_qwen_backend_slug(inline_val)?);
            mode = Some("set-qwen-backend");
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--download-model=") {
            download_bundle = Some(parse_download_model_slug(inline_val)?);
            mode = Some("download-model");
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--models-dir=") {
            if inline_val.trim().is_empty() {
                return Err("--models-dir requires a <dir> argument".to_owned());
            }
            models_dir = Some(PathBuf::from(inline_val));
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--ab-wav=") {
            if inline_val.trim().is_empty() {
                return Err("--ab-wav requires a <wav_path> argument".to_owned());
            }
            wav_path = Some(PathBuf::from(inline_val));
            mode = Some("ab-wav");
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--eval-wav=") {
            if inline_val.trim().is_empty() {
                return Err("--eval-wav requires a <wav_path> argument".to_owned());
            }
            wav_path = Some(PathBuf::from(inline_val));
            mode = Some("eval-wav");
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--eval-corpus=") {
            if inline_val.trim().is_empty() {
                return Err("--eval-corpus requires a <corpus_dir> argument".to_owned());
            }
            corpus_dir = Some(PathBuf::from(inline_val));
            mode = Some("eval-corpus");
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--expected=") {
            expected_transcript = Some(inline_val.to_owned());
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--asr=") {
            if inline_val.trim().is_empty() {
                return Err("--asr requires a non-empty target list".to_owned());
            }
            asr_specs.push(inline_val.to_owned());
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--polish=") {
            if inline_val.trim().is_empty() {
                return Err("--polish requires a non-empty target list".to_owned());
            }
            polish_specs.push(inline_val.to_owned());
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--magpie-url=") {
            if inline_val.trim().is_empty() {
                return Err("--magpie-url requires a <url> argument".to_owned());
            }
            magpie_url = Some(inline_val.to_owned());
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--magpie-key=") {
            if inline_val.trim().is_empty() {
                return Err("--magpie-key requires a <key> argument".to_owned());
            }
            magpie_key = Some(inline_val.to_owned());
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--svg-out=") {
            if inline_val.trim().is_empty() {
                return Err("--svg-out requires a <path> argument".to_owned());
            }
            svg_out = Some(PathBuf::from(inline_val));
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--html-out=") {
            if inline_val.trim().is_empty() {
                return Err("--html-out requires a <path> argument".to_owned());
            }
            html_out = Some(PathBuf::from(inline_val));
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--save-feedback-case=") {
            if inline_val.trim().is_empty() {
                return Err("--save-feedback-case requires <utterance_id_or_wav>".to_owned());
            }
            feedback_target = Some(inline_val.to_owned());
            mode = Some("save-feedback-case");
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--tags=") {
            parse_error_tags_arg(inline_val, &mut error_tags)?;
            idx += 1;
            continue;
        }
        if let Some(inline_val) = arg.strip_prefix("--hf-repo=") {
            if inline_val.trim().is_empty() {
                return Err("--hf-repo requires a <user/repo> argument".to_owned());
            }
            hf_repo = Some(inline_val.to_owned());
            idx += 1;
            continue;
        }

        match arg {
            "--help" | "-h" | "help" => return Ok(CliCommand::Help),
            "--version" | "-V" | "version" => return Ok(CliCommand::Version),
            "--daemon" | "daemon" => mode = Some("daemon"),
            "--status" | "status" => mode = Some("status"),
            "--debug-status" | "debug-status" => mode = Some("debug-status"),
            "--set-asr-model" | "set-asr-model" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(
                        "--set-asr-model requires <auto|ncnn-sense-voice-int8|ncnn-zipformer-bilingual|ncnn-qwen3-asr-0.6b-int8|ncnn-qwen3-asr-1.7b-int8>"
                            .to_owned(),
                    );
                };
                asr_model = Some(parse_linux_asr_slug(val)?);
                mode = Some("set-asr-model");
            }
            "--set-qwen" | "set-qwen" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--set-qwen requires <auto|on|off|bypass>".to_owned());
                };
                qwen_mode = Some(parse_qwen_slug(val)?);
                mode = Some("set-qwen");
            }
            "--set-qwen-backend" | "set-qwen-backend" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(
                        "--set-qwen-backend requires <auto|ncnn-qwen3-0.6b-int8|ncnn-qwen3.5-2b-int8|ncnn-qwen3.5-4b-int8>"
                            .to_owned(),
                    );
                };
                qwen_backend = Some(parse_linux_qwen_backend_slug(val)?);
                mode = Some("set-qwen-backend");
            }
            "--download-model" | "download-model" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(
                        "--download-model requires <silero-vad|sense-voice-int8|qwen3-0.6b-int8|streaming-zipformer-small|qwen3-asr-0.6b-int8|qwen3-asr-1.7b-int8|qwen3.5-2b-int8|qwen3.5-4b-int8>"
                            .to_owned(),
                    );
                };
                download_bundle = Some(parse_download_model_slug(val)?);
                mode = Some("download-model");
            }
            "--models-dir" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--models-dir requires a <dir> argument".to_owned());
                };
                models_dir = Some(PathBuf::from(val));
            }
            "--ab-wav" | "ab-wav" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--ab-wav requires a <wav_path> argument".to_owned());
                };
                wav_path = Some(PathBuf::from(val));
                mode = Some("ab-wav");
            }
            "--eval-wav" | "eval-wav" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--eval-wav requires a <wav_path> argument".to_owned());
                };
                wav_path = Some(PathBuf::from(val));
                mode = Some("eval-wav");
            }
            "--eval-corpus" | "eval-corpus" => {
                if let Some(next_val) = args.get(idx + 1) {
                    if !next_val.starts_with('-') {
                        idx += 1;
                        corpus_dir = Some(PathBuf::from(next_val));
                    }
                }
                mode = Some("eval-corpus");
            }
            "--max-clips" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--max-clips requires an integer <n>".to_owned());
                };
                max_clips = Some(
                    val.parse::<usize>()
                        .map_err(|e| format!("invalid --max-clips '{val}': {e}"))?,
                );
            }
            "--raw-wav" => raw_wav = true,
            "--expected" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--expected requires a <text> argument".to_owned());
                };
                expected_transcript = Some(val.clone());
            }
            "--asr" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--asr requires a <targets> argument".to_owned());
                };
                asr_specs.push(val.clone());
            }
            "--polish" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--polish requires a <targets> argument".to_owned());
                };
                polish_specs.push(val.clone());
            }
            "--magpie-url" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--magpie-url requires a <url> argument".to_owned());
                };
                magpie_url = Some(val.clone());
            }
            "--magpie-key" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--magpie-key requires a <key> argument".to_owned());
                };
                magpie_key = Some(val.clone());
            }
            "--svg-out" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--svg-out requires a <path> argument".to_owned());
                };
                svg_out = Some(PathBuf::from(val));
            }
            "--html-out" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--html-out requires a <path> argument".to_owned());
                };
                html_out = Some(PathBuf::from(val));
            }
            "--save-feedback-case" | "save-feedback-case" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err(
                        "--save-feedback-case requires <utterance_id_or_wav>".to_owned(),
                    );
                };
                feedback_target = Some(val.clone());
                mode = Some("save-feedback-case");
            }
            "--tags" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--tags requires <tag1,tag2>".to_owned());
                };
                parse_error_tags_arg(val, &mut error_tags)?;
            }
            "--notes" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--notes requires a <text> argument".to_owned());
                };
                notes = val.clone();
            }
            "--include-context" => include_context = true,
            "--upload-hf" => upload_hf = true,
            "--hf-repo" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--hf-repo requires a <user/repo> argument".to_owned());
                };
                hf_repo = Some(val.clone());
            }
            "--eval-set-dir" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--eval-set-dir requires a <dir> argument".to_owned());
                };
                eval_set_dir = Some(PathBuf::from(val));
            }
            "--start" | "--trigger-down" | "start" => {
                mode = Some("control");
                control_action = Some(CliSessionAction::Start);
            }
            "--stop" | "--trigger-up" | "stop" => {
                mode = Some("control");
                control_action = Some(CliSessionAction::Stop);
            }
            "--toggle" | "toggle" => {
                mode = Some("control");
                control_action = Some(CliSessionAction::Toggle);
            }
            "--cancel" | "cancel" => {
                mode = Some("control");
                control_action = Some(CliSessionAction::Cancel);
            }
            "--pair-bean" | "pair-bean" => {
                mode = Some("bean");
                bean_action = Some(CliBeanAction::Pair);
            }
            "--unpair-bean" | "unpair-bean" => {
                mode = Some("bean");
                bean_action = Some(CliBeanAction::Unpair);
            }
            "--bean-status" | "bean-status" => {
                mode = Some("bean");
                bean_action = Some(CliBeanAction::Status);
            }
            "--bean-hot-mic" | "bean-hot-mic" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--bean-hot-mic requires an <on|off> argument".to_owned());
                };
                let enabled = parse_hot_mic_toggle(val)?;
                mode = Some("bean");
                bean_action = Some(CliBeanAction::SetHotMic { enabled });
            }
            "--self-test-hud" => mode = Some("self-test-hud"),
            "--transcribe-wav" => {
                mode = Some("transcribe-wav");
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--transcribe-wav requires a <wav_path> argument".to_owned());
                };
                wav_path = Some(PathBuf::from(val));
            }
            "--app-id" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--app-id requires an <app> argument".to_owned());
                };
                app_id = Some(val.clone());
            }
            "--socket" => {
                idx += 1;
                let Some(val) = args.get(idx) else {
                    return Err("--socket requires a <socket_path> argument".to_owned());
                };
                socket = Some(PathBuf::from(val));
            }
            "--json" => json = true,
            "--no-hud" => no_hud = true,
            unknown => {
                return Err(format!("unrecognized argument '{unknown}' (try --help)"));
            }
        }
        idx += 1;
    }

    match mode.unwrap_or("daemon") {
        "daemon" => Ok(CliCommand::Daemon { socket, no_hud }),
        "control" => Ok(CliCommand::SessionControl {
            action: control_action.unwrap_or(CliSessionAction::Toggle),
            socket,
            json,
        }),
        "bean" => Ok(CliCommand::BeanControl {
            action: bean_action.unwrap_or(CliBeanAction::Status),
            socket,
            json,
        }),
        "status" => Ok(CliCommand::Status { socket, json }),
        "debug-status" => Ok(CliCommand::DebugStatus { socket, json }),
        "set-asr-model" => Ok(CliCommand::SetAsrModel {
            asr_model: asr_model.unwrap_or(AsrModelSelection::Auto),
            socket,
            json,
        }),
        "set-qwen" => Ok(CliCommand::SetQwenMode {
            qwen_mode: qwen_mode.unwrap_or(QwenPolishMode::Auto),
            socket,
            json,
        }),
        "set-qwen-backend" => Ok(CliCommand::SetQwenBackend {
            qwen_backend: qwen_backend.unwrap_or(QwenBackendSelection::Auto),
            socket,
            json,
        }),
        "download-model" => {
            let Some(bundle) = download_bundle else {
                return Err("missing bundle id for --download-model".to_owned());
            };
            Ok(CliCommand::DownloadModel {
                bundle,
                models_dir,
                json,
            })
        }
        "ab-wav" => {
            let Some(path) = wav_path else {
                return Err("missing <wav_path> for --ab-wav".to_owned());
            };
            let upgraded_eval = expected_transcript.is_some()
                || !asr_specs.is_empty()
                || !polish_specs.is_empty()
                || magpie_url.is_some()
                || magpie_key.is_some()
                || svg_out.is_some()
                || html_out.is_some();
            if upgraded_eval {
                Ok(CliCommand::EvalWav {
                    options: LinuxEvalWavOptions {
                        wav_path: path,
                        app_id,
                        raw_unconditioned: raw_wav,
                        expected_transcript,
                        asr_specs,
                        polish_specs,
                        magpie_url,
                        magpie_key,
                        svg_out,
                        html_out,
                        models_dir,
                        utterance_id_hint: None,
                        skip_capture_store_persist: false,
                    },
                    socket,
                    json,
                })
            } else {
                Ok(CliCommand::AbWav {
                    wav_path: path,
                    app_id,
                    raw_wav,
                    json,
                })
            }
        }
        "eval-wav" => {
            let Some(path) = wav_path else {
                return Err("missing <wav_path> for --eval-wav".to_owned());
            };
            Ok(CliCommand::EvalWav {
                options: LinuxEvalWavOptions {
                    wav_path: path,
                    app_id,
                    raw_unconditioned: raw_wav,
                    expected_transcript,
                    asr_specs,
                    polish_specs,
                    magpie_url,
                    magpie_key,
                    svg_out,
                    html_out,
                    models_dir,
                    utterance_id_hint: None,
                    skip_capture_store_persist: false,
                },
                socket,
                json,
            })
        }
        "eval-corpus" => Ok(CliCommand::EvalCorpus {
            options: LinuxEvalCorpusOptions {
                corpus_dir: corpus_dir.unwrap_or_else(resolve_default_linux_corpus_dir),
                max_clips,
                asr_specs,
                polish_specs,
                magpie_url,
                magpie_key,
                svg_out,
                html_out,
                models_dir,
            },
            json,
        }),
        "save-feedback-case" => {
            let Some(target) = feedback_target else {
                return Err("missing <utterance_id_or_wav> for --save-feedback-case".to_owned());
            };
            Ok(CliCommand::SaveFeedbackCase {
                options: LinuxSaveFeedbackOptions {
                    target,
                    expected_transcript,
                    error_tags,
                    notes,
                    include_app_context: include_context,
                    upload_hf,
                    hf_repo,
                    eval_set_dir,
                    app_id,
                },
                socket,
                json,
            })
        }
        "transcribe-wav" => {
            let Some(path) = wav_path else {
                return Err("missing <wav_path> for --transcribe-wav".to_owned());
            };
            Ok(CliCommand::TranscribeWav {
                wav_path: path,
                app_id,
                json,
            })
        }
        "self-test-hud" => Ok(CliCommand::SelfTestHud { json }),
        _ => Ok(CliCommand::Help),
    }
}

fn print_usage() {
    println!(
        "VoxFlow Linux Daemon v{}\n\
         Usage: voxflow-linux-daemon [COMMAND] [OPTIONS]\n\
         \n\
         Commands:\n\
         \x20 --daemon                              Run resident Unix socket IME daemon + HUD + tray (default)\n\
         \x20 start | --start                       Begin Push-to-Talk capture (autostarts daemon if needed)\n\
         \x20 stop | --stop                         Stop active capture, polish, and paste into focused window\n\
         \x20 toggle | --toggle                     Toggle hands-on capture or finish and paste active speech\n\
         \x20 cancel | --cancel                     Abort active session (<5ms) without committing text\n\
         \x20 pair-bean | --pair-bean               Start one-click BLE pairing scan for Anker Soundcore Work\n\
         \x20 unpair-bean | --unpair-bean           Unpair Anker Soundcore Work and disconnect BLE link\n\
         \x20 bean-hot-mic | --bean-hot-mic <on|off> Enable or disable Clamshell Hot-Mic Standby on paired Bean\n\
         \x20 bean-status | --bean-status           Print Anker Soundcore Work pairing and battery status\n\
         \x20 status | --status                     Print HardwareCapabilities, RuntimeProfile, and Bean status\n\
         \x20 debug-status | --debug-status         Print live overrides, Bean status, and recent WAV captures\n\
         \x20 --set-asr-model <auto|ncnn-sense-voice-int8|ncnn-zipformer-bilingual|ncnn-qwen3-asr-0.6b-int8|ncnn-qwen3-asr-1.7b-int8>\n\
         \x20                                       Live-switch Linux ASR recognizer and persist override\n\
         \x20 --set-qwen <auto|on|off|bypass>       Live-switch Qwen SLM polish policy and persist override\n\
         \x20 --set-qwen-backend <auto|ncnn-qwen3-0.6b-int8|ncnn-qwen3.5-2b-int8|ncnn-qwen3.5-4b-int8>\n\
         \x20                                       Live-switch ncnn Qwen SLM backend (Auto prefers 2B > 4B > 0.6B)\n\
         \x20 --download-model <silero-vad|sense-voice-int8|qwen3-0.6b-int8|streaming-zipformer-small|qwen3-asr-0.6b-int8|qwen3-asr-1.7b-int8|qwen3.5-2b-int8|qwen3.5-4b-int8>\n\
         \x20                                       Atomically download and verify base or Pareto quantized ncnn bundle\n\
         \x20 --eval-wav <path.wav> [EVAL OPTIONS]  Evaluate Local Pareto ncnn + Magpie matrix and emit Pareto SVG/HTML\n\
         \x20 --eval-corpus [<dir>] [EVAL OPTIONS]  Evaluate manifest.jsonl corpus and emit Pareto SVG/HTML\n\
         \x20 --ab-wav <path.wav> [EVAL OPTIONS]    Compare installed ASR x Qwen SLM matrix (supports all --eval-wav flags)\n\
         \x20 --save-feedback-case <id_or_wav>      Save lossless FLAC + case.json eval case and optionally upload via hf CLI\n\
         \x20 --transcribe-wav <path> [--app-id ID] Run full DSP + ncnn VAD/ASR + FastPolish pipeline on WAV\n\
         \x20 --self-test-hud                       Verify GTK/X11 non-activating capsule HUD, Mutter guard, and Inspector\n\
         \x20 --help                                Show usage\n\
         \n\
         Eval & Feedback Options:\n\
         \x20 --expected <text>                     Ground-truth transcript for 100% - MER%, CER, WER, and Zero-Edit\n\
         \x20 --asr <list>                          Comma-separated ASR slugs ('installed', local slug, or 'magpie:<id>')\n\
         \x20 --polish <list>                       Comma-separated polish specs ('installed', 'bypass', 'deterministic', SLM, 'magpie:<id>')\n\
         \x20 --magpie-url <url>                    Magpie OpenAI-compatible gateway URL (default: http://127.0.0.1:3425/v1)\n\
         \x20 --magpie-key <key>                    Magpie bearer token (default: magpie-voxflow)\n\
         \x20 --svg-out <path>                      Output path for Pareto SVG (default: <state_dir>/benchmark-pareto.svg)\n\
         \x20 --html-out <path>                     Output path for interactive Pareto HTML (default: <state_dir>/benchmark-pareto.html)\n\
         \x20 --raw-wav                             Apply VoxtConditioningChain (80 Hz HPF + AGC + limiter) to unconditioned WAV\n\
         \x20 --tags <tag1,tag2>                    Feedback error tags (homophone,tech_term,zh_en_code_switch,vad_cutoff,...)\n\
         \x20 --include-context                     Include scrubbed app context in saved feedback case.json\n\
         \x20 --upload-hf [--hf-repo <owner/repo>]  Upload saved case via hf CLI to private <user>/voxflow-eval-vault\n\
         \n\
         Common Options:\n\
         \x20 --socket <path>                       Override Unix domain socket path\n\
         \x20 --no-hud                              Run daemon without mapping GTK floating HUD\n\
         \x20 --json                                Emit pure JSON output",
        env!("CARGO_PKG_VERSION")
    );
}

fn print_debug_status_human(status: &DebugStatusSummary) {
    println!("VoxFlow Linux Debug Inspector v{}", status.version);
    println!(
        "Daemon:          {} ({})",
        if status.daemon_running {
            "running"
        } else {
            "offline"
        },
        status.socket_path
    );
    println!("Session State:   {}", status.session_state);
    println!(
        "Live RMS:        {:+.1} dBFS (input={}, secure_shield={})",
        status.live_rms_dbfs, status.audio_backend, status.secure_field_active
    );
    println!(
        "Hardware Tier:   {:?} ({:?})",
        status.profile.tier, status.profile.backend
    );
    println!(
        "ASR Override:    {} ({})",
        status.overrides.asr_model.as_slug(),
        status.overrides.asr_model.display_label()
    );
    println!(
        "Qwen Override:   {} ({}, installed={})",
        status.overrides.qwen_mode.as_slug(),
        status.overrides.qwen_mode.display_label(),
        status.qwen_model_installed
    );
    println!(
        "Qwen Backend:    {} ({})",
        status.overrides.qwen_backend.as_slug(),
        status.overrides.qwen_backend.display_label()
    );
    println!(
        "Installed ASR:   [{}]",
        status.installed_asr_models.join(", ")
    );
    println!(
        "Installed Qwen:  [{}]",
        status.installed_qwen_backends.join(", ")
    );
    println!("Overrides File:  {}", status.overrides_path);
    println!(
        "Capture Ring:    {} ({}/20 utterances)",
        status.capture_dir,
        status.recent_captures.len()
    );
    println!(
        "Anker Bean:      phase={:?} mac={} fw={} bean_batt={} case_batt={} hot_mic={} ({})",
        status.bean.phase,
        status.bean.paired_mac.as_deref().unwrap_or("none"),
        if status.bean.firmware.is_empty() {
            "none"
        } else {
            &status.bean.firmware
        },
        status
            .bean
            .bean_battery_pct
            .map_or_else(|| "n/a".to_owned(), |p| format!("{p}%")),
        status
            .bean
            .case_battery_pct
            .map_or_else(|| "n/a".to_owned(), |p| format!("{p}%")),
        if status.bean.hot_mic_standby {
            "on"
        } else {
            "off"
        },
        status.bean.status_text
    );
    println!(
        "Bean Opus Raw:   packets={} corrupt={} raw_rms={:+.1} dBFS cond_rms={:+.1} dBFS buffered_samples={}",
        status.bean_debug_stats.opus_packets_decoded,
        status.bean_debug_stats.opus_corrupt_packets,
        status.bean_debug_stats.raw_rms_db.as_f32(),
        status.bean_debug_stats.conditioned_rms_db.as_f32(),
        status.bean_debug_stats.buffered_raw_samples
    );
    for rec in &status.recent_captures {
        println!(
            "  [#{:>2}] {:?} | {} ms | {:+.1} dBFS | {} ms | {} / {} ({:?})",
            rec.utterance_id,
            rec.source,
            rec.duration_ms,
            rec.rms_dbfs,
            rec.latency_ms,
            rec.asr_model.as_slug(),
            rec.qwen_mode.as_slug(),
            rec.polish_tier
        );
        println!("        Raw:      {}", rec.raw_transcript);
        println!("        Polished: {}", rec.polished_transcript);
        if !rec.expected_transcript.is_empty() {
            println!("        Expected: {}", rec.expected_transcript);
        }
        if !rec.error_tags.is_empty() {
            println!("        Tags:     {}", rec.error_tags.join(", "));
        }
        if let Some(ref case_dir) = rec.saved_case_dir {
            println!("        Case Dir: {case_dir}");
        }
        if let Some(ref hf_url) = rec.hf_dataset_url {
            println!("        HF Vault: {hf_url}");
        }
        if let Some(ref html_p) = rec.last_chart_html_path {
            println!("        Pareto:   {html_p}");
        }
        if !rec.eval_cells.is_empty() {
            println!("        Eval:     {} pipelines persisted", rec.eval_cells.len());
        }
        println!("        WAV:      {}", rec.wav_path);
        if let Some(ref raw_bean_wav) = rec.raw_bean_wav_path {
            println!("        Bean Raw: {}", raw_bean_wav);
        }
    }
    println!(
        "JSON:\n{}",
        serde_json::to_string_pretty(status).expect("serialize debug status JSON")
    );
}

fn ensure_openmp_burst_spin_policy() {
    #[cfg(target_os = "linux")]
    {
        if env::var_os("GOMP_SPINCOUNT").is_none() && env::var_os("VOXFLOW_OMP_INIT").is_none() {
            if let Ok(exe) = env::current_exe() {
                use std::os::unix::process::CommandExt;
                let args: Vec<_> = env::args_os().skip(1).collect();
                let _ = std::process::Command::new(exe)
                    .args(args)
                    .env("GOMP_SPINCOUNT", "300000")
                    .env("VOXFLOW_OMP_INIT", "1")
                    .exec();
            }
        }
    }
}

fn main() -> ExitCode {
    ensure_openmp_burst_spin_policy();
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let cmd = match parse_cli_args(&raw_args) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("voxflow-linux-daemon error: {err}");
            return ExitCode::from(2);
        }
    };

    match cmd {
        CliCommand::Help => {
            print_usage();
            ExitCode::SUCCESS
        }
        CliCommand::Version => {
            println!("voxflow-linux-daemon {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        CliCommand::Daemon { socket, no_hud } => match run_daemon(socket.as_deref(), no_hud) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("voxflow-linux-daemon fatal: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::SessionControl {
            action,
            socket,
            json,
        } => match send_cli_session_action(action, socket.as_deref()) {
            Ok(report) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).expect("serialize CLI action JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon {} error: {err}", action.as_str());
                ExitCode::from(1)
            }
        },
        CliCommand::BeanControl {
            action,
            socket,
            json,
        } => match send_cli_bean_action(action, socket.as_deref()) {
            Ok(bean) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&bean).expect("serialize Bean status JSON")
                    );
                } else {
                    println!("Bean Phase:      {:?}", bean.phase);
                    println!(
                        "Paired MAC:      {}",
                        bean.paired_mac.as_deref().unwrap_or("none")
                    );
                    println!(
                        "Firmware:        {}",
                        if bean.firmware.is_empty() {
                            "none"
                        } else {
                            &bean.firmware
                        }
                    );
                    println!(
                        "Bean Battery:    {}",
                        bean.bean_battery_pct
                            .map_or_else(|| "n/a".to_owned(), |p| format!("{p}%"))
                    );
                    println!(
                        "Case Battery:    {}",
                        bean.case_battery_pct
                            .map_or_else(|| "n/a".to_owned(), |p| format!("{p}%"))
                    );
                    println!(
                        "Hot-Mic Standby: {}",
                        if bean.hot_mic_standby { "on" } else { "off" }
                    );
                    println!("Status:          {}", bean.status_text);
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon {} error: {err}", action.as_str());
                ExitCode::from(1)
            }
        },
        CliCommand::Status { socket, json } => match query_local_status(socket.as_deref()) {
            Ok(summary) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&summary).expect("serialize status JSON")
                    );
                } else {
                    println!("VoxFlow Linux Daemon v{}", summary.version);
                    println!("Socket:          {}", summary.socket_path);
                    println!(
                        "Lexicon:         {} ({} entries)",
                        summary.lexicon_path, summary.lexicon_entries
                    );
                    println!(
                        "CPU:             {} ({} big cores / {} logical, RAM {} MB)",
                        summary.capabilities.cpu_brand,
                        summary.capabilities.physical_big_cores,
                        summary.capabilities.logical_cores,
                        summary.capabilities.total_ram_mb
                    );
                    println!(
                        "Hardware Tier:   {:?} ({:?})",
                        summary.profile.tier, summary.profile.backend
                    );
                    println!(
                        "Models:          streaming={} final={} threads={}/{}",
                        summary.profile.streaming_model_id,
                        summary.profile.final_model_id,
                        summary.profile.streaming_threads,
                        summary.profile.batch_threads
                    );
                    println!(
                        "Bean:            phase={:?} mac={} fw={} bean_batt={} case_batt={} hot_mic={} ({})",
                        summary.bean.phase,
                        summary.bean.paired_mac.as_deref().unwrap_or("none"),
                        if summary.bean.firmware.is_empty() {
                            "none"
                        } else {
                            &summary.bean.firmware
                        },
                        summary
                            .bean
                            .bean_battery_pct
                            .map_or_else(|| "n/a".to_owned(), |p| format!("{p}%")),
                        summary
                            .bean
                            .case_battery_pct
                            .map_or_else(|| "n/a".to_owned(), |p| format!("{p}%")),
                        if summary.bean.hot_mic_standby {
                            "on"
                        } else {
                            "off"
                        },
                        summary.bean.status_text
                    );
                    println!(
                        "JSON:\n{}",
                        serde_json::to_string_pretty(&summary).expect("serialize status JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon status error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::TranscribeWav {
            wav_path,
            app_id,
            json,
        } => match transcribe_wav_file(Path::new(&wav_path), app_id.as_deref()) {
            Ok(report) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).expect("serialize WAV report JSON")
                    );
                } else {
                    println!("Polished: {}", report.polished_text);
                    println!("Raw:      {}", report.raw_transcript);
                    println!(
                        "JSON:\n{}",
                        serde_json::to_string_pretty(&report).expect("serialize WAV report JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon transcribe-wav error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::DebugStatus { socket, json } => match query_debug_status(socket.as_deref()) {
            Ok(status) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&status)
                            .expect("serialize debug status JSON")
                    );
                } else {
                    print_debug_status_human(&status);
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon debug-status error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::SetAsrModel {
            asr_model,
            socket,
            json,
        } => match send_cli_set_asr_model(asr_model, socket.as_deref()) {
            Ok(status) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&status)
                            .expect("serialize debug status JSON")
                    );
                } else {
                    println!(
                        "Active ASR Model: {} ({})",
                        status.overrides.asr_model.as_slug(),
                        status.overrides.asr_model.display_label()
                    );
                    println!(
                        "JSON:\n{}",
                        serde_json::to_string_pretty(&status)
                            .expect("serialize debug status JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon set-asr-model error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::SetQwenMode {
            qwen_mode,
            socket,
            json,
        } => match send_cli_set_qwen_mode(qwen_mode, socket.as_deref()) {
            Ok(status) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&status)
                            .expect("serialize debug status JSON")
                    );
                } else {
                    println!(
                        "Active Qwen Polish Mode: {} ({})",
                        status.overrides.qwen_mode.as_slug(),
                        status.overrides.qwen_mode.display_label()
                    );
                    println!(
                        "JSON:\n{}",
                        serde_json::to_string_pretty(&status)
                            .expect("serialize debug status JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon set-qwen error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::SetQwenBackend {
            qwen_backend,
            socket,
            json,
        } => match send_cli_set_qwen_backend(qwen_backend, socket.as_deref()) {
            Ok(status) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&status)
                            .expect("serialize debug status JSON")
                    );
                } else {
                    println!(
                        "Active Qwen SLM Backend: {} ({})",
                        status.overrides.qwen_backend.as_slug(),
                        status.overrides.qwen_backend.display_label()
                    );
                    println!(
                        "JSON:\n{}",
                        serde_json::to_string_pretty(&status)
                            .expect("serialize debug status JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon set-qwen-backend error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::DownloadModel {
            bundle,
            models_dir,
            json,
        } => match download_optional_model_bundle(bundle, models_dir.as_deref(), json) {
            Ok(report) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report)
                            .expect("serialize download-model JSON")
                    );
                } else {
                    println!(
                        "Model Bundle Ready: {} -> {} (files={}, bytes={}, cached={})",
                        report.bundle,
                        report.target_dir,
                        report.files_verified,
                        report.total_bytes,
                        report.already_installed
                    );
                    println!(
                        "JSON:\n{}",
                        serde_json::to_string_pretty(&report)
                            .expect("serialize download-model JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon download-model error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::AbWav {
            wav_path,
            app_id,
            raw_wav,
            json,
        } => match run_wav_ab_matrix_with_options(Path::new(&wav_path), app_id.as_deref(), raw_wav)
        {
            Ok(report) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).expect("serialize ab-wav JSON")
                    );
                } else {
                    print!("{}", format_ab_wav_table(&report));
                    println!(
                        "\nJSON:\n{}",
                        serde_json::to_string_pretty(&report).expect("serialize ab-wav JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon ab-wav error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::EvalWav {
            options,
            socket,
            json,
        } => match run_linux_eval_wav(&options) {
            Ok(report) => {
                notify_daemon_reload_captures(socket.as_deref());
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).expect("serialize eval-wav JSON")
                    );
                } else {
                    print!("{}", format_linux_eval_wav_table(&report));
                    println!(
                        "\nJSON:\n{}",
                        serde_json::to_string_pretty(&report).expect("serialize eval-wav JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon eval-wav error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::EvalCorpus { options, json } => match run_linux_eval_corpus(&options) {
            Ok(report) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).expect("serialize eval-corpus JSON")
                    );
                } else {
                    print!("{}", format_linux_eval_corpus_table(&report));
                    println!(
                        "\nJSON:\n{}",
                        serde_json::to_string_pretty(&report).expect("serialize eval-corpus JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon eval-corpus error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::SaveFeedbackCase {
            options,
            socket,
            json,
        } => match save_and_optional_upload_feedback_case(&options) {
            Ok(report) => {
                if report.utterance_id.is_some() {
                    notify_daemon_reload_captures(socket.as_deref());
                }
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report)
                            .expect("serialize save-feedback-case JSON")
                    );
                } else {
                    print!("{}", format_linux_feedback_case_report(&report));
                    println!(
                        "\nJSON:\n{}",
                        serde_json::to_string_pretty(&report)
                            .expect("serialize save-feedback-case JSON")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon save-feedback-case error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::SelfTestHud { json } => match run_hud_self_test() {
            Ok(report) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report)
                            .expect("serialize HUD self-test report")
                    );
                } else {
                    println!(
                        "HUD self-test PASSED:\n{}",
                        serde_json::to_string_pretty(&report)
                            .expect("serialize HUD self-test report")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon self-test-hud failed: {err}");
                ExitCode::from(1)
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn cli_parser_handles_bean_pair_unpair_hot_mic_and_status_flags() {
        assert_eq!(
            parse_cli_args(&to_args(&["--pair-bean", "--json"])).unwrap(),
            CliCommand::BeanControl {
                action: CliBeanAction::Pair,
                socket: None,
                json: true,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["pair-bean", "--socket", "/tmp/vf.sock"])).unwrap(),
            CliCommand::BeanControl {
                action: CliBeanAction::Pair,
                socket: Some(PathBuf::from("/tmp/vf.sock")),
                json: false,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["--unpair-bean"])).unwrap(),
            CliCommand::BeanControl {
                action: CliBeanAction::Unpair,
                socket: None,
                json: false,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["unpair-bean", "--json"])).unwrap(),
            CliCommand::BeanControl {
                action: CliBeanAction::Unpair,
                socket: None,
                json: true,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["--bean-hot-mic", "on"])).unwrap(),
            CliCommand::BeanControl {
                action: CliBeanAction::SetHotMic { enabled: true },
                socket: None,
                json: false,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["bean-hot-mic", "off", "--json"])).unwrap(),
            CliCommand::BeanControl {
                action: CliBeanAction::SetHotMic { enabled: false },
                socket: None,
                json: true,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["--bean-hot-mic=on"])).unwrap(),
            CliCommand::BeanControl {
                action: CliBeanAction::SetHotMic { enabled: true },
                socket: None,
                json: false,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["--bean-status", "--json"])).unwrap(),
            CliCommand::BeanControl {
                action: CliBeanAction::Status,
                socket: None,
                json: true,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["bean-status"])).unwrap(),
            CliCommand::BeanControl {
                action: CliBeanAction::Status,
                socket: None,
                json: false,
            }
        );

        assert!(parse_cli_args(&to_args(&["--bean-hot-mic"])).is_err());
        assert!(parse_cli_args(&to_args(&["--bean-hot-mic", "maybe"])).is_err());
    }

    #[test]
    fn cli_parser_handles_debug_status_set_asr_set_qwen_download_eval_and_feedback_flags() {
        assert_eq!(
            parse_cli_args(&to_args(&["--debug-status", "--json"])).unwrap(),
            CliCommand::DebugStatus {
                socket: None,
                json: true,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&[
                "--set-asr-model",
                "ncnn-sense-voice-int8",
                "--socket",
                "/tmp/vf-dbg.sock"
            ]))
            .unwrap(),
            CliCommand::SetAsrModel {
                asr_model: AsrModelSelection::NcnnSenseVoiceInt8,
                socket: Some(PathBuf::from("/tmp/vf-dbg.sock")),
                json: false,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["--set-asr-model=ncnn-zipformer-bilingual"])).unwrap(),
            CliCommand::SetAsrModel {
                asr_model: AsrModelSelection::NcnnZipformerBilingual,
                socket: None,
                json: false,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["--set-asr-model", "ncnn-qwen3-asr-0.6b-int8"])).unwrap(),
            CliCommand::SetAsrModel {
                asr_model: AsrModelSelection::NcnnQwen3Asr0_6bInt8,
                socket: None,
                json: false,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["--set-asr-model=ncnn-qwen3-asr-1.7b-int8", "--json"]))
                .unwrap(),
            CliCommand::SetAsrModel {
                asr_model: AsrModelSelection::NcnnQwen3Asr1_7bInt8,
                socket: None,
                json: true,
            }
        );
        assert!(parse_cli_args(&to_args(&["--set-asr-model", "coreml-sense-voice-ane"])).is_err());
        assert!(parse_cli_args(&to_args(&["--set-asr-model", "apple-on-device-speech"])).is_err());

        assert_eq!(
            parse_cli_args(&to_args(&["--set-qwen-backend", "ncnn-qwen3.5-2b-int8", "--json"]))
                .unwrap(),
            CliCommand::SetQwenBackend {
                qwen_backend: QwenBackendSelection::NcnnQwen35_2bInt8,
                socket: None,
                json: true,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["--set-qwen-backend=ncnn-qwen3.5-4b-int8"])).unwrap(),
            CliCommand::SetQwenBackend {
                qwen_backend: QwenBackendSelection::NcnnQwen35_4bInt8,
                socket: None,
                json: false,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["set-qwen-backend", "ncnn-qwen3-0.6b-int8"])).unwrap(),
            CliCommand::SetQwenBackend {
                qwen_backend: QwenBackendSelection::NcnnQwenInt8,
                socket: None,
                json: false,
            }
        );
        assert!(parse_cli_args(&to_args(&["--set-qwen-backend", "coreml-qwen3-4b-ane"])).is_err());

        for (slug, expected_bundle) in [
            ("silero-vad", DownloadableModelBundle::SileroVad),
            ("sense-voice-int8", DownloadableModelBundle::SenseVoiceInt8),
            ("qwen3-0.6b-int8", DownloadableModelBundle::Qwen3_0_6bInt8),
            (
                "streaming-zipformer-small",
                DownloadableModelBundle::StreamingZipformerSmall,
            ),
            ("qwen3-asr-0.6b-int8", DownloadableModelBundle::Qwen3Asr0_6bInt8),
            ("qwen3-asr-1.7b-int8", DownloadableModelBundle::Qwen3Asr1_7bInt8),
            ("qwen3.5-2b-int8", DownloadableModelBundle::Qwen35_2bInt8),
            ("qwen3.5-4b-int8", DownloadableModelBundle::Qwen35_4bInt8),
        ] {
            assert_eq!(
                parse_cli_args(&to_args(&["--download-model", slug, "--json"])).unwrap(),
                CliCommand::DownloadModel {
                    bundle: expected_bundle,
                    models_dir: None,
                    json: true,
                }
            );
        }
        assert_eq!(
            parse_cli_args(&to_args(&[
                "--download-model=qwen3.5-4b-int8",
                "--models-dir",
                "/tmp/vf-models"
            ]))
            .unwrap(),
            CliCommand::DownloadModel {
                bundle: DownloadableModelBundle::Qwen35_4bInt8,
                models_dir: Some(PathBuf::from("/tmp/vf-models")),
                json: false,
            }
        );
        assert!(parse_cli_args(&to_args(&["--download-model", "unknown-bundle"])).is_err());

        assert_eq!(
            parse_cli_args(&to_args(&["--set-qwen", "on", "--json"])).unwrap(),
            CliCommand::SetQwenMode {
                qwen_mode: QwenPolishMode::ForceOn,
                socket: None,
                json: true,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["--set-qwen=off"])).unwrap(),
            CliCommand::SetQwenMode {
                qwen_mode: QwenPolishMode::OffDeterministicOnly,
                socket: None,
                json: false,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&["set-qwen", "bypass"])).unwrap(),
            CliCommand::SetQwenMode {
                qwen_mode: QwenPolishMode::BypassRaw,
                socket: None,
                json: false,
            }
        );
        assert_eq!(
            parse_cli_args(&to_args(&[
                "--ab-wav",
                "/tmp/sample.wav",
                "--app-id",
                "org.telegram.desktop",
                "--raw-wav",
                "--json"
            ]))
            .unwrap(),
            CliCommand::AbWav {
                wav_path: PathBuf::from("/tmp/sample.wav"),
                app_id: Some("org.telegram.desktop".to_owned()),
                raw_wav: true,
                json: true,
            }
        );

        assert_eq!(
            parse_cli_args(&to_args(&[
                "--eval-wav",
                "/tmp/zh.wav",
                "--expected",
                "开放时间早上九点至下午五点。",
                "--asr",
                "ncnn-sense-voice-int8,magpie:openai/gpt-4o-transcribe",
                "--polish",
                "bypass,deterministic,magpie:openai/gpt-4.1-mini",
                "--magpie-url",
                "http://127.0.0.1:3425/v1",
                "--magpie-key",
                "magpie-voxflow",
                "--svg-out",
                "/tmp/out.svg",
                "--html-out",
                "/tmp/out.html",
                "--json"
            ]))
            .unwrap(),
            CliCommand::EvalWav {
                options: LinuxEvalWavOptions {
                    wav_path: PathBuf::from("/tmp/zh.wav"),
                    app_id: None,
                    raw_unconditioned: false,
                    expected_transcript: Some("开放时间早上九点至下午五点。".to_owned()),
                    asr_specs: vec![
                        "ncnn-sense-voice-int8,magpie:openai/gpt-4o-transcribe".to_owned()
                    ],
                    polish_specs: vec![
                        "bypass,deterministic,magpie:openai/gpt-4.1-mini".to_owned()
                    ],
                    magpie_url: Some("http://127.0.0.1:3425/v1".to_owned()),
                    magpie_key: Some("magpie-voxflow".to_owned()),
                    svg_out: Some(PathBuf::from("/tmp/out.svg")),
                    html_out: Some(PathBuf::from("/tmp/out.html")),
                    models_dir: None,
                    utterance_id_hint: None,
                    skip_capture_store_persist: false,
                },
                socket: None,
                json: true,
            }
        );

        assert_eq!(
            parse_cli_args(&to_args(&[
                "--save-feedback-case",
                "7",
                "--expected",
                "把接口文档推到 GitHub。",
                "--tags",
                "homophone,zh_en_code_switch",
                "--include-context",
                "--upload-hf",
                "--hf-repo",
                "alice/voxflow-eval-vault",
                "--json"
            ]))
            .unwrap(),
            CliCommand::SaveFeedbackCase {
                options: LinuxSaveFeedbackOptions {
                    target: "7".to_owned(),
                    expected_transcript: Some("把接口文档推到 GitHub。".to_owned()),
                    error_tags: vec![
                        FeedbackErrorTag::Homophone,
                        FeedbackErrorTag::ZhEnCodeSwitch
                    ],
                    notes: String::new(),
                    include_app_context: true,
                    upload_hf: true,
                    hf_repo: Some("alice/voxflow-eval-vault".to_owned()),
                    eval_set_dir: None,
                    app_id: None,
                },
                socket: None,
                json: true,
            }
        );
    }
}
