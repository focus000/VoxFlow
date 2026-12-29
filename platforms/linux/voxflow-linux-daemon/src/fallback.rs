use std::env;
use std::io::Write;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use voxflow_core::{AppContextProfile, InjectionOutcome, VoxError, VoxResult};

use crate::platform_bridge::{
    desktop_pump_events, gtk_clipboard_get_text, gtk_clipboard_set_text, x11_send_paste_shortcut,
};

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

fn pump_gtk_selection_loop(duration_ms: u64) {
    let steps = (duration_ms / 5).max(1);
    for _ in 0..steps {
        desktop_pump_events();
        thread::sleep(Duration::from_millis(5));
    }
    desktop_pump_events();
}

/// Reports whether an in-process GTK3 or CLI clipboard backend is ready for UTF-8 injection.
pub fn probe_clipboard_readiness() -> (bool, String) {
    let is_wayland = env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let is_x11 = env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());

    if is_x11 && gtk_clipboard_get_text().is_ok() {
        return (true, "gtk3_x11_clipboard".to_owned());
    }
    if is_wayland && command_exists("wl-copy") {
        return (true, "wl-clipboard".to_owned());
    }
    if gtk_clipboard_get_text().is_ok() {
        return (true, "gtk3_clipboard".to_owned());
    }
    if is_x11 && command_exists("xclip") {
        return (true, "xclip".to_owned());
    }
    if is_x11 && command_exists("xsel") {
        return (true, "xsel".to_owned());
    }
    (false, "no_clipboard_backend".to_owned())
}

/// Copies `text` to the Linux Wayland or X11 system clipboard without shell expansion.
pub fn copy_to_system_clipboard(text: &str) -> VoxResult<()> {
    let is_wayland = env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let is_x11 = env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());

    if is_wayland && !is_x11 && command_exists("wl-copy") {
        pipe_stdin_command(
            "wl-copy",
            &["--type", "text/plain;charset=utf-8"],
            text.as_bytes(),
        )
        .map_err(|detail| VoxError::ContextUnavailable { detail })?;
        return Ok(());
    }

    if gtk_clipboard_set_text(Some(text)).is_ok() {
        pump_gtk_selection_loop(15);
        return Ok(());
    }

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
        detail: "no clipboard backend (GTK3/wl-copy/xclip/xsel) available".to_owned(),
    })
}

enum ClipboardSnapshot {
    GtkEmpty,
    Bytes(Vec<u8>),
    Unavailable,
}

fn read_system_clipboard(is_wayland: bool, is_x11: bool) -> ClipboardSnapshot {
    if is_wayland && !is_x11 && command_exists("wl-paste") {
        if let Some(bytes) = read_stdout_command("wl-paste", &["--no-newline"]) {
            return ClipboardSnapshot::Bytes(bytes);
        }
    }

    if let Ok(opt_text) = gtk_clipboard_get_text() {
        return match opt_text {
            Some(s) => ClipboardSnapshot::Bytes(s.into_bytes()),
            None => ClipboardSnapshot::GtkEmpty,
        };
    }

    if is_wayland && command_exists("wl-paste") {
        if let Some(bytes) = read_stdout_command("wl-paste", &["--no-newline"]) {
            return ClipboardSnapshot::Bytes(bytes);
        }
    }

    if is_x11 {
        if command_exists("xclip") {
            if let Some(bytes) = read_stdout_command("xclip", &["-selection", "clipboard", "-out"]) {
                return ClipboardSnapshot::Bytes(bytes);
            }
        }
        if command_exists("xsel") {
            if let Some(bytes) = read_stdout_command("xsel", &["--clipboard", "--output"]) {
                return ClipboardSnapshot::Bytes(bytes);
            }
        }
    }

    ClipboardSnapshot::Unavailable
}

fn write_raw_clipboard_bytes(is_wayland: bool, is_x11: bool, bytes: &[u8]) -> Result<(), String> {
    if is_wayland && !is_x11 && command_exists("wl-copy") {
        return pipe_stdin_command("wl-copy", &["--type", "text/plain;charset=utf-8"], bytes);
    }

    if let Ok(utf8) = core::str::from_utf8(bytes) {
        if gtk_clipboard_set_text(Some(utf8)).is_ok() {
            desktop_pump_events();
            return Ok(());
        }
    }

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

/// Injects UTF-8/CJK text when no Fcitx5 or IBus IME client owns the focused input context.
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

    if is_wayland && !is_x11 && command_exists("wtype") {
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

    if is_secure_field {
        return Err(VoxError::InjectionRejected {
            detail: "refusing clipboard fallback inside secure password field".to_owned(),
        });
    }

    let (prev_bytes, prev_was_gtk_empty) = match read_system_clipboard(is_wayland, is_x11) {
        ClipboardSnapshot::Bytes(b) => (Some(b), false),
        ClipboardSnapshot::GtkEmpty => (None, true),
        ClipboardSnapshot::Unavailable => (None, false),
    };

    if write_raw_clipboard_bytes(is_wayland, is_x11, text.as_bytes()).is_err() {
        return Err(VoxError::InjectionRejected {
            detail: "no active IME client and no Wayland/X11 fallback injector available".to_owned(),
        });
    }

    let guard = ClipboardRestoreGuard::arm(prev_bytes, text, sequence_token);
    let pasted = if is_wayland && !is_x11 && command_exists("wtype") {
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

    /* X11 target clients issue asynchronous SelectionRequest events after receiving Ctrl+V; pump GTK main context for 125ms before restoring. */
    pump_gtk_selection_loop(125);

    if let ClipboardSnapshot::Bytes(now_bytes) = read_system_clipboard(is_wayland, is_x11) {
        if let Some(restore_bytes) = guard.should_restore(&now_bytes, sequence_token) {
            let _ = write_raw_clipboard_bytes(is_wayland, is_x11, restore_bytes);
            pump_gtk_selection_loop(25);
        } else if prev_was_gtk_empty
            && guard.sequence_token() == sequence_token
            && fnv1a_64(&now_bytes) == fnv1a_64(text.as_bytes())
        {
            let _ = gtk_clipboard_set_text(None);
            pump_gtk_selection_loop(25);
        }
    }

    Ok(InjectionOutcome::CommittedClipboardFallback)
}
