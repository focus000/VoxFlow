use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use voxflow_linux_daemon::platform_bridge::run_hud_self_test;
use voxflow_linux_daemon::runtime::{
    query_local_status, run_daemon, run_doctor, send_control_action, transcribe_wav_file,
    ControlAction,
};

#[derive(Debug, PartialEq, Eq)]
enum CliCommand {
    Daemon {
        socket: Option<PathBuf>,
        no_hud: bool,
    },
    Control {
        action: ControlAction,
        socket: Option<PathBuf>,
        json: bool,
    },
    Status {
        socket: Option<PathBuf>,
        json: bool,
    },
    Doctor {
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
            "--help" | "-h" | "help" => return Ok(CliCommand::Help),
            "--daemon" | "daemon" => mode = Some("daemon"),
            "--toggle" | "toggle" => mode = Some("toggle"),
            "--start" | "start" => mode = Some("start"),
            "--stop" | "stop" => mode = Some("stop"),
            "--cancel" | "cancel" => mode = Some("cancel"),
            "--status" | "status" => mode = Some("status"),
            "--doctor" | "doctor" => mode = Some("doctor"),
            "--self-test-hud" | "self-test-hud" => mode = Some("self-test-hud"),
            "--transcribe-wav" | "transcribe-wav" => {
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
        "toggle" => Ok(CliCommand::Control {
            action: ControlAction::Toggle,
            socket,
            json,
        }),
        "start" => Ok(CliCommand::Control {
            action: ControlAction::Start,
            socket,
            json,
        }),
        "stop" => Ok(CliCommand::Control {
            action: ControlAction::Stop,
            socket,
            json,
        }),
        "cancel" => Ok(CliCommand::Control {
            action: ControlAction::Cancel,
            socket,
            json,
        }),
        "status" => Ok(CliCommand::Status { socket, json }),
        "doctor" => Ok(CliCommand::Doctor { socket, json }),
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
        "Usage: voxflow [COMMAND] [OPTIONS]\n\
         \x20      voxflow-linux-daemon [COMMAND] [OPTIONS]\n\
         \n\
         Commands:\n\
         \x20 --daemon, daemon                      Run resident Unix socket + X11 hotkey daemon + HUD + tray\n\
         \x20 --toggle, toggle                      Start hands-free dictation or seal & commit active utterance\n\
         \x20 --start, start                        Start hands-free dictation\n\
         \x20 --stop, stop                          Seal, polish, and commit active dictation\n\
         \x20 --cancel, cancel                      Cancel active dictation without committing\n\
         \x20 --status, status                      Query live daemon state and HardwareCapabilities\n\
         \x20 --doctor, doctor                      Run live desktop socket, hotkey, cpal mic, model, and XTest checks\n\
         \x20 --transcribe-wav <path> [--app-id ID] Run full DSP + ncnn VAD/ASR + FastPolish pipeline on WAV\n\
         \x20 --self-test-hud                       Verify GTK/X11 non-activating capsule HUD & Mutter guard\n\
         \x20 --help, help                          Show usage\n\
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
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let cmd = match parse_cli_args(&raw_args) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("voxflow-linux-daemon error: {err}");
            return ExitCode::from(2);
        }
    };

    if matches!(cmd, CliCommand::Daemon { .. } | CliCommand::TranscribeWav { .. }) {
        ensure_openmp_burst_spin_policy();
    }

    match cmd {
        CliCommand::Help => {
            print_usage();
            ExitCode::SUCCESS
        }
        CliCommand::Daemon { socket, no_hud } => match run_daemon(socket.as_deref(), no_hud) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("voxflow-linux-daemon fatal: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::Control {
            action,
            socket,
            json,
        } => match send_control_action(socket.as_deref(), action) {
            Ok(resp) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&resp).expect("serialize control response")
                    );
                } else {
                    println!(
                        "voxflow {}: state={} session_id={}",
                        resp.action,
                        resp.session_state,
                        resp.active_session_id
                            .map_or_else(|| "none".to_owned(), |id| id.to_string())
                    );
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow {} error: {err}", action.as_str());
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
                        "Daemon Live:     {} (state={}, pid={})",
                        summary.daemon_running,
                        summary.session_state,
                        summary
                            .daemon_pid
                            .map_or_else(|| "none".to_owned(), |p| p.to_string())
                    );
                    println!(
                        "Trigger Hotkey:  {} (grabbed={}, fallback={}, detail={})",
                        summary.trigger_key,
                        summary.hotkey_grabbed,
                        summary.hotkey_used_fallback,
                        if summary.hotkey_detail.is_empty() {
                            "ok"
                        } else {
                            &summary.hotkey_detail
                        }
                    );
                    println!("HUD Backend:     {}", summary.hud_backend);
                    println!("Audio Backend:   {}", summary.audio_backend);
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
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon status error: {err}");
                ExitCode::from(1)
            }
        },
        CliCommand::Doctor { socket, json } => match run_doctor(socket.as_deref()) {
            Ok(report) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).expect("serialize doctor JSON")
                    );
                } else {
                    println!(
                        "VoxFlow Linux Doctor v{} [{}]",
                        report.version,
                        if report.healthy { "HEALTHY" } else { "DEGRADED" }
                    );
                    println!(
                        "1. Daemon Socket:   {} ({}, state={}, pid={})",
                        if report.daemon_reachable { "OK" } else { "OFFLINE" },
                        report.socket_path,
                        report.daemon_session_state,
                        report
                            .daemon_pid
                            .map_or_else(|| "none".to_owned(), |p| p.to_string())
                    );
                    println!(
                        "2. Display & HUD:   server={} hud={}",
                        report.display_server, report.hud_backend
                    );
                    println!(
                        "3. Global Hotkey:   {} (key={}, fallback={}, detail={})",
                        if report.hotkey_grabbed { "OK" } else { "UNGRABBED" },
                        report.trigger_key,
                        report.hotkey_used_fallback,
                        if report.hotkey_detail.is_empty() {
                            "ok"
                        } else {
                            &report.hotkey_detail
                        }
                    );
                    println!(
                        "4. Audio Capture:   {} (device='{}', live_rms={:.1} dBFS)",
                        report.audio_backend_kind,
                        report.audio_device_name,
                        report.audio_live_rms_dbfs
                    );
                    println!(
                        "5. ncnn Models:     {} (dir='{}', {})",
                        if report.models_ready { "OK" } else { "MISSING" },
                        report.models_dir,
                        report.models_detail
                    );
                    println!(
                        "6. Text Injection:  clipboard={} ({}) xtest={}",
                        if report.clipboard_ready { "OK" } else { "MISSING" },
                        report.clipboard_backend,
                        if report.xtest_ready { "OK" } else { "UNAVAILABLE" }
                    );
                    println!(
                        "7. Compute Profile: tier={} backend={}",
                        report.hardware_tier, report.compute_backend
                    );
                }
                if report.healthy {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            }
            Err(err) => {
                eprintln!("voxflow-linux-daemon doctor error: {err}");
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

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn cli_parser_supports_flags_and_subcommands() {
        let toggle_flag = parse_cli_args(&["--toggle".to_owned()]).expect("parse --toggle");
        let toggle_sub = parse_cli_args(&["toggle".to_owned()]).expect("parse toggle");
        assert_eq!(
            toggle_flag,
            CliCommand::Control {
                action: ControlAction::Toggle,
                socket: None,
                json: false,
            }
        );
        assert_eq!(toggle_flag, toggle_sub);

        let doctor = parse_cli_args(&["doctor".to_owned(), "--json".to_owned()])
            .expect("parse doctor --json");
        assert_eq!(
            doctor,
            CliCommand::Doctor {
                socket: None,
                json: true,
            }
        );

        let stop = parse_cli_args(&[
            "--stop".to_owned(),
            "--socket".to_owned(),
            "/tmp/custom.sock".to_owned(),
        ])
        .expect("parse --stop");
        assert_eq!(
            stop,
            CliCommand::Control {
                action: ControlAction::Stop,
                socket: Some(PathBuf::from("/tmp/custom.sock")),
                json: false,
            }
        );
    }
}
