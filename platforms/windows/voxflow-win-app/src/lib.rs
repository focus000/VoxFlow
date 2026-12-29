//! Native Windows 10/11 Zero-Config Voice Input Method runtime, non-activating Acrylic capsule
//! renderer, UTF-16 surrogate-pair `SendInput` encoder, `WM_RENDERFORMAT` delayed-render clipboard
//! transaction guard, TSF Named Pipe framing protocol, and `win32-tokens.json` premultiplied ARGB
//! color pipeline.

pub mod ble_winrt;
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

    mod bean_win_tests {
        use std::path::PathBuf;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::{Arc, Mutex};

        use voxflow_bean::{
            additive_checksum, aes_256_ctr_apply, audio_slice_iv, derive_hkdf_key,
            encode_delete_file, encode_file_list, encode_get_device_info,
            encode_start_file_transfer, BeanController, BeanPairingStore, BeanTransportCmd,
            P256KeyPair, D3200_NOTIFY_CHAR_UUID, D3200_SERVICE_UUID, D3200_WRITE_CHAR_UUID,
            FILE_WIRE_SIZE_IN_PROGRESS, RX_MAGIC,
        };
        use voxflow_core::VoxOrchestrator;
        use voxflow_types::{
            BeanBindingCredentials, BeanMac, BeanPhaseTag, InjectionOutcome, LexiconEntry, Millis,
            RawTranscript, SampleRateHz, SpeechEngine, TextInjector, VoxResult,
        };

        use crate::ble_winrt::{
            bean_mac_to_bt_address_u64, format_bt_address_u64, parse_bt_address_u64,
            resolve_connect_addresses_u64, MockWinBleTransport, WinBleEvent, WinrtGuid,
        };
        use crate::daemon_win32::BeanDaemonCoordinator;
        use crate::tray_win32::{
            build_tray_menu_entries, TrayAction, TrayBeanMenuState, TrayMenuEntry,
            TRAY_CMD_IMPORT_BEAN_KEY, TRAY_CMD_PAIR_OR_UNPAIR_BEAN, TRAY_CMD_QUIT,
            TRAY_CMD_SHOW_SUMMARY, TRAY_CMD_TOGGLE_BEAN_HOT_MIC, TRAY_CMD_TOGGLE_HANDS_FREE,
        };

        const REAL_0488_INFO_RECORDING_FALSE_HEX: &str = concat!(
            "09FF00000101014B00",
            "01090130342E383833323030303037663164336539663466",
            "00F1A3030070A30300312E322E3207212121212121320001",
            "00000030332E303601000000000000000021"
        );

        const REAL_0488_FILE_LIST_92B_HEX: &str = concat!(
            "09FF0000011B0E5C00",
            "0600",
            "9690746775997467A4A72200",
            "0AA0776731A07767A4970000",
            "174C7A67674C7A6754FB0000",
            "A14C7A67CC4C7A676C9D0000",
            "344D7A67354D7A67A4060000",
            "544D7A67DF4F7A67D8EB0900",
            "0000000000000000",
            "20"
        );

        const REAL_0488_OPUS_FRAME_HEX: &str = concat!(
            "bc8969551dfbfc0e91c70d123c75e36ca7ca01d7a25152ea21b963e663f3fa4e",
            "abcb21a6b16c4592bad85620995e55437f8f6b2bc6c1cdd60b77e85c5eae846d",
            "e3585a664fa86144290ed9ee9978ff6c4c637b108ee6b5e017f94a01715731d1",
            "f291ee86d07cec90bf115d8b009cc79214592bc61f864df06fe99d66e23427d4",
            "cd6ff47197e78b0586a3c876fd475eac5cf33959121bedba0696b055f77f81cf"
        );

        static WIN_BEAN_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

        fn temp_win_bean_dir() -> PathBuf {
            let seq = WIN_BEAN_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "voxflow_win_bean_test_{}_{}",
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn decode_hex(hex: &str) -> Vec<u8> {
            let clean: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
            assert_eq!(clean.len() % 2, 0);
            let mut out = Vec::with_capacity(clean.len() / 2);
            for pair in clean.chunks_exact(2) {
                let s = core::str::from_utf8(pair).unwrap();
                out.push(u8::from_str_radix(s, 16).unwrap());
            }
            out
        }

        fn build_rx_frame(status: u8, cmd_type: u8, cmd_id: u8, payload: &[u8]) -> Vec<u8> {
            let total = 10 + payload.len();
            let mut raw = Vec::with_capacity(total);
            raw.extend_from_slice(&RX_MAGIC);
            raw.push(status);
            raw.push(cmd_type);
            raw.push(cmd_id);
            raw.extend_from_slice(&(total as u16).to_le_bytes());
            raw.extend_from_slice(payload);
            raw.push(additive_checksum(&raw));
            raw
        }

        struct CountingBeanSpeechEngine {
            samples_seen: usize,
        }

        impl SpeechEngine for CountingBeanSpeechEngine {
            fn set_hotwords(&mut self, _entries: &[LexiconEntry]) -> VoxResult<()> {
                Ok(())
            }

            fn reset_stream(&mut self) -> VoxResult<()> {
                self.samples_seen = 0;
                Ok(())
            }

            fn push_audio(
                &mut self,
                pcm_f32: &[f32],
                sample_rate: SampleRateHz,
            ) -> VoxResult<Option<RawTranscript>> {
                assert_eq!(sample_rate, SampleRateHz::PCM_16KHZ);
                self.samples_seen += pcm_f32.len();
                Ok(Some(RawTranscript::from_plain_text(
                    format!("bean live {}", self.samples_seen),
                    false,
                )))
            }

            fn finish_utterance(&mut self) -> VoxResult<RawTranscript> {
                Ok(RawTranscript::from_plain_text(
                    format!("bean committed {} samples", self.samples_seen),
                    true,
                ))
            }
        }

        struct RecordingTextInjector {
            commits: Arc<Mutex<Vec<String>>>,
        }

        impl TextInjector for RecordingTextInjector {
            fn update_preedit(&mut self, _text: &str) -> VoxResult<()> {
                Ok(())
            }

            fn clear_preedit(&mut self) -> VoxResult<()> {
                Ok(())
            }

            fn commit_text(
                &mut self,
                text: &str,
                _replace_selection: bool,
            ) -> VoxResult<InjectionOutcome> {
                self.commits.lock().unwrap().push(text.to_owned());
                Ok(InjectionOutcome::CommittedNativeIme)
            }
        }

        #[test]
        fn winrt_guid_uuidv5_and_bt_address_helpers_match_microsoft_spec() {
            let async_bool = WinrtGuid::compute_winrt_pinterface_iid(
                "pinterface({9fc2b0bb-e446-44e2-aa61-9cab8f636af2};b1)",
            );
            assert_eq!(
                async_bool.to_hyphenated_lower(),
                "cdb5efb3-5788-509d-9be1-71ccb8a3362a"
            );

            let completed_bool = WinrtGuid::compute_winrt_pinterface_iid(
                "pinterface({fcdcf02c-e5d8-4478-915a-4d90b74b83a5};b1)",
            );
            assert_eq!(
                completed_bool.to_hyphenated_lower(),
                "c1d3d1a2-ae17-5a5f-b5a2-bdcc8844889a"
            );

            let event_inspectable = WinrtGuid::compute_winrt_pinterface_iid(
                "pinterface({9de1c535-6ae1-11e0-84e1-18a905bcc53f};cinterface(IInspectable))",
            );
            assert_eq!(
                event_inspectable.to_hyphenated_lower(),
                "c50898f6-c536-5f47-8583-8b2c2438a13b"
            );

            for uuid_str in [
                D3200_SERVICE_UUID,
                D3200_WRITE_CHAR_UUID,
                D3200_NOTIFY_CHAR_UUID,
            ] {
                let parsed = WinrtGuid::parse_uuid_str(uuid_str).expect("valid D3200 UUID");
                assert_eq!(parsed.to_hyphenated_lower(), uuid_str);
            }

            let mac = BeanMac::parse_colon_hex("00:7F:1D:3E:9F:4F").unwrap();
            let addr = bean_mac_to_bt_address_u64(mac);
            assert_eq!(addr, 0x0000_007F_1D3E_9F4F);
            assert_eq!(format_bt_address_u64(addr), "00:7F:1D:3E:9F:4F");
            assert_eq!(parse_bt_address_u64("00:7F:1D:3E:9F:4F"), Some(addr));
            assert_eq!(parse_bt_address_u64("007f1d3e9f4f"), Some(addr));

            let rpa_candidates = resolve_connect_addresses_u64(mac, Some("5A:11:22:33:44:55"));
            assert_eq!(
                rpa_candidates,
                vec![0x0000_5A11_2233_4455, 0x0000_007F_1D3E_9F4F]
            );
            let same_candidates = resolve_connect_addresses_u64(mac, Some("00:7F:1D:3E:9F:4F"));
            assert_eq!(same_candidates, vec![0x0000_007F_1D3E_9F4F]);
        }

        #[test]
        fn tray_menu_renders_all_bean_phases_and_maps_command_ids() {
            assert_eq!(
                TrayAction::from_menu_id(TRAY_CMD_TOGGLE_HANDS_FREE),
                Some(TrayAction::ToggleHandsFree)
            );
            assert_eq!(
                TrayAction::from_menu_id(TRAY_CMD_SHOW_SUMMARY),
                Some(TrayAction::ShowSummaryToast)
            );
            assert_eq!(
                TrayAction::from_menu_id(TRAY_CMD_PAIR_OR_UNPAIR_BEAN),
                Some(TrayAction::PairOrUnpairBean)
            );
            assert_eq!(
                TrayAction::from_menu_id(TRAY_CMD_TOGGLE_BEAN_HOT_MIC),
                Some(TrayAction::ToggleBeanHotMic)
            );
            assert_eq!(
                TrayAction::from_menu_id(TRAY_CMD_IMPORT_BEAN_KEY),
                Some(TrayAction::ImportBeanKeyFromClipboard)
            );
            assert_eq!(
                TrayAction::from_menu_id(TRAY_CMD_QUIT),
                Some(TrayAction::Quit)
            );
            assert_eq!(TrayAction::from_menu_id(0), None);
            assert_eq!(TrayAction::from_menu_id(9999), None);

            let unpaired_entries = build_tray_menu_entries(
                false,
                3,
                12,
                &TrayBeanMenuState {
                    phase: BeanPhaseTag::Unpaired,
                    battery_pct: None,
                    case_battery_pct: None,
                    hot_mic_standby: false,
                    status_line: "Not paired",
                },
            );
            assert!(unpaired_entries.contains(&TrayMenuEntry::Item {
                id: TRAY_CMD_PAIR_OR_UNPAIR_BEAN,
                label: "Pair Anker Recording Bean".to_owned(),
                checked: false,
                enabled: true,
            }));

            let awaiting_case = build_tray_menu_entries(
                false,
                0,
                0,
                &TrayBeanMenuState {
                    phase: BeanPhaseTag::AwaitingCaseButton,
                    battery_pct: Some(90),
                    case_battery_pct: Some(80),
                    hot_mic_standby: false,
                    status_line: "Press the Soundcore Work case button to confirm pairing",
                },
            );
            assert!(awaiting_case.contains(&TrayMenuEntry::Item {
                id: 0,
                label: "Press the Soundcore Work case button to confirm pairing".to_owned(),
                checked: false,
                enabled: false,
            }));
            assert!(awaiting_case.contains(&TrayMenuEntry::Item {
                id: TRAY_CMD_PAIR_OR_UNPAIR_BEAN,
                label: "Cancel Bean Pairing".to_owned(),
                checked: false,
                enabled: true,
            }));

            let connected_entries = build_tray_menu_entries(
                true,
                5,
                9,
                &TrayBeanMenuState {
                    phase: BeanPhaseTag::ReadyIdle,
                    battery_pct: Some(100),
                    case_battery_pct: None,
                    hot_mic_standby: true,
                    status_line: "Soundcore Work ready",
                },
            );
            assert!(connected_entries.contains(&TrayMenuEntry::Item {
                id: TRAY_CMD_PAIR_OR_UNPAIR_BEAN,
                label: "Anker Bean (100%) - Unpair".to_owned(),
                checked: false,
                enabled: true,
            }));
            assert!(connected_entries.contains(&TrayMenuEntry::Item {
                id: TRAY_CMD_TOGGLE_BEAN_HOT_MIC,
                label: "Anker Bean Clamshell Hot-Mic".to_owned(),
                checked: true,
                enabled: true,
            }));

            let locked_entries = build_tray_menu_entries(
                false,
                1,
                1,
                &TrayBeanMenuState {
                    phase: BeanPhaseTag::AuthLocked,
                    battery_pct: Some(70),
                    case_battery_pct: None,
                    hot_mic_standby: false,
                    status_line: "Soundcore Work is bound to another app",
                },
            );
            assert!(locked_entries.contains(&TrayMenuEntry::Item {
                id: TRAY_CMD_IMPORT_BEAN_KEY,
                label: "Import Bean Key JSON from Clipboard".to_owned(),
                checked: false,
                enabled: true,
            }));
            assert!(locked_entries.contains(&TrayMenuEntry::Item {
                id: TRAY_CMD_PAIR_OR_UNPAIR_BEAN,
                label: "Unpair Anker Recording Bean".to_owned(),
                checked: false,
                enabled: true,
            }));
        }

        #[test]
        fn bean_daemon_coordinator_pairs_streams_button_commits_and_falls_back_in_0ms() {
            let dir = temp_win_bean_dir();
            let store = BeanPairingStore::in_dir(&dir).with_external_auth_paths(Vec::new());
            let ctrl = BeanController::try_new(store.clone()).unwrap();
            let mut runtime = BeanDaemonCoordinator::new(ctrl, MockWinBleTransport::new());

            let commits = Arc::new(Mutex::new(Vec::new()));
            let mut orch = VoxOrchestrator::builder()
                .speech_engine(Box::new(CountingBeanSpeechEngine { samples_seen: 0 }))
                .text_injector(Box::new(RecordingTextInjector {
                    commits: Arc::clone(&commits),
                }))
                .build();

            let idle_tick = runtime.tick(&mut orch, false, Millis::new(500));
            assert_eq!(idle_tick.outcome.phase, BeanPhaseTag::Unpaired);
            assert!(!idle_tick.bypass_local_wasapi);
            assert_eq!(idle_tick.balloon_notice, None);

            let search_notice = runtime
                .handle_pair_or_unpair_action(Millis::new(1_000))
                .unwrap();
            assert!(search_notice.is_some());
            assert_eq!(
                runtime.transport_mut().drain_sent_cmds(),
                vec![BeanTransportCmd::StartScan]
            );

            let mfr = [0x00, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F, 0x11, 0x00];
            runtime.transport_mut().push_event(WinBleEvent::Discovered {
                peripheral_id: "5A:11:22:33:44:55".to_owned(),
                local_name: Some("Anker soundcore Work".to_owned()),
                rssi: -34,
                service_matched: true,
                manufacturer_bytes: mfr.to_vec(),
            });
            let _ = runtime.tick(&mut orch, false, Millis::new(1_100));
            let connect_tick = runtime.tick(&mut orch, false, Millis::new(1_450));
            assert_eq!(connect_tick.outcome.phase, BeanPhaseTag::Connecting);
            assert!(!connect_tick.bypass_local_wasapi);
            assert_eq!(
                runtime.transport_mut().drain_sent_cmds(),
                vec![
                    BeanTransportCmd::StopScan,
                    BeanTransportCmd::Connect {
                        mac: BeanMac::parse_colon_hex("00:7F:1D:3E:9F:4F").unwrap(),
                        peripheral_hint: Some("5A:11:22:33:44:55".to_owned()),
                    },
                ]
            );

            runtime.transport_mut().push_event(WinBleEvent::Connected {
                peripheral_id: "5A:11:22:33:44:55".to_owned(),
                max_write_len: 20,
            });
            runtime
                .transport_mut()
                .push_event(WinBleEvent::MtuUpdated { max_write_len: 244 });
            let hs_tick = runtime.tick(&mut orch, false, Millis::new(1_500));
            assert_eq!(hs_tick.outcome.phase, BeanPhaseTag::Handshaking);
            assert_eq!(
                runtime.transport_mut().drain_sent_cmds(),
                vec![BeanTransportCmd::WriteGatt {
                    data: encode_get_device_info(),
                }]
            );

            runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                data: decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            });
            let _ = runtime.tick(&mut orch, false, Millis::new(1_540));
            let ecdh_cmds = runtime.transport_mut().drain_sent_cmds();
            assert_eq!(ecdh_cmds.len(), 1);
            let BeanTransportCmd::WriteGatt { data: ecdh_tx } = &ecdh_cmds[0] else {
                panic!("expected 2E/01 ECDH WriteGatt");
            };
            assert_eq!((ecdh_tx[5], ecdh_tx[6]), (0x2E, 0x01));

            let mut dev_scalar = [0_u8; 32];
            dev_scalar[31] = 0x07;
            let dev_kp = P256KeyPair::from_secret_bytes(&dev_scalar).unwrap();
            let dev_pub = dev_kp.public_key_bytes();
            let shared_32 = *dev_kp.diffie_hellman_raw(&ecdh_tx[9..74]).unwrap();
            let session_key = derive_hkdf_key(&shared_32);

            let mut hs_reply = Vec::with_capacity(97);
            hs_reply.extend_from_slice(&dev_pub);
            hs_reply.extend_from_slice(&shared_32);
            runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                data: build_rx_frame(0x01, 0x2E, 0x01, &hs_reply),
            });
            let _ = runtime.tick(&mut orch, false, Millis::new(1_580));
            assert_eq!(
                runtime.transport_mut().drain_sent_cmds(),
                vec![BeanTransportCmd::WriteGatt {
                    data: encode_file_list(0, true),
                }]
            );

            runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                data: decode_hex(REAL_0488_FILE_LIST_92B_HEX),
            });
            let ready_tick = runtime.tick(&mut orch, false, Millis::new(1_620));
            assert_eq!(ready_tick.outcome.phase, BeanPhaseTag::ReadyIdle);
            assert!(ready_tick.bypass_local_wasapi);
            let ready_notice = ready_tick
                .balloon_notice
                .expect("must emit ReadyIdle balloon notice");
            assert_eq!(ready_notice.title, "Anker Recording Bean Ready");
            assert!(ready_notice.body.contains("100%"));

            let steady_tick = runtime.tick(&mut orch, false, Millis::new(1_640));
            assert_eq!(steady_tick.balloon_notice, None);

            let file_id: u32 = 1_736_100_500;
            runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                data: build_rx_frame(0x01, 0x1A, 0x06, &file_id.to_le_bytes()),
            });
            let btn_start_tick = runtime.tick(&mut orch, false, Millis::new(2_000));
            assert!(btn_start_tick.outcome.button_start_requested);
            assert!(orch.is_mic_active());
            assert!(btn_start_tick.bypass_local_wasapi);
            assert_eq!(
                runtime.transport_mut().drain_sent_cmds(),
                vec![BeanTransportCmd::WriteGatt {
                    data: encode_start_file_transfer(file_id, 0, true),
                }]
            );

            let file_key = [0x33_u8; 32];
            let file_nonce = [0x77_u8; 16];
            let session_nonce = [0x42_u8; 16];
            let mut plain_wrap = Vec::with_capacity(46);
            plain_wrap.extend_from_slice(b"soundcored3200");
            plain_wrap.extend_from_slice(&file_key);
            let wrapped = aes_256_ctr_apply(&session_key, &session_nonce, &plain_wrap);
            let mut head_payload = Vec::with_capacity(87);
            head_payload.extend_from_slice(&file_id.to_le_bytes());
            head_payload.extend_from_slice(&FILE_WIRE_SIZE_IN_PROGRESS.to_le_bytes());
            head_payload.extend_from_slice(&file_nonce);
            head_payload.extend_from_slice(&wrapped);
            head_payload.extend_from_slice(&session_nonce);
            head_payload.push(0x00);

            runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                data: build_rx_frame(0x01, 0x1A, 0x07, &head_payload),
            });

            let opus_160 = decode_hex(REAL_0488_OPUS_FRAME_HEX);
            for seq in 0..3_u32 {
                let iv = audio_slice_iv(&file_nonce, seq).unwrap();
                let ct = aes_256_ctr_apply(&file_key, &iv, &opus_160);
                let mut slice_unit = Vec::with_capacity(166);
                slice_unit.extend_from_slice(&seq.to_le_bytes());
                slice_unit.push(0);
                slice_unit.extend_from_slice(&ct);
                slice_unit.push(0);
                runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                    data: build_rx_frame(0x01, 0x1A, 0x08, &slice_unit),
                });
            }

            let mic_on = orch.is_mic_active();
            let stream_tick = runtime.tick(&mut orch, mic_on, Millis::new(2_080));
            assert_eq!(stream_tick.outcome.phase, BeanPhaseTag::StreamingLive);
            assert!(stream_tick.bypass_local_wasapi);

            runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                data: build_rx_frame(0x01, 0x18, 0x82, &[0x00]),
            });
            let mic_on = orch.is_mic_active();
            let drain_tick = runtime.tick(&mut orch, mic_on, Millis::new(3_000));
            assert_eq!(drain_tick.outcome.phase, BeanPhaseTag::DrainingTail);

            let mic_on = orch.is_mic_active();
            let commit_tick = runtime.tick(&mut orch, mic_on, Millis::new(3_390));
            assert_eq!(commit_tick.outcome.phase, BeanPhaseTag::ReadyIdle);
            assert!(commit_tick.outcome.button_commit_requested);
            assert_eq!(
                commit_tick.balloon_notice, None,
                "returning to ReadyIdle after dictation must not spam a duplicate balloon notice"
            );
            assert_eq!(
                commits.lock().unwrap().as_slice(),
                &["bean committed 960 samples".to_owned()]
            );

            let _ = runtime.tick(&mut orch, false, Millis::new(4_650));
            assert_eq!(
                runtime.transport_mut().drain_sent_cmds(),
                vec![BeanTransportCmd::WriteGatt {
                    data: encode_delete_file(file_id),
                }]
            );

            let _ = orch.trigger_down_auto(Millis::new(5_000));
            assert!(orch.is_mic_active());
            let _ = runtime.tick(&mut orch, true, Millis::new(5_010));
            let _ = runtime.transport_mut().drain_sent_cmds();

            runtime.transport_mut().push_event(WinBleEvent::Disconnected);
            let drop_tick = runtime.tick(&mut orch, true, Millis::new(5_020));
            assert!(drop_tick.outcome.stream_lost);
            assert!(
                !drop_tick.bypass_local_wasapi,
                "must fall back instantaneously at t = 0 ms to WASAPI on disconnect"
            );

            let _ = runtime.handle_pair_or_unpair_action(Millis::new(5_100)).unwrap();
            assert_eq!(runtime.controller().phase_tag(), BeanPhaseTag::Unpaired);
            assert!(store.load().unwrap().is_none());
        }

        #[test]
        fn bean_daemon_coordinator_surfaces_case_button_and_auth_locked_clipboard_import() {
            let dir = temp_win_bean_dir();
            let store = BeanPairingStore::in_dir(&dir).with_external_auth_paths(Vec::new());
            let ctrl = BeanController::try_new(store).unwrap();
            let mut runtime = BeanDaemonCoordinator::new(ctrl, MockWinBleTransport::new());
            let mut orch = VoxOrchestrator::default();

            runtime.transport_mut().push_event(WinBleEvent::Connected {
                peripheral_id: "00:7F:1D:3E:9F:4F".to_owned(),
                max_write_len: 244,
            });
            let _ = runtime.tick(&mut orch, false, Millis::new(1_000));
            let _ = runtime.transport_mut().drain_sent_cmds();

            runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                data: decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            });
            let _ = runtime.tick(&mut orch, false, Millis::new(1_020));
            let hs_cmds = runtime.transport_mut().drain_sent_cmds();
            let BeanTransportCmd::WriteGatt { data: hs_tx } = &hs_cmds[0] else {
                panic!("expected 2E/01 WriteGatt");
            };

            let mut dev_scalar = [0_u8; 32];
            dev_scalar[31] = 0x07;
            let dev_kp = P256KeyPair::from_secret_bytes(&dev_scalar).unwrap();
            let dev_pub = dev_kp.public_key_bytes();
            let shared_32 = *dev_kp.diffie_hellman_raw(&hs_tx[9..74]).unwrap();
            let hs_rx = [dev_pub.as_slice(), shared_32.as_slice()].concat();

            runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                data: build_rx_frame(0x01, 0x2E, 0x01, &hs_rx),
            });
            let _ = runtime.tick(&mut orch, false, Millis::new(1_040));
            let _ = runtime.transport_mut().drain_sent_cmds();

            runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                data: build_rx_frame(0x01, 0x1B, 0x0E, &[0xFE]),
            });
            let case_tick = runtime.tick(&mut orch, false, Millis::new(1_050));
            assert_eq!(case_tick.outcome.phase, BeanPhaseTag::AwaitingCaseButton);
            let case_notice = case_tick
                .balloon_notice
                .expect("must emit AwaitingCaseButton balloon notice");
            assert_eq!(case_notice.title, "Confirm Anker Bean Pairing");
            let _ = runtime.transport_mut().drain_sent_cmds();

            runtime.transport_mut().push_event(WinBleEvent::GattNotify {
                data: build_rx_frame(0x00, 0x0B, 0x87, &[]),
            });
            let locked_tick = runtime.tick(&mut orch, false, Millis::new(1_060));
            assert_eq!(locked_tick.outcome.phase, BeanPhaseTag::AuthLocked);
            assert!(!locked_tick.bypass_local_wasapi);
            let locked_notice = locked_tick
                .balloon_notice
                .expect("must emit AuthLocked balloon notice");
            assert_eq!(locked_notice.title, "Anker Bean Locked");

            let imported_creds = BeanBindingCredentials::from_key_bytes(
                "win32-test-account".to_owned(),
                &[0x55_u8; 32],
                None,
            )
            .unwrap();
            let json_clip = serde_json::to_string(&imported_creds).unwrap();
            runtime
                .handle_import_credentials_json(&json_clip, Millis::new(1_100))
                .unwrap();
            assert_eq!(runtime.controller().phase_tag(), BeanPhaseTag::Handshaking);
            assert_eq!(
                runtime.transport_mut().drain_sent_cmds(),
                vec![BeanTransportCmd::WriteGatt {
                    data: encode_get_device_info(),
                }]
            );
        }
    }
}
