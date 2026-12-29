use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use voxflow_linux_daemon::platform_bridge::run_hud_self_test;
use voxflow_linux_daemon::runtime::{
    query_local_status, run_daemon, send_cli_bean_action, send_cli_session_action,
    transcribe_wav_file, CliBeanAction, CliSessionAction,
};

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
    let mut socket: Option<PathBuf> = None;
    let mut wav_path: Option<PathBuf> = None;
    let mut app_id: Option<String> = None;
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

        match arg {
            "--help" | "-h" | "help" => return Ok(CliCommand::Help),
            "--version" | "-V" | "version" => return Ok(CliCommand::Version),
            "--daemon" | "daemon" => mode = Some("daemon"),
            "--status" | "status" => mode = Some("status"),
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
         \x20 --transcribe-wav <path> [--app-id ID] Run full DSP + ncnn VAD/ASR + FastPolish pipeline on WAV\n\
         \x20 --self-test-hud                       Verify GTK/X11 non-activating capsule HUD & Mutter guard\n\
         \x20 --help                                Show usage\n\
         \n\
         Options:\n\
         \x20 --socket <path>                       Override Unix domain socket path\n\
         \x20 --no-hud                              Run daemon without mapping GTK floating HUD\n\
         \x20 --json                                Emit pure JSON output",
        env!("CARGO_PKG_VERSION")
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
}
