//! Linux Zero-Config Voice Input Method Daemon (`voxflow-linux-daemon`).
//!
//! Wires `voxflow-hw`, `voxflow-audio`, `voxflow-asr` (`ncnn` Silero VAD + StreamingZipformer +
//! SenseVoiceSmall-INT8), `voxflow-ctx`, `voxflow-dict`, `voxflow-polish` (`FastPolishEngine`),
//! and `voxflow-core` (`VoxOrchestrator`) behind a Unix domain socket IPC server for
//! `fcitx5-voxflow` and `ibus-voxflow`, paired with a non-activating Wayland `wlr-layer-shell`
//! / X11 click-through floating capsule HUD and `org.kde.StatusNotifierItem` tray.

pub mod fallback;
pub mod ipc;
pub mod platform_bridge;
pub mod runtime;

#[cfg(test)]
mod tests {
    use std::io::BufReader;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::Duration;

    use voxflow_core::AppContextProfile;
    use voxflow_ctx::{FCITX5_CAPABILITY_PASSWORD, IBUS_PURPOSE_PASSWORD};
    use voxflow_dict::UserLexicon;

    use crate::fallback::{fnv1a_64, ClipboardRestoreGuard};
    use crate::ipc::{
        encode_binary_request, read_ipc_frame, IpcContextPayload, IpcEvent, IpcRequest, WireFraming,
    };
    use crate::platform_bridge::{classify_hud_backend, LinuxHudBackend};
    use crate::runtime::{query_local_status, run_daemon, transcribe_wav_file};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    fn unique_temp_path(stem: &str, ext: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        PathBuf::from(format!("/tmp/vf-linux-test-{stem}-{pid}-{id}.{ext}"))
    }

    #[test]
    fn ipc_framing_roundtrips_both_line_json_and_length_prefixed_binary() {
        let req_line = IpcRequest::TriggerDown {
            timestamp_ms: Some(120),
            context: IpcContextPayload {
                app_name: "code".to_owned(),
                app_id: "com.microsoft.VSCode".to_owned(),
                window_title: "main.rs - voxflow".to_owned(),
                is_password: false,
                ..IpcContextPayload::default()
            },
        };
        let req_bin = IpcRequest::TriggerUp {
            timestamp_ms: Some(460),
        };

        let mut wire_bytes = serde_json::to_vec(&req_line).expect("json serialize");
        wire_bytes.push(b'\n');
        wire_bytes.extend_from_slice(&encode_binary_request(&req_bin).expect("bin encode"));

        let mut reader = BufReader::new(wire_bytes.as_slice());
        let first = read_ipc_frame(&mut reader)
            .expect("decode line frame")
            .expect("first frame present");
        assert_eq!(first.0, req_line);
        assert_eq!(first.1, WireFraming::LineDelimitedJson);

        let second = read_ipc_frame(&mut reader)
            .expect("decode binary frame")
            .expect("second frame present");
        assert_eq!(second.0, req_bin);
        assert_eq!(second.1, WireFraming::LengthPrefixedBinary);

        assert!(read_ipc_frame(&mut reader).expect("eof").is_none());
    }

    #[test]
    fn ipc_context_classifies_password_terminal_email_and_selection_accurately() {
        let fcitx_pw = IpcContextPayload {
            fcitx_capability_flags: FCITX5_CAPABILITY_PASSWORD,
            ..IpcContextPayload::default()
        };
        let (_, surr_pw) = fcitx_pw.into_domain_context();
        assert!(surr_pw.is_secure_field);

        let ibus_pw = IpcContextPayload {
            ibus_input_purpose: Some(IBUS_PURPOSE_PASSWORD),
            ..IpcContextPayload::default()
        };
        let (_, surr_ibus_pw) = ibus_pw.into_domain_context();
        assert!(surr_ibus_pw.is_secure_field);

        let term_ctx = IpcContextPayload {
            is_terminal: true,
            ..IpcContextPayload::default()
        };
        let (prof_term, _) = term_ctx.into_domain_context();
        assert_eq!(prof_term, AppContextProfile::TerminalCli);

        let email_ctx = IpcContextPayload {
            is_email: true,
            ..IpcContextPayload::default()
        };
        let (prof_email, _) = email_ctx.into_domain_context();
        assert_eq!(prof_email, AppContextProfile::Email);

        let sel_ctx = IpcContextPayload {
            app_id: "org.telegram.desktop".to_owned(),
            selected_text: Some("Rewrite me".to_owned()),
            ..IpcContextPayload::default()
        };
        let (prof_sel, _) = sel_ctx.into_domain_context();
        assert_eq!(
            prof_sel,
            AppContextProfile::SelectedTextCommand {
                selected_text: "Rewrite me".to_owned()
            }
        );
    }

    #[test]
    fn clipboard_restore_guard_aborts_when_user_copies_new_data() {
        let original = b"user previous secret snippet".to_vec();
        let guard = ClipboardRestoreGuard::arm(Some(original.clone()), "Dictated sentence.", 7);
        assert_eq!(guard.sequence_token(), 7);
        assert_ne!(fnv1a_64(b"a"), fnv1a_64(b"b"));

        assert_eq!(
            guard.should_restore(b"Dictated sentence.", 7),
            Some(original.as_slice())
        );
        assert_eq!(guard.should_restore(b"User hit Ctrl+C mid-paste", 7), None);
        assert_eq!(guard.should_restore(b"Dictated sentence.", 8), None);
    }

    #[test]
    fn gnome_mutter_wayland_guard_suppresses_focus_stealing_toplevel() {
        assert_eq!(
            classify_hud_backend(Some("wayland-0"), Some(":0"), Some("ubuntu:GNOME"), false),
            LinuxHudBackend::SuppressedMutterWayland
        );
        assert_eq!(
            classify_hud_backend(Some("wayland-0"), None, Some("GNOME"), false),
            LinuxHudBackend::SuppressedMutterWayland
        );
        assert_eq!(
            classify_hud_backend(Some("wayland-1"), Some(":1"), Some("Hyprland"), true),
            LinuxHudBackend::WaylandLayerShell
        );
        assert_eq!(
            classify_hud_backend(None, Some(":99"), Some("XFCE"), false),
            LinuxHudBackend::X11OverrideRedirect
        );
        assert_eq!(
            classify_hud_backend(None, None, None, false),
            LinuxHudBackend::HeadlessNone
        );
    }

    #[test]
    fn local_status_and_unix_socket_ipc_end_to_end_session_with_undo_and_lexicon() {
        let status = query_local_status(None).expect("hardware auto-profile");
        assert!(!status.capabilities.cpu_brand.is_empty());

        let zh_wav = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../models/sense-voice-int8/test_wavs/zh.wav");
        assert!(zh_wav.is_file(), "expected real zh.wav model test fixture");

        let direct_report =
            transcribe_wav_file(&zh_wav, Some("org.telegram.desktop")).expect("transcribe zh.wav");
        assert_eq!(direct_report.context_profile, AppContextProfile::ChatMessaging);
        assert!(!direct_report.polished_text.trim().is_empty());

        let sock_path = unique_temp_path("ipc", "sock");
        let lex_path = unique_temp_path("lex", "json");
        std::env::set_var("VOXFLOW_LEXICON_PATH", &lex_path);

        let daemon_sock = sock_path.clone();
        let handle = thread::spawn(move || {
            run_daemon(Some(&daemon_sock), true).expect("daemon exited cleanly");
        });

        let mut stream_opt = None;
        for _ in 0..80 {
            if let Ok(s) = UnixStream::connect(&sock_path) {
                stream_opt = Some(s);
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let mut writer = stream_opt.expect("connected to voxflow-linux-daemon Unix socket");
        writer
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("set read timeout");
        let reader_stream = writer.try_clone().expect("clone client stream");
        let mut reader = BufReader::new(reader_stream);

        fn send_req(w: &mut UnixStream, req: &IpcRequest) {
            use std::io::Write;
            let mut bytes = serde_json::to_vec(req).unwrap();
            bytes.push(b'\n');
            w.write_all(&bytes).unwrap();
            w.flush().unwrap();
        }

        fn next_event(r: &mut BufReader<UnixStream>) -> IpcEvent {
            use std::io::BufRead;
            let mut line = String::new();
            let n = r.read_line(&mut line).expect("read daemon event line");
            assert!(n > 0, "unexpected EOF from daemon");
            serde_json::from_str(line.trim()).expect("parse IpcEvent JSON")
        }

        send_req(
            &mut writer,
            &IpcRequest::Hello {
                client_kind: "fcitx5".to_owned(),
                client_id: "ic-1".to_owned(),
                pid: Some(std::process::id()),
            },
        );
        let welcome = next_event(&mut reader);
        assert!(matches!(welcome, IpcEvent::Welcome { .. }));

        send_req(
            &mut writer,
            &IpcRequest::TriggerDown {
                timestamp_ms: Some(100),
                context: IpcContextPayload {
                    app_name: "Telegram".to_owned(),
                    app_id: "org.telegram.desktop".to_owned(),
                    supports_preedit: true,
                    ..IpcContextPayload::default()
                },
            },
        );
        send_req(
            &mut writer,
            &IpcRequest::FeedWav {
                wav_path: zh_wav.display().to_string(),
            },
        );
        send_req(
            &mut writer,
            &IpcRequest::TriggerUp {
                timestamp_ms: Some(3_500),
            },
        );

        let mut saw_commit = None;
        let mut saw_clear_preedit = false;
        for _ in 0..512 {
            let ev = next_event(&mut reader);
            match ev {
                IpcEvent::ClearPreedit { .. } => {
                    saw_clear_preedit = true;
                }
                IpcEvent::CommitText { text, .. } => {
                    saw_commit = Some(text);
                    break;
                }
                _ => {}
            }
        }
        let committed = saw_commit.expect("daemon must push CommitText back to active IME");
        assert!(saw_clear_preedit);
        assert!(!committed.trim().is_empty());

        let mut chars: Vec<char> = committed.chars().collect();
        if !chars.is_empty() {
            chars[0] = 'V';
        }
        let edited: String = chars.into_iter().collect();
        send_req(
            &mut writer,
            &IpcRequest::ObserveEdit {
                timestamp_ms: Some(3_700),
                surrounding_text: edited,
            },
        );

        send_req(
            &mut writer,
            &IpcRequest::Undo {
                timestamp_ms: Some(3_800),
            },
        );
        let mut saw_replace_stage1 = false;
        for _ in 0..16 {
            let ev = next_event(&mut reader);
            if matches!(ev, IpcEvent::ReplaceCommit { .. }) {
                saw_replace_stage1 = true;
                break;
            }
        }
        assert!(saw_replace_stage1, "Stage-1 Undo within 4s must emit ReplaceCommit");

        send_req(
            &mut writer,
            &IpcRequest::Undo {
                timestamp_ms: Some(3_900),
            },
        );
        let mut saw_replace_stage2 = false;
        for _ in 0..16 {
            let ev = next_event(&mut reader);
            if let IpcEvent::ReplaceCommit { new_text, .. } = ev {
                assert!(new_text.is_empty(), "Stage-2 Undo must delete raw transcript");
                saw_replace_stage2 = true;
                break;
            }
        }
        assert!(saw_replace_stage2, "Stage-2 Undo must emit empty replacement");

        send_req(&mut writer, &IpcRequest::Shutdown);
        handle.join().expect("join daemon thread");

        if lex_path.exists() {
            let loaded =
                UserLexicon::load_from_path(&lex_path).expect("valid persisted lexicon JSON");
            let _ = loaded.entries();
            let _ = std::fs::remove_file(&lex_path);
        }
    }

    #[test]
    fn x11_active_window_classifies_terminals_ides_chat_email_and_prose() {
        use crate::platform_bridge::{
            resolve_trigger_key_from_sources, x11_window_to_ipc_context, X11WindowContext,
        };

        assert_eq!(
            resolve_trigger_key_from_sources(None, None),
            ("f5".to_owned(), true)
        );
        assert_eq!(
            resolve_trigger_key_from_sources(Some("right_alt"), None),
            ("right_alt".to_owned(), false)
        );
        assert_eq!(
            resolve_trigger_key_from_sources(None, Some(r#"{"trigger_key":"alt_space"}"#)),
            ("alt_space".to_owned(), false)
        );

        for (inst, cls) in [
            ("gnome-terminal-server", "Gnome-terminal"),
            ("kitty", "kitty"),
            ("Alacritty", "Alacritty"),
            ("org.wezfurlong.wezterm", "org.wezfurlong.wezterm"),
            ("konsole", "konsole"),
            ("xterm", "XTerm"),
            ("foot", "foot"),
            ("tilix", "Tilix"),
        ] {
            let win = X11WindowContext {
                found: true,
                window_xid: 42,
                wm_instance: inst.to_owned(),
                wm_class: cls.to_owned(),
                window_title: "bash".to_owned(),
            };
            let (prof, _) = x11_window_to_ipc_context(&win, false).into_domain_context();
            assert_eq!(prof, AppContextProfile::TerminalCli, "failed terminal {cls}");
        }

        for (inst, cls, title) in [
            ("code", "Code", "runtime.rs - voxflow - Visual Studio Code"),
            ("cursor", "Cursor", "lib.rs - Cursor"),
            ("zed", "dev.zed.Zed", "main.rs"),
            ("jetbrains-rustrover", "jetbrains-rustrover", "voxflow - main.rs"),
        ] {
            let win = X11WindowContext {
                found: true,
                window_xid: 99,
                wm_instance: inst.to_owned(),
                wm_class: cls.to_owned(),
                window_title: title.to_owned(),
            };
            let (prof, _) = x11_window_to_ipc_context(&win, false).into_domain_context();
            assert!(
                matches!(prof, AppContextProfile::CodeIde { .. }),
                "expected CodeIde for {cls}, got {prof:?}"
            );
        }

        let chat_win = X11WindowContext {
            found: true,
            window_xid: 100,
            wm_instance: "Navigator".to_owned(),
            wm_class: "firefox".to_owned(),
            window_title: "engineering | Slack — Mozilla Firefox".to_owned(),
        };
        let (chat_prof, _) = x11_window_to_ipc_context(&chat_win, false).into_domain_context();
        assert_eq!(chat_prof, AppContextProfile::ChatMessaging);

        let email_win = X11WindowContext {
            found: true,
            window_xid: 101,
            wm_instance: "Mail".to_owned(),
            wm_class: "Thunderbird".to_owned(),
            window_title: "Write: Quarterly Update - Thunderbird".to_owned(),
        };
        let (email_prof, _) = x11_window_to_ipc_context(&email_win, false).into_domain_context();
        assert_eq!(email_prof, AppContextProfile::Email);

        let prose_win = X11WindowContext {
            found: true,
            window_xid: 102,
            wm_instance: "voxflow-e2e-editor".to_owned(),
            wm_class: "VoxflowEditor".to_owned(),
            window_title: "VoxFlow GTK3 Test Editor".to_owned(),
        };
        let (prose_prof, _) = x11_window_to_ipc_context(&prose_win, false).into_domain_context();
        assert_eq!(prose_prof, AppContextProfile::ProseDocument);
    }

    #[test]
    fn cli_toggle_start_stop_cancel_and_duplicate_daemon_noop() {
        use crate::runtime::{send_control_action, ControlAction};

        let sock_path = unique_temp_path("ctrl", "sock");
        let daemon_sock = sock_path.clone();
        let handle = thread::spawn(move || {
            run_daemon(Some(&daemon_sock), true).expect("primary daemon exited cleanly");
        });

        for _ in 0..80 {
            if UnixStream::connect(&sock_path).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }

        run_daemon(Some(&sock_path), true).expect("duplicate daemon must exit cleanly as no-op");

        let live_status = query_local_status(Some(&sock_path)).expect("live status");
        assert!(live_status.daemon_running);
        assert_eq!(live_status.session_state, "idle");

        let toggled_on =
            send_control_action(Some(&sock_path), ControlAction::Toggle).expect("toggle on");
        assert!(
            toggled_on.session_state.starts_with("capturing:"),
            "toggle from idle must enter capturing, got {}",
            toggled_on.session_state
        );

        let cancelled =
            send_control_action(Some(&sock_path), ControlAction::Cancel).expect("cancel");
        assert_eq!(cancelled.session_state, "idle");

        let started = send_control_action(Some(&sock_path), ControlAction::Start).expect("start");
        assert_eq!(started.session_state, "capturing:HandsFreeLocked");

        let stopped = send_control_action(Some(&sock_path), ControlAction::Stop).expect("stop");
        assert_eq!(stopped.session_state, "idle");

        let mut writer = UnixStream::connect(&sock_path).expect("connect for shutdown");
        {
            use std::io::Write;
            let mut bytes = serde_json::to_vec(&IpcRequest::Shutdown).unwrap();
            bytes.push(b'\n');
            writer.write_all(&bytes).unwrap();
            writer.flush().unwrap();
        }
        handle.join().expect("join primary daemon");
    }
}
