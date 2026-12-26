use std::env;
use std::io::Write;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use voxflow_core::{AppContextProfile, InjectionOutcome, VoxError, VoxResult};

use crate::platform_bridge::x11_send_paste_shortcut;

/// Computes deterministic 64-bit FNV-1a digest for guarding clipboard restore transactions (`break-ui` #14).
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Verifies that the clipboard still holds VoxFlow's injected payload before restoring the user's prior snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardRestoreGuard {
    previous_contents: Option<Vec<u8>>,
    injected_hash: u64,
    sequence_token: u64,
}

impl ClipboardRestoreGuard {
    pub fn arm(previous_contents: Option<Vec<u8>>, injected_utf8: &str, sequence_token: u64) -> Self {
        Self {
            previous_contents,
            injected_hash: fnv1a_64(injected_utf8.as_bytes()),
            sequence_token,
        }
    }

    pub const fn sequence_token(&self) -> u64 {
        self.sequence_token
    }

    /// Returns `Some(previous_bytes)` iff `current_clipboard` still matches `injected_hash` and `current_seq == sequence_token`.
    pub fn should_restore(&self, current_clipboard: &[u8], current_seq: u64) -> Option<&[u8]> {
        if current_seq != self.sequence_token {
            return None;
        }
        if fnv1a_64(current_clipboard) != self.injected_hash {
            return None;
        }
        self.previous_contents.as_deref()
    }
}

fn command_exists(program: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return true;
        }
    }
    false
}

fn pipe_stdin_command(program: &str, args: &[&str], payload: &[u8]) -> Result<(), String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed spawning {program}: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(payload)
            .map_err(|e| format!("failed piping payload to {program}: {e}"))?;
    }

    let status = child
        .wait()
        .map_err(|e| format!("failed waiting on {program}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} exited with {status}"))
    }
}

fn read_stdout_command(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if output.status.success() {
        Some(output.stdout)
    } else {
        None
    }
}

/// Copies `text` to the Linux Wayland or X11 system clipboard without shell expansion.
pub fn copy_to_system_clipboard(text: &str) -> VoxResult<()> {
    let is_wayland = env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let is_x11 = env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());

    if is_wayland && command_exists("wl-copy") {
        pipe_stdin_command(
            "wl-copy",
            &["--type", "text/plain;charset=utf-8"],
            text.as_bytes(),
        )
        .map_err(|detail| VoxError::ContextUnavailable { detail })?;
        return Ok(());
    }

    if is_x11 {
        if command_exists("xclip") {
            pipe_stdin_command("xclip", &["-selection", "clipboard", "-in"], text.as_bytes())
                .map_err(|detail| VoxError::ContextUnavailable { detail })?;
            return Ok(());
        }
        if command_exists("xsel") {
            pipe_stdin_command("xsel", &["--clipboard", "--input"], text.as_bytes())
                .map_err(|detail| VoxError::ContextUnavailable { detail })?;
            return Ok(());
        }
    }

    Err(VoxError::ContextUnavailable {
        detail: "no clipboard utility (wl-copy/xclip/xsel) available".to_owned(),
    })
}

fn read_system_clipboard(is_wayland: bool, is_x11: bool) -> Option<Vec<u8>> {
    if is_wayland && command_exists("wl-paste") {
        return read_stdout_command("wl-paste", &["--no-newline"]);
    }
    if is_x11 {
        if command_exists("xclip") {
            return read_stdout_command("xclip", &["-selection", "clipboard", "-out"]);
        }
        if command_exists("xsel") {
            return read_stdout_command("xsel", &["--clipboard", "--output"]);
        }
    }
    None
}

fn write_raw_clipboard_bytes(is_wayland: bool, is_x11: bool, bytes: &[u8]) -> Result<(), String> {
    if is_wayland && command_exists("wl-copy") {
        return pipe_stdin_command("wl-copy", &["--type", "text/plain;charset=utf-8"], bytes);
    }
    if is_x11 {
        if command_exists("xclip") {
            return pipe_stdin_command("xclip", &["-selection", "clipboard", "-in"], bytes);
        }
        if command_exists("xsel") {
            return pipe_stdin_command("xsel", &["--clipboard", "--input"], bytes);
        }
    }
    Err("no clipboard backend available".to_owned())
}

/// Injects text when no Fcitx5 or IBus IME client owns the focused input context.
pub fn inject_fallback_text(
    text: &str,
    profile: &AppContextProfile,
    is_secure_field: bool,
    sequence_token: u64,
) -> VoxResult<InjectionOutcome> {
    if text.is_empty() {
        return Ok(InjectionOutcome::CommittedAccessibility);
    }

    let is_wayland = env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let is_x11 = env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    let is_terminal = matches!(profile, AppContextProfile::TerminalCli);

    if is_wayland && command_exists("wtype") {
        let status = Command::new("wtype")
            .arg("--")
            .arg(text)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if status.is_ok_and(|s| s.success()) {
            return Ok(InjectionOutcome::CommittedAccessibility);
        }
    }

    if is_x11 && !text.contains('\n') && text.chars().count() <= 64 && command_exists("xdotool") {
        let status = Command::new("xdotool")
            .args(["type", "--clearmodifiers", "--delay", "0", "--", text])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if status.is_ok_and(|s| s.success()) {
            return Ok(InjectionOutcome::CommittedAccessibility);
        }
    }

    if is_secure_field {
        return Err(VoxError::InjectionRejected {
            detail: "refusing clipboard fallback inside secure password field".to_owned(),
        });
    }

    let prev = read_system_clipboard(is_wayland, is_x11);
    if write_raw_clipboard_bytes(is_wayland, is_x11, text.as_bytes()).is_err() {
        return Err(VoxError::InjectionRejected {
            detail: "no active IME client and no Wayland/X11 fallback injector available".to_owned(),
        });
    }

    let guard = ClipboardRestoreGuard::arm(prev, text, sequence_token);
    let pasted = if is_wayland && command_exists("wtype") {
        let args: &[&str] = if is_terminal {
            &["-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl"]
        } else {
            &["-M", "ctrl", "-k", "v", "-m", "ctrl"]
        };
        Command::new("wtype")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    } else if is_x11 {
        if x11_send_paste_shortcut(is_terminal).is_ok() {
            true
        } else if command_exists("xdotool") {
            let combo = if is_terminal { "ctrl+shift+v" } else { "ctrl+v" };
            Command::new("xdotool")
                .args(["key", "--clearmodifiers", combo])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        } else {
            false
        }
    } else {
        false
    };

    if !pasted {
        return Ok(InjectionOutcome::RejectedCopiedOnly);
    }

    thread::sleep(Duration::from_millis(45));
    if let Some(now_bytes) = read_system_clipboard(is_wayland, is_x11) {
        if let Some(restore_bytes) = guard.should_restore(&now_bytes, sequence_token) {
            let _ = write_raw_clipboard_bytes(is_wayland, is_x11, restore_bytes);
        }
    }

    Ok(InjectionOutcome::CommittedClipboardFallback)
}
