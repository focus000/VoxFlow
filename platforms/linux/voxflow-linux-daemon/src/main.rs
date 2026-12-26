use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use voxflow_linux_daemon::platform_bridge::run_hud_self_test;
use voxflow_linux_daemon::runtime::{query_local_status, run_daemon, transcribe_wav_file};

#[derive(Debug, PartialEq, Eq)]
enum CliCommand {
    Daemon {
        socket: Option<PathBuf>,
        no_hud: bool,
    },
    Status {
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
    Help,
}

fn parse_cli_args(args: &[String]) -> Result<CliCommand, String> {
    if args.is_empty() {
        return Ok(CliCommand::Daemon {
            socket: None,
            no_hud: false,
        });
    }

    let mut mode: Option<&str> = None;
    let mut socket: Option<PathBuf> = None;
    let mut wav_path: Option<PathBuf> = None;
    let mut app_id: Option<String> = None;
    let mut json = false;
    let mut no_hud = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--help" | "-h" => return Ok(CliCommand::Help),
            "--daemon" => mode = Some("daemon"),
            "--status" => mode = Some("status"),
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
        "status" => Ok(CliCommand::Status { socket, json }),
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
        "Usage: voxflow-linux-daemon [COMMAND] [OPTIONS]\n\
         \n\
         Commands:\n\
         \x20 --daemon                              Run resident Unix socket IME daemon + HUD + tray (default)\n\
         \x20 --status                              Print zero-config HardwareCapabilities and RuntimeProfile\n\
         \x20 --transcribe-wav <path> [--app-id ID] Run full DSP + ncnn VAD/ASR + FastPolish pipeline on WAV\n\
         \x20 --self-test-hud                       Verify GTK/X11 non-activating capsule HUD & Mutter guard\n\
         \x20 --help                                Show usage\n\
         \n\
         Options:\n\
         \x20 --socket <path>                       Override Unix domain socket path\n\
         \x20 --no-hud                              Run daemon without mapping GTK floating HUD\n\
         \x20 --json                                Emit pure JSON output"
    );
}

fn ensure_openmp_burst_spin_policy() {
    #[cfg(target_os = "linux")]
    {
        if env::var_os("GOMP_SPINCOUNT").is_none()
            && env::var_os("VOXFLOW_OMP_INIT").is_none()
        {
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
        CliCommand::Daemon { socket, no_hud } => {
            match run_daemon(socket.as_deref(), no_hud) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("voxflow-linux-daemon fatal: {err}");
                    ExitCode::from(1)
                }
            }
        }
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
