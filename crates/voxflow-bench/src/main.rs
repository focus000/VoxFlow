#![forbid(unsafe_code)]

use std::env;
use std::path::PathBuf;
use std::process;

use voxflow_bench::{
    build_chart_from_utterance_report, emit_chart_artifacts, parse_slice_specs,
    render_corpus_eval_report, render_e2e_audio, render_eval_25, render_full_suite,
    render_hf_upload_receipt, render_hw_probe, render_hydrate_corpus_report, render_pareto_bench,
    render_statechart_stress, render_utterance_eval_report, resolve_asr_targets,
    resolve_default_corpus_dir, resolve_polish_targets, run_e2e_audio, run_eval_25, run_full_suite,
    run_hw_probe, run_pareto_bench, run_statechart_stress, write_json_atomic,
};
use voxflow_eval::{
    hydrate_open_corpus, run_corpus_eval_matrix, run_utterance_eval_matrix,
    upload_case_to_hf_dataset, CorpusEvalRequest, FetchCorpusOptions, MagpieGatewayConfig,
    UtteranceEvalRequest,
};
use voxflow_types::{AppContextProfile, VoxError, VoxResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subcommand {
    HwProbe,
    Eval25,
    E2eAudio,
    ParetoBench,
    StatechartStress,
    FetchCorpus,
    EvalMatrix,
    UploadCase,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Human,
    Json,
    Both,
}

#[derive(Debug, Clone)]
struct CliConfig {
    subcommand: Subcommand,
    format: OutputFormat,
    json_out: Option<PathBuf>,
    extra_wav_dir: Option<PathBuf>,
    eval_iters: usize,
    audio_iters: usize,
    stress_events: usize,
    stress_trials: usize,
    out_dir: Option<PathBuf>,
    slice_args: Vec<String>,
    max_per_slice: Option<usize>,
    commercial_only: bool,
    corpus_dir: Option<PathBuf>,
    wav_path: Option<PathBuf>,
    expected_text: Option<String>,
    asr_args: Vec<String>,
    polish_args: Vec<String>,
    magpie_url: Option<String>,
    magpie_key: Option<String>,
    condition_audio: bool,
    max_clips: Option<usize>,
    svg_out: Option<PathBuf>,
    html_out: Option<PathBuf>,
    case_dir: Option<PathBuf>,
    hf_repo: Option<String>,
}

fn print_usage() {
    eprintln!(
        "Usage: voxflow-bench [SUBCOMMAND] [OPTIONS]\n\
         \n\
         Subcommands:\n\
         \x20 hw-probe                 Hardware tier, SIMD/Vulkan/ANE, and model checksum audit\n\
         \x20 eval-25                  25-case FastPolish evaluation fixture benchmark\n\
         \x20 e2e-audio                Multilingual end-to-end audio-to-commit benchmark\n\
         \x20 pareto-bench             Local non-streaming ASR + SLM Pareto latency suite\n\
         \x20 statechart-stress        50,000-event formal statechart invariant verification\n\
         \x20 fetch-corpus             Hydrate stratified 9-dataset 235-clip open eval corpus\n\
         \x20 eval-matrix              Multi-model (Local + Magpie) matrix + Pareto SVG/HTML\n\
         \x20 upload-case              Upload a saved feedback case to private HF Dataset vault\n\
         \x20 all                      Run hw-probe, eval-25, e2e-audio, and statechart-stress\n\
         \n\
         Common Options:\n\
         \x20 --json                   Print structured JSON to stdout\n\
         \x20 --both                   Print human tables followed by structured JSON\n\
         \x20 --json-out <PATH>        Atomically write structured JSON report to <PATH>\n\
         \x20 --extra-wav-dir <DIR>    Optional directory containing extra ja.wav / ko.wav clips\n\
         \x20 --eval-iters <N>         Warm interleaved iterations for eval-25 (default: 5)\n\
         \x20 --audio-iters <N>        Warm interleaved iterations for e2e-audio (default: 9)\n\
         \x20 --stress-events <N>      Events per trial for statechart-stress (default: 10000)\n\
         \x20 --stress-trials <N>      Warm trials for statechart-stress (default: 9)\n\
         \n\
         fetch-corpus Options:\n\
         \x20 --out-dir <DIR>          Output directory for wav16k/ and manifest.jsonl\n\
         \x20 --slice <SLUG>           Filter slice(s), comma-separated or repeated\n\
         \x20 --max-per-slice <N>      Cap clips fetched per slice\n\
         \x20 --commercial-only        Fetch only commercially permissive slices (170 clips)\n\
         \n\
         eval-matrix Options:\n\
         \x20 --corpus-dir <DIR>       Directory containing manifest.jsonl\n\
         \x20 --wav <PATH>             Single WAV/FLAC/Opus audio file to evaluate\n\
         \x20 --expected <TEXT>        Reference expected transcript for --wav scoring\n\
         \x20 --asr <TARGETS>          Comma-separated ASR slugs or magpie:<model_id>\n\
         \x20 --polish <TARGETS>       Comma-separated polish targets or magpie:<model_id>\n\
         \x20 --magpie-url <URL>       Magpie base URL (default: http://127.0.0.1:3425/v1)\n\
         \x20 --magpie-key <KEY>       Magpie bearer token (default: magpie-voxflow)\n\
         \x20 --condition-audio        Apply 80 Hz HPF + AGC + limiter to --wav input\n\
         \x20 --max-clips <N>          Cap number of clips evaluated from --corpus-dir\n\
         \x20 --svg-out <PATH>         Write standalone Pareto .svg chart to <PATH>\n\
         \x20 --html-out <PATH>        Write interactive 3-tab Pareto .html report to <PATH>\n\
         \n\
         upload-case Options:\n\
         \x20 --case-dir <DIR>         Saved feedback case directory containing case.json\n\
         \x20 --hf-repo <USER/REPO>    Override private HuggingFace dataset repository\n\
         \x20 -h, --help               Print this help summary"
    );
}

fn parse_usize_arg(flag: &'static str, raw: Option<String>) -> VoxResult<usize> {
    let val = raw.ok_or_else(|| VoxError::InvalidValue {
        field: flag,
        reason: "missing numeric value".to_owned(),
    })?;
    val.parse::<usize>().map_err(|err| VoxError::InvalidValue {
        field: flag,
        reason: format!("invalid integer '{val}': {err}"),
    })
}

fn parse_string_arg(flag: &'static str, raw: Option<String>) -> VoxResult<String> {
    raw.filter(|s| !s.is_empty())
        .ok_or_else(|| VoxError::InvalidValue {
            field: flag,
            reason: "missing value".to_owned(),
        })
}

fn parse_cli() -> VoxResult<Option<CliConfig>> {
    let mut args = env::args().skip(1);
    let mut subcommand: Option<Subcommand> = None;
    let mut format = OutputFormat::Human;
    let mut json_out = None;
    let mut extra_wav_dir = None;
    let mut eval_iters = 5_usize;
    let mut audio_iters = 9_usize;
    let mut stress_events = 10_000_usize;
    let mut stress_trials = 9_usize;
    let mut out_dir = None;
    let mut slice_args = Vec::new();
    let mut max_per_slice = None;
    let mut commercial_only = false;
    let mut corpus_dir = None;
    let mut wav_path = None;
    let mut expected_text = None;
    let mut asr_args = Vec::new();
    let mut polish_args = Vec::new();
    let mut magpie_url = None;
    let mut magpie_key = None;
    let mut condition_audio = false;
    let mut max_clips = None;
    let mut svg_out = None;
    let mut html_out = None;
    let mut case_dir = None;
    let mut hf_repo = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            "hw-probe" if subcommand.is_none() => subcommand = Some(Subcommand::HwProbe),
            "eval-25" if subcommand.is_none() => subcommand = Some(Subcommand::Eval25),
            "e2e-audio" if subcommand.is_none() => subcommand = Some(Subcommand::E2eAudio),
            "pareto-bench" if subcommand.is_none() => subcommand = Some(Subcommand::ParetoBench),
            "statechart-stress" if subcommand.is_none() => {
                subcommand = Some(Subcommand::StatechartStress);
            }
            "fetch-corpus" if subcommand.is_none() => subcommand = Some(Subcommand::FetchCorpus),
            "eval-matrix" if subcommand.is_none() => subcommand = Some(Subcommand::EvalMatrix),
            "upload-case" if subcommand.is_none() => subcommand = Some(Subcommand::UploadCase),
            "all" if subcommand.is_none() => subcommand = Some(Subcommand::All),
            "--json" => format = OutputFormat::Json,
            "--both" => format = OutputFormat::Both,
            "--human" => format = OutputFormat::Human,
            "--json-out" => {
                json_out = Some(PathBuf::from(parse_string_arg("--json-out", args.next())?));
            }
            "--extra-wav-dir" => {
                extra_wav_dir = Some(PathBuf::from(parse_string_arg(
                    "--extra-wav-dir",
                    args.next(),
                )?));
            }
            "--eval-iters" => eval_iters = parse_usize_arg("--eval-iters", args.next())?,
            "--audio-iters" => audio_iters = parse_usize_arg("--audio-iters", args.next())?,
            "--stress-events" => stress_events = parse_usize_arg("--stress-events", args.next())?,
            "--stress-trials" => stress_trials = parse_usize_arg("--stress-trials", args.next())?,
            "--out-dir" => {
                out_dir = Some(PathBuf::from(parse_string_arg("--out-dir", args.next())?));
            }
            "--slice" => slice_args.push(parse_string_arg("--slice", args.next())?),
            "--max-per-slice" => {
                max_per_slice = Some(parse_usize_arg("--max-per-slice", args.next())?);
            }
            "--commercial-only" => commercial_only = true,
            "--corpus-dir" => {
                corpus_dir = Some(PathBuf::from(parse_string_arg(
                    "--corpus-dir",
                    args.next(),
                )?));
            }
            "--wav" => {
                wav_path = Some(PathBuf::from(parse_string_arg("--wav", args.next())?));
            }
            "--expected" => expected_text = Some(parse_string_arg("--expected", args.next())?),
            "--asr" => asr_args.push(parse_string_arg("--asr", args.next())?),
            "--polish" => polish_args.push(parse_string_arg("--polish", args.next())?),
            "--magpie-url" => magpie_url = Some(parse_string_arg("--magpie-url", args.next())?),
            "--magpie-key" => magpie_key = Some(parse_string_arg("--magpie-key", args.next())?),
            "--condition-audio" => condition_audio = true,
            "--max-clips" => max_clips = Some(parse_usize_arg("--max-clips", args.next())?),
            "--svg-out" => {
                svg_out = Some(PathBuf::from(parse_string_arg("--svg-out", args.next())?));
            }
            "--html-out" => {
                html_out = Some(PathBuf::from(parse_string_arg("--html-out", args.next())?));
            }
            "--case-dir" => {
                case_dir = Some(PathBuf::from(parse_string_arg("--case-dir", args.next())?));
            }
            "--hf-repo" => hf_repo = Some(parse_string_arg("--hf-repo", args.next())?),
            other => {
                return Err(VoxError::InvalidValue {
                    field: "cli_arg",
                    reason: format!("unrecognized argument '{other}'"),
                });
            }
        }
    }

    Ok(Some(CliConfig {
        subcommand: subcommand.unwrap_or(Subcommand::All),
        format,
        json_out,
        extra_wav_dir,
        eval_iters,
        audio_iters,
        stress_events,
        stress_trials,
        out_dir,
        slice_args,
        max_per_slice,
        commercial_only,
        corpus_dir,
        wav_path,
        expected_text,
        asr_args,
        polish_args,
        magpie_url,
        magpie_key,
        condition_audio,
        max_clips,
        svg_out,
        html_out,
        case_dir,
        hf_repo,
    }))
}

fn emit_output<T: serde::Serialize>(
    report: &T,
    human: &str,
    format: OutputFormat,
    json_out: Option<&PathBuf>,
) -> VoxResult<()> {
    if let Some(path) = json_out {
        write_json_atomic(report, path)?;
    }
    match format {
        OutputFormat::Human => {
            print!("{human}");
        }
        OutputFormat::Json => {
            let json =
                serde_json::to_string_pretty(report).map_err(|err| VoxError::InvalidValue {
                    field: "json",
                    reason: err.to_string(),
                })?;
            println!("{json}");
        }
        OutputFormat::Both => {
            print!("{human}");
            println!("\n--- JSON REPORT ---");
            let json =
                serde_json::to_string_pretty(report).map_err(|err| VoxError::InvalidValue {
                    field: "json",
                    reason: err.to_string(),
                })?;
            println!("{json}");
        }
    }
    Ok(())
}

fn run() -> VoxResult<()> {
    let Some(cfg) = parse_cli()? else {
        return Ok(());
    };

    match cfg.subcommand {
        Subcommand::HwProbe => {
            let rep = run_hw_probe(9)?;
            let human = render_hw_probe(&rep);
            emit_output(&rep, &human, cfg.format, cfg.json_out.as_ref())?;
        }
        Subcommand::Eval25 => {
            let rep = run_eval_25(cfg.eval_iters)?;
            let human = render_eval_25(&rep);
            emit_output(&rep, &human, cfg.format, cfg.json_out.as_ref())?;
        }
        Subcommand::E2eAudio => {
            let rep = run_e2e_audio(cfg.audio_iters, cfg.extra_wav_dir.as_deref())?;
            let human = render_e2e_audio(&rep);
            emit_output(&rep, &human, cfg.format, cfg.json_out.as_ref())?;
        }
        Subcommand::ParetoBench => {
            let rep = run_pareto_bench(cfg.eval_iters)?;
            let human = render_pareto_bench(&rep);
            emit_output(&rep, &human, cfg.format, cfg.json_out.as_ref())?;
        }
        Subcommand::StatechartStress => {
            let rep = run_statechart_stress(cfg.stress_events, cfg.stress_trials)?;
            let human = render_statechart_stress(&rep);
            emit_output(&rep, &human, cfg.format, cfg.json_out.as_ref())?;
        }
        Subcommand::FetchCorpus => {
            let dest = cfg.out_dir.unwrap_or_else(resolve_default_corpus_dir);
            let slices_filter = parse_slice_specs(&cfg.slice_args)?;
            let rep = hydrate_open_corpus(
                &dest,
                &FetchCorpusOptions {
                    slices_filter,
                    max_clips_per_slice: cfg.max_per_slice,
                    commercial_only: cfg.commercial_only,
                },
            )?;
            let human = render_hydrate_corpus_report(&rep);
            emit_output(&rep, &human, cfg.format, cfg.json_out.as_ref())?;
        }
        Subcommand::EvalMatrix => {
            if cfg.corpus_dir.is_some() && cfg.wav_path.is_some() {
                return Err(VoxError::InvalidValue {
                    field: "eval-matrix",
                    reason: "specify either --corpus-dir or --wav, not both".to_owned(),
                });
            }
            let asr_targets = resolve_asr_targets(&cfg.asr_args)?;
            let polish_targets = resolve_polish_targets(&cfg.polish_args)?;
            let mut magpie_config = MagpieGatewayConfig::default();
            if let Some(url) = cfg.magpie_url {
                magpie_config.base_url = url;
            }
            if let Some(key) = cfg.magpie_key {
                magpie_config.api_key = key;
            }

            if let Some(wav) = cfg.wav_path {
                let clip_id = wav
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("wav-utterance")
                    .to_owned();
                let rep = run_utterance_eval_matrix(
                    &UtteranceEvalRequest {
                        clip_id,
                        samples_16k: Vec::new(),
                        audio_path: Some(wav),
                        audio_needs_conditioning: cfg.condition_audio,
                        asr_targets,
                        polish_targets,
                        context_profile: AppContextProfile::ProseDocument,
                        locale: String::new(),
                        selected_text: None,
                        hotwords: Vec::new(),
                        expected_transcript: cfg.expected_text,
                        verbatim_reference: None,
                        magpie_config,
                        models_dir: None,
                        coreml_dir: None,
                    },
                    None,
                )?;
                if cfg.svg_out.is_some() || cfg.html_out.is_some() {
                    let chart = build_chart_from_utterance_report(&rep);
                    emit_chart_artifacts(&chart, cfg.svg_out.as_deref(), cfg.html_out.as_deref())?;
                }
                let human = render_utterance_eval_report(
                    &rep,
                    cfg.svg_out.as_deref(),
                    cfg.html_out.as_deref(),
                );
                emit_output(&rep, &human, cfg.format, cfg.json_out.as_ref())?;
            } else {
                let corpus_dir = cfg.corpus_dir.unwrap_or_else(resolve_default_corpus_dir);
                let rep = run_corpus_eval_matrix(
                    &CorpusEvalRequest {
                        title: None,
                        subtitle: None,
                        corpus_dir: Some(corpus_dir),
                        clips: Vec::new(),
                        max_clips: cfg.max_clips,
                        asr_targets,
                        polish_targets,
                        magpie_config,
                        models_dir: None,
                        coreml_dir: None,
                        svg_out_path: None,
                        html_out_path: None,
                    },
                    None,
                )?;
                emit_chart_artifacts(
                    &rep.chart,
                    cfg.svg_out.as_deref(),
                    cfg.html_out.as_deref(),
                )?;
                let human = render_corpus_eval_report(
                    &rep,
                    cfg.svg_out.as_deref(),
                    cfg.html_out.as_deref(),
                );
                emit_output(&rep, &human, cfg.format, cfg.json_out.as_ref())?;
            }
        }
        Subcommand::UploadCase => {
            let dir = cfg.case_dir.ok_or_else(|| VoxError::InvalidValue {
                field: "--case-dir",
                reason: "upload-case requires --case-dir <DIR>".to_owned(),
            })?;
            let receipt = upload_case_to_hf_dataset(&dir, cfg.hf_repo.as_deref())?;
            let human = render_hf_upload_receipt(&receipt);
            emit_output(&receipt, &human, cfg.format, cfg.json_out.as_ref())?;
        }
        Subcommand::All => {
            let rep = run_full_suite(
                cfg.eval_iters,
                cfg.audio_iters,
                cfg.stress_events,
                cfg.stress_trials,
                cfg.extra_wav_dir.as_deref(),
            )?;
            let human = render_full_suite(&rep);
            emit_output(&rep, &human, cfg.format, cfg.json_out.as_ref())?;
        }
    }

    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("voxflow-bench error: {err}");
        process::exit(1);
    }
}
