#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use voxflow_win_app::daemon_win32::{
    init_openmp_spin_policy, probe_windows_status_report, transcribe_and_polish_wav_file,
};

fn print_usage() {
    println!(
        "VoxFlow Windows Zero-Config Voice Input Daemon (voxflow-windows.exe)\n\
         Usage:\n\
           voxflow-windows                         Start resident tray, HUD, hook, WASAPI & TSF server\n\
           voxflow-windows --status                Print probed hardware, SIMD/Vulkan tier, models & TSF pipe\n\
           voxflow-windows --transcribe-wav <wav> [--app <exe>]  Run offline WAV -> DSP -> ncnn ASR -> FastPolish\n\
           voxflow-windows --register-ime          Register voxflow_tsf.dll TSF COM Input Method\n\
           voxflow-windows --unregister-ime        Unregister voxflow_tsf.dll TSF COM Input Method"
    );
}

fn main() -> ExitCode {
    init_openmp_spin_policy();
    let args: Vec<String> = env::args().skip(1).collect();

    #[cfg(windows)]
    if !args.is_empty() {
        voxflow_win_app::daemon_win32::win32_app::attach_parent_console_if_present();
    }

    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_usage();
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--status") {
        #[cfg(windows)]
        let sid = voxflow_win_app::daemon_win32::win32_app::windows_session_id();
        #[cfg(not(windows))]
        let sid = 1_u32;

        return match probe_windows_status_report(sid) {
            Ok(report) => {
                match serde_json::to_string_pretty(&report) {
                    Ok(json) => println!("{json}"),
                    Err(e) => eprintln!("failed serializing status JSON: {e}"),
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-windows --status failed: {err}");
                ExitCode::FAILURE
            }
        };
    }

    if let Some(pos) = args.iter().position(|a| a == "--transcribe-wav") {
        let Some(wav_arg) = args.get(pos + 1) else {
            eprintln!("error: --transcribe-wav requires a path to a .wav file");
            return ExitCode::FAILURE;
        };
        let target_app = args
            .iter()
            .position(|a| a == "--app")
            .and_then(|i| args.get(i + 1))
            .map(String::as_str)
            .unwrap_or("notepad.exe");

        return match transcribe_and_polish_wav_file(&PathBuf::from(wav_arg), target_app) {
            Ok(report) => {
                match serde_json::to_string_pretty(&report) {
                    Ok(json) => println!("{json}"),
                    Err(e) => eprintln!("failed serializing transcription report: {e}"),
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("voxflow-windows --transcribe-wav failed: {err}");
                ExitCode::FAILURE
            }
        };
    }

    if args.iter().any(|a| a == "--register-ime" || a == "--unregister-ime") {
        let register = args.iter().any(|a| a == "--register-ime");
        #[cfg(windows)]
        {
            return match voxflow_win_app::daemon_win32::win32_app::register_or_unregister_tsf_ime(
                register,
            ) {
                Ok(path) => {
                    let verb = if register { "registered" } else { "unregistered" };
                    println!("VoxFlow TSF IME {verb}: {}", path.display());
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("VoxFlow TSF IME registration failed: {err}");
                    ExitCode::FAILURE
                }
            };
        }
        #[cfg(not(windows))]
        {
            let _ = register;
            eprintln!("--register-ime is supported only on Windows hosts");
            return ExitCode::FAILURE;
        }
    }

    #[cfg(windows)]
    {
        match voxflow_win_app::daemon_win32::win32_app::run_windows_daemon() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("voxflow-windows daemon exited with error: {err}");
                ExitCode::FAILURE
            }
        }
    }

    #[cfg(not(windows))]
    {
        print_usage();
        ExitCode::SUCCESS
    }
}
