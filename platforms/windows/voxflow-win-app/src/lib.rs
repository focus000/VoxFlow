//! Native Windows 10/11 Zero-Config Voice Input Method runtime, non-activating Acrylic capsule
//! renderer, UTF-16 surrogate-pair `SendInput` encoder, `WM_RENDERFORMAT` delayed-render clipboard
//! transaction guard, TSF Named Pipe framing protocol, and `win32-tokens.json` premultiplied ARGB
//! color pipeline.

pub mod context_inject_win32;
pub mod daemon_win32;
pub mod hook_win32;
pub mod hud_win32;
pub mod ipc_protocol;
pub mod tokens_win32;
pub mod tray_win32;

#[cfg(windows)]
pub mod win32_abi;

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use voxflow_core::{
        AppContextProfile, Decibels, HudCapsuleGeometry, HudSignalKind, HudViewModel, Millis,
        SessionId, SurroundingContext, TriggerMode, VoxSessionState,
    };
    use voxflow_ctx::classify_context;

    use crate::context_inject_win32::{
        build_windows_signals, decode_utf16_unicode_key_events, encode_utf16_unicode_key_events,
        ClipboardSequenceGuard, UnicodeKeyStroke,
    };
    use crate::hook_win32::{
        TriggerAction, TriggerGestureTracker, VK_CODE_ESCAPE, VK_CODE_LCTRL, VK_CODE_LWIN,
        VK_CODE_RMENU,
    };
    use crate::hud_win32::render_capsule_frame;
    use crate::ipc_protocol::{
        decode_daemon_to_tsf, decode_tsf_to_daemon, encode_daemon_to_tsf, encode_tsf_to_daemon,
        named_pipe_path_for_session, CaretScreenRect, DaemonToTsfMsg, IpcCodecError,
        TsfToDaemonMsg, IPC_HEADER_BYTES, MOD_CTRL,
    };
    use crate::tokens_win32::{dip_to_px, PremulArgb32, Win32Tokens};
    use crate::tray_win32::render_tray_icon_32x32;

    #[test]
    fn utf16_surrogate_pair_keyeventf_unicode_preserves_vietnamese_cjk_and_rocket_emoji() {
        let sample = "Đặng Thị Hồng Nhung 说：请检查 🚀 Rust FFI 的 UTF-16 𠀀 surrogate pairs!\r\nLine 2 🎙️✨";
        let strokes = encode_utf16_unicode_key_events(sample);
        assert!(!strokes.is_empty());

        let has_high_surrogate = strokes.iter().any(|s| {
            matches!(
                s,
                UnicodeKeyStroke::UnicodeUnit {
                    utf16_unit: 0xD800..=0xDBFF,
                    key_up: false
                }
            )
        });
        let has_low_surrogate = strokes.iter().any(|s| {
            matches!(
                s,
                UnicodeKeyStroke::UnicodeUnit {
                    utf16_unit: 0xDC00..=0xDFFF,
                    key_up: false
                }
            )
        });
        assert!(has_high_surrogate, "must emit UTF-16 high surrogates for emoji and CJK Ext-B");
        assert!(has_low_surrogate, "must emit UTF-16 low surrogates for emoji and CJK Ext-B");

        for pair in strokes.chunks_exact(2) {
            match (pair[0], pair[1]) {
                (
                    UnicodeKeyStroke::UnicodeUnit {
                        utf16_unit: u0,
                        key_up: false,
                    },
                    UnicodeKeyStroke::UnicodeUnit {
                        utf16_unit: u1,
                        key_up: true,
                    },
                ) => assert_eq!(u0, u1),
                (
                    UnicodeKeyStroke::VirtualKey {
                        vk: k0,
                        key_up: false,
                    },
                    UnicodeKeyStroke::VirtualKey {
                        vk: k1,
                        key_up: true,
                    },
                ) => assert_eq!(k0, k1),
                other => panic!("unexpected keystroke pair layout: {other:?}"),
            }
        }

        let reconstructed = decode_utf16_unicode_key_events(&strokes)
            .expect("UTF-16 surrogate keystroke stream must decode losslessly");
        let expected_normalized = sample.replace("\r\n", "\n");
        assert_eq!(reconstructed, expected_normalized);
    }

    #[test]
    fn clipboard_sequence_guard_prevents_concurrent_ctrl_c_overwrite_race() {
        let guard = ClipboardSequenceGuard::new(41, 42);
        assert_eq!(guard.seq_before_publish(), 41);
        assert_eq!(guard.seq_after_delayed_publish(), 42);
        assert!(
            guard.should_restore(42),
            "must restore original clipboard when sequence matches VoxFlow delayed-render publish"
        );
        assert!(
            !guard.should_restore(43),
            "must abort restore when user pressed Ctrl+C during paste window (seq incremented to 43)"
        );
        assert!(
            !guard.should_restore(41),
            "must not restore if sequence rolled back or never advanced"
        );

        let failed_publish = ClipboardSequenceGuard::new(99, 99);
        assert!(
            !failed_publish.should_restore(99),
            "must never overwrite clipboard if delayed-render publish did not increment sequence"
        );
    }

    #[test]
    fn tsf_named_pipe_binary_framing_roundtrips_all_opcodes_and_rejects_corrupt_frames() {
        assert_eq!(
            named_pipe_path_for_session(2),
            r"\\.\pipe\VoxFlowTSF_2"
        );

        let inbound_cases = vec![
            TsfToDaemonMsg::Hello {
                client_pid: 9420,
                win_session_id: 1,
                activate_flags: 0x02,
            },
            TsfToDaemonMsg::Focus {
                has_focus: true,
                is_secure: false,
                caret_rect: CaretScreenRect {
                    left: 420,
                    top: 610,
                    right: 422,
                    bottom: 632,
                },
            },
            TsfToDaemonMsg::KeyEvent {
                vk: 0x5A,
                modifiers: MOD_CTRL,
                is_down: true,
            },
            TsfToDaemonMsg::Surrounding {
                before: "fn main() { let x = ".to_owned(),
                selected: "old_val".to_owned(),
                after: "; } // 中文 🚀".to_owned(),
            },
            TsfToDaemonMsg::ObserveEdit {
                edited_surrounding: "We switched to VoxFlow ncnn Vulkan today.".to_owned(),
            },
            TsfToDaemonMsg::CommitAck {
                vox_session_id: 77,
                ok: true,
            },
        ];

        let mut wire = Vec::new();
        for msg in &inbound_cases {
            encode_tsf_to_daemon(&mut wire, msg).expect("encode TsfToDaemonMsg");
        }
        let mut reader = Cursor::new(wire);
        for expected in &inbound_cases {
            let decoded = decode_tsf_to_daemon(&mut reader).expect("decode TsfToDaemonMsg");
            assert_eq!(&decoded, expected);
        }

        let outbound_cases = vec![
            DaemonToTsfMsg::SetPreedit {
                vox_session_id: 101,
                text: "用 ncnn 跑 Vulkan 🚀".to_owned(),
            },
            DaemonToTsfMsg::ClearPreedit {
                vox_session_id: 101,
            },
            DaemonToTsfMsg::CommitText {
                vox_session_id: 101,
                replace_selection: true,
                text: "Send it tomorrow at 4:00 PM.".to_owned(),
            },
            DaemonToTsfMsg::ReplaceLastCommit {
                vox_session_id: 101,
                old_text: "Send it tomorrow at 4:00 PM.".to_owned(),
                new_text: "send it tomorrow at 3 wait no 4pm".to_owned(),
            },
            DaemonToTsfMsg::Ping {
                timestamp_ms: 123_456_789,
            },
        ];

        let mut out_wire = Vec::new();
        for msg in &outbound_cases {
            encode_daemon_to_tsf(&mut out_wire, msg).expect("encode DaemonToTsfMsg");
        }
        let mut out_reader = Cursor::new(out_wire);
        for expected in &outbound_cases {
            let decoded = decode_daemon_to_tsf(&mut out_reader).expect("decode DaemonToTsfMsg");
            assert_eq!(&decoded, expected);
        }

        let mut bad_magic = [0_u8; IPC_HEADER_BYTES];
        bad_magic[0..4].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        bad_magic[4] = 1;
        assert_eq!(
            decode_tsf_to_daemon(&mut Cursor::new(bad_magic)),
            Err(IpcCodecError::BadMagic(0xDEAD_BEEF))
        );

        let mut oversized = [0_u8; IPC_HEADER_BYTES];
        oversized[0..4].copy_from_slice(&0x5354_4656u32.to_le_bytes());
        oversized[4] = 1;
        oversized[5] = 0x01;
        oversized[8..12].copy_from_slice(&(100_000_u32).to_le_bytes());
        assert_eq!(
            decode_tsf_to_daemon(&mut Cursor::new(oversized)),
            Err(IpcCodecError::PayloadTooLarge(100_000))
        );
    }

    #[test]
    fn win32_tokens_premultiplied_argb_math_and_capsule_renderer_invariants() {
        let tokens = Win32Tokens::load_embedded();
        assert_eq!(tokens.platform, "windows-win32-direct2d-tsf");
        assert_eq!(tokens.window_contract.mouse_activate_response, "MA_NOACTIVATE");
        assert_eq!(tokens.window_contract.dwm_system_backdrop_value, 3);
        assert_eq!(tokens.window_contract.dwm_corner_preference_value, 2);
        assert_eq!(tokens.geometry_dip.compact_width, 176);
        assert_eq!(tokens.geometry_dip.compact_height, 40);
        assert_eq!(tokens.geometry_dip.latched_width, 212);
        assert_eq!(tokens.geometry_dip.stream_width, 380);
        assert_eq!(tokens.geometry_dip.stream_height, 88);
        assert_eq!(tokens.geometry_dip.waveform_bar_count, 9);

        let dark_pal = tokens.resolve_palette(false, false);
        assert_eq!(dark_pal.surface_hud.a(), 194);
        assert!(dark_pal.surface_hud.r_pm() <= dark_pal.surface_hud.a());
        assert!(dark_pal.surface_hud.g_pm() <= dark_pal.surface_hud.a());
        assert!(dark_pal.surface_hud.b_pm() <= dark_pal.surface_hud.a());

        let dark_opaque = tokens.resolve_palette(false, true);
        assert_eq!(dark_opaque.surface_hud.a(), 255);
        assert_eq!(dark_opaque.surface_hud.r_pm(), 27);
        assert_eq!(dark_opaque.surface_hud.g_pm(), 29);
        assert_eq!(dark_opaque.surface_hud.b_pm(), 34);

        let blended = dark_pal
            .signal_rec_soft
            .blend_over(dark_pal.surface_hud);
        assert!(blended.a() >= dark_pal.surface_hud.a());
        assert!(blended.r_pm() <= blended.a());
        assert!(blended.g_pm() <= blended.a());
        assert!(blended.b_pm() <= blended.a());
        assert_eq!(PremulArgb32::TRANSPARENT.blend_over(dark_pal.signal_ok), dark_pal.signal_ok);

        assert_eq!(dip_to_px(176, 96, 1.0), 176);
        assert_eq!(dip_to_px(40, 144, 1.0), 60);
        assert_eq!(dip_to_px(176, 192, 1.25), 440);

        let mut surrounding = SurroundingContext::default();
        surrounding.is_secure_field = true;
        surrounding.supports_inline_preedit = false;
        let state = VoxSessionState::Capturing {
            id: SessionId::INITIAL,
            mode: TriggerMode::PushToTalk,
            started_at: Millis::new(1_000),
            speech_detected: true,
            context: AppContextProfile::CodeIde {
                language_hint: Some("rust".to_owned()),
            },
            surrounding,
            rms_db: Decibels::try_new(-18.0).unwrap(),
            partial_raw: "fn encode_utf16_surrogates() -> Vec<u16>".to_owned(),
        };
        let vm = HudViewModel::project(&state, Millis::new(10_000), None, true);
        assert!(!vm.can_take_focus);
        assert_eq!(vm.geometry, HudCapsuleGeometry::GhostStream380x88);
        assert_eq!(vm.signal, HudSignalKind::RecordingVermilion);
        assert!(vm.secure_lock);

        let canvas = render_capsule_frame(&vm, &tokens, 96, 1.0, false, false);
        assert_eq!(canvas.width, 380);
        assert_eq!(canvas.height, 88);
        assert_eq!(canvas.pixel_at(0, 0).a(), 0, "squircle outer corner must be transparent");
        assert!(
            canvas.pixel_at(190, 20).a() > 180,
            "squircle interior must carry premultiplied translucent surface alpha"
        );

        let tray_px = render_tray_icon_32x32(HudSignalKind::RecordingVermilion, false, &tokens);
        assert_eq!(tray_px.len(), 32 * 32);
        assert!(tray_px.iter().any(|&p| (p >> 24) > 200));
    }

    #[test]
    fn windows_trigger_tracker_and_exe_context_classification_work() {
        let mut tracker = TriggerGestureTracker::new();
        assert_eq!(
            tracker.on_key_transition(VK_CODE_RMENU, true, Millis::new(100), false, false),
            Some(TriggerAction::TriggerDown {
                at: Millis::new(100)
            })
        );
        assert_eq!(
            tracker.on_key_transition(VK_CODE_RMENU, true, Millis::new(130), true, false),
            None,
            "OS key auto-repeat must be suppressed"
        );
        assert_eq!(
            tracker.on_key_transition(VK_CODE_RMENU, false, Millis::new(220), true, false),
            Some(TriggerAction::TriggerUp {
                at: Millis::new(220)
            })
        );
        assert_eq!(
            tracker.on_key_transition(VK_CODE_RMENU, true, Millis::new(410), true, true),
            Some(TriggerAction::DoubleTapHandsFree {
                at: Millis::new(410)
            }),
            "second tap within 300ms must latch HandsFreeLocked"
        );
        assert_eq!(
            tracker.on_key_transition(VK_CODE_ESCAPE, true, Millis::new(450), true, true),
            Some(TriggerAction::CancelEscape {
                at: Millis::new(450)
            })
        );

        assert_eq!(
            tracker.on_key_transition(VK_CODE_LCTRL, true, Millis::new(900), false, false),
            None
        );
        assert_eq!(
            tracker.on_key_transition(VK_CODE_LWIN, true, Millis::new(910), false, false),
            Some(TriggerAction::TriggerDown {
                at: Millis::new(910)
            })
        );

        let ctx = SurroundingContext::default();
        let vscode = build_windows_signals(
            r"C:\Users\dev\AppData\Local\Programs\Microsoft VS Code\Code.exe",
            "main.rs - voxflow - Visual Studio Code",
            "Chrome_WidgetWin_1",
            false,
        );
        assert_eq!(
            classify_context(&vscode, &ctx),
            AppContextProfile::CodeIde {
                language_hint: Some("rust".to_owned())
            }
        );

        let wt = build_windows_signals(
            r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal\WindowsTerminal.exe",
            "PowerShell",
            "CASCADIA_HOSTING_WINDOW_CLASS",
            false,
        );
        assert_eq!(classify_context(&wt, &ctx), AppContextProfile::TerminalCli);

        let outlook = build_windows_signals(
            r"C:\Program Files\Microsoft Office\root\Office16\OUTLOOK.EXE",
            "Inbox - Outlook",
            "rctrl_renwnd32",
            false,
        );
        assert_eq!(classify_context(&outlook, &ctx), AppContextProfile::Email);
    }

    #[test]
    fn daemon_status_and_real_ncnn_wav_transcribe_pipeline() {
        let status = crate::daemon_win32::probe_windows_status_report(1)
            .expect("probe_windows_status_report must succeed");
        assert_eq!(status.tsf_named_pipe, r"\\.\pipe\VoxFlowTSF_1");

        let en_wav = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../models/sense-voice-int8/test_wavs/en.wav");
        if en_wav.exists() {
            let mut pcm = voxflow_audio::read_wav_16khz_mono(&en_wav)
                .expect("read_wav_16khz_mono must decode en.wav");
            assert!(pcm.len() > 16_000);
            let mut chain =
                voxflow_audio::VoxtConditioningChain::new(voxflow_types::SampleRateHz::PCM_16KHZ);
            let db = chain.process_in_place(&mut pcm[..16_000]);
            assert!(db.as_f32().is_finite());

            if !cfg!(debug_assertions) && status.models_discovered {
                let report =
                    crate::daemon_win32::transcribe_and_polish_wav_file(&en_wav, "Code.exe")
                        .expect("real ncnn WAV transcription + FastPolish must succeed");
                assert!(!report.polished_text.trim().is_empty());
            }
        }
    }
}
