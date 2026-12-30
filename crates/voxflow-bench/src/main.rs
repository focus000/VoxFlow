#![forbid(unsafe_code)]

use std::env;
use std::path::PathBuf;
use std::process;

use voxflow_bench::{
    render_e2e_audio, render_eval_25, render_full_suite, render_hw_probe, render_pareto_bench,
    render_statechart_stress, run_e2e_audio, run_eval_25, run_full_suite, run_hw_probe,
    run_pareto_bench, run_statechart_stress, write_json_atomic,
};
use voxflow_types::{VoxError, VoxResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subcommand {
    HwProbe,
    Eval25,
    E2eAudio,
    ParetoBench,
    StatechartStress,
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
}

fn print_usage() {
    eprintln!(
        "Usage: voxflow-bench [hw-probe | eval-25 | e2e-audio | pareto-bench | statechart-stress | all] [OPTIONS]\n\
         \n\
         Options:\n\
         \x20 --json                   Print structured JSON to stdout\n\
         \x20 --both                   Print human tables followed by structured JSON\n\
         \x20 --json-out <PATH>        Atomically write structured JSON report to <PATH>\n\
         \x20 --extra-wav-dir <DIR>    Optional directory containing extra ja.wav / ko.wav clips\n\
         \x20 --eval-iters <N>         Warm interleaved iterations for eval-25 (default: 5)\n\
         \x20 --audio-iters <N>        Warm interleaved iterations for e2e-audio (default: 9)\n\
         \x20 --stress-events <N>      Events per trial for statechart-stress (default: 10000)\n\
         \x20 --stress-trials <N>      Warm trials for statechart-stress (default: 9)\n\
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
            "all" if subcommand.is_none() => subcommand = Some(Subcommand::All),
            "--json" => format = OutputFormat::Json,
            "--both" => format = OutputFormat::Both,
            "--human" => format = OutputFormat::Human,
            "--json-out" => {
                let p = args.next().ok_or_else(|| VoxError::InvalidValue {
                    field: "--json-out",
                    reason: "missing output file path".to_owned(),
                })?;
                json_out = Some(PathBuf::from(p));
            }
            "--extra-wav-dir" => {
                let p = args.next().ok_or_else(|| VoxError::InvalidValue {
                    field: "--extra-wav-dir",
                    reason: "missing directory path".to_owned(),
                })?;
                extra_wav_dir = Some(PathBuf::from(p));
            }
            "--eval-iters" => eval_iters = parse_usize_arg("--eval-iters", args.next())?,
            "--audio-iters" => audio_iters = parse_usize_arg("--audio-iters", args.next())?,
            "--stress-events" => stress_events = parse_usize_arg("--stress-events", args.next())?,
            "--stress-trials" => stress_trials = parse_usize_arg("--stress-trials", args.next())?,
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
            let json = serde_json::to_string_pretty(report).map_err(|err| VoxError::InvalidValue {
                field: "json",
                reason: err.to_string(),
            })?;
            println!("{json}");
        }
        OutputFormat::Both => {
            print!("{human}");
            println!("\n--- JSON REPORT ---");
            let json = serde_json::to_string_pretty(report).map_err(|err| VoxError::InvalidValue {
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
