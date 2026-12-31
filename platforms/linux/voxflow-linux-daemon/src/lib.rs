//! Linux Zero-Config Voice Input Method Daemon (`voxflow-linux-daemon`).
//!
//! Wires `voxflow-hw`, `voxflow-audio`, `voxflow-asr` (`ncnn` Silero VAD + non-streaming
//! `SenseVoiceSmall-INT8` / `Qwen3-ASR`), `voxflow-ctx`, `voxflow-dict`, `voxflow-polish` (`FastPolishEngine`),
//! `voxflow-bean` (Anker Soundcore Work `D3200` BLE GATT + Opus DSP), and `voxflow-core`
//! (`VoxOrchestrator`) behind a Unix domain socket IPC server for `fcitx5-voxflow` and
//! `ibus-voxflow`, paired with a non-activating Wayland `wlr-layer-shell` / X11 click-through
//! floating capsule HUD, `org.kde.StatusNotifierItem` tray, and BlueZ `org.bluez` `GDBus` adapter.

pub mod bluez_bean;
pub mod debug_inspector;
pub mod fallback;
pub mod ipc;
pub mod platform_bridge;
pub mod runtime;

#[cfg(test)]
mod tests {
    use std::io::BufReader;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use voxflow_bean::{
        additive_checksum, aes_256_ctr_apply, audio_slice_iv, derive_hkdf_key, BeanController,
        BeanPairingStore, P256KeyPair, FILE_WIRE_SIZE_IN_PROGRESS, RX_MAGIC,
    };
    use voxflow_core::{
        AppContextProfile, InjectionOutcome, LexiconEntry, Millis, RawTranscript, SampleRateHz,
        SpeechEngine, SurroundingContext, TextInjector, TriggerMode, VoxOrchestrator, VoxResult,
        VoxSessionState,
    };
    use voxflow_ctx::{FCITX5_CAPABILITY_PASSWORD, IBUS_PURPOSE_PASSWORD};
    use voxflow_dict::UserLexicon;
    use voxflow_types::{BeanMac, BeanPairingRecord, BeanPhaseTag, QwenBackendSelection};

    use crate::fallback::{fnv1a_64, ClipboardRestoreGuard};
    use crate::ipc::{
        encode_binary_request, read_ipc_frame, write_ipc_event, BeanStatusSummary,
        IpcContextPayload, IpcEvent, IpcRequest, WireFraming, ENV_DATA_DIR,
    };
    use crate::platform_bridge::{
        classify_hud_backend, LinuxHudBackend, LinuxTrayAction, VF_LINUX_TRAY_ACTION_NONE,
        VF_LINUX_TRAY_ACTION_PAIR_BEAN, VF_LINUX_TRAY_ACTION_TOGGLE_BEAN_HOT_MIC,
        VF_LINUX_TRAY_ACTION_TOGGLE_DICTATION, VF_LINUX_TRAY_ACTION_UNPAIR_BEAN,
    };
    use crate::runtime::{
        query_local_status, run_daemon, send_cli_bean_action_with_store,
        step_bean_and_orchestrator, transcribe_wav_file, CliBeanAction,
    };

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);
    static ENV_TEST_LOCK: Mutex<()> = Mutex::new(());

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

    fn unique_temp_path(stem: &str, ext: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        PathBuf::from(format!("/tmp/vf-linux-test-{stem}-{pid}-{id}.{ext}"))
    }

    fn unique_temp_dir(stem: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = PathBuf::from(format!("/tmp/vf-linux-test-dir-{stem}-{pid}-{id}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    fn ensure_test_models_dir() -> PathBuf {
        if let Some(env_dir) = std::env::var_os("VOXFLOW_MODELS_DIR") {
            let p = PathBuf::from(env_dir);
            if p.join("sense-voice-int8").is_dir() {
                return p;
            }
        }
        let local_models = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../models");
        if local_models.join("sense-voice-int8").is_dir() {
            std::env::set_var("VOXFLOW_MODELS_DIR", &local_models);
            return local_models;
        }
        if let Ok(out) = Command::new("git")
            .args(["rev-parse", "--git-common-dir"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
        {
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout);
                let git_common = Path::new(raw.trim());
                let resolved_common = if git_common.is_absolute() {
                    git_common.to_path_buf()
                } else {
                    Path::new(env!("CARGO_MANIFEST_DIR")).join(git_common)
                };
                if let Some(repo_root) = resolved_common.parent() {
                    let shared_models = repo_root.join("models");
                    if shared_models.join("sense-voice-int8").is_dir() {
                        std::env::set_var("VOXFLOW_MODELS_DIR", &shared_models);
                        return shared_models;
                    }
                }
            }
        }
        local_models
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

    fn compute_test_ecdh_reply(host_pubkey: &[u8]) -> ([u8; 65], [u8; 32], [u8; 32]) {
        let mut scalar = [0_u8; 32];
        scalar[31] = 0x07;
        let dev_kp = P256KeyPair::from_secret_bytes(&scalar).unwrap();
        let shared = dev_kp.diffie_hellman_raw(host_pubkey).unwrap();
        let mut shared_32 = [0_u8; 32];
        shared_32.copy_from_slice(&*shared);
        let session_key = derive_hkdf_key(&shared_32);
        (dev_kp.public_key_bytes(), shared_32, session_key)
    }

    fn build_encrypted_file_head_rx(
        file_id: u32,
        session_key: &[u8; 32],
        file_key: &[u8; 32],
        file_nonce: &[u8; 16],
    ) -> Vec<u8> {
        let session_nonce = [0x42_u8; 16];
        let mut plain = Vec::with_capacity(46);
        plain.extend_from_slice(b"soundcored3200");
        plain.extend_from_slice(file_key);
        let wrapped = aes_256_ctr_apply(session_key, &session_nonce, &plain);

        let mut payload = Vec::with_capacity(87);
        payload.extend_from_slice(&file_id.to_le_bytes());
        payload.extend_from_slice(&FILE_WIRE_SIZE_IN_PROGRESS.to_le_bytes());
        payload.extend_from_slice(file_nonce);
        payload.extend_from_slice(&wrapped);
        payload.extend_from_slice(&session_nonce);
        payload.push(0x00);
        build_rx_frame(0x01, 0x1A, 0x07, &payload)
    }

    fn build_encrypted_slice_rx(
        sequence: u32,
        flags: u8,
        file_key: &[u8; 32],
        file_nonce: &[u8; 16],
        opus_160: &[u8; 160],
    ) -> Vec<u8> {
        let iv = audio_slice_iv(file_nonce, sequence).unwrap();
        let ciphertext = aes_256_ctr_apply(file_key, &iv, opus_160);
        let mut unit = Vec::with_capacity(166);
        unit.extend_from_slice(&sequence.to_le_bytes());
        unit.push(flags);
        unit.extend_from_slice(&ciphertext);
        unit.push(0x00);
        build_rx_frame(0x01, 0x1A, 0x08, &unit)
    }

    struct MockBeanSpeechEngine {
        samples_seen: usize,
    }

    impl SpeechEngine for MockBeanSpeechEngine {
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
                format!("partial {}", self.samples_seen),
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

    struct RecordingInjector {
        commits: Arc<Mutex<Vec<String>>>,
    }

    impl TextInjector for RecordingInjector {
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
        let req_bean_pair = IpcRequest::BeanPair {
            timestamp_ms: Some(900),
        };
        let req_bean_hot = IpcRequest::BeanSetHotMic {
            enabled: true,
            timestamp_ms: Some(950),
        };
        let req_bean_status = IpcRequest::BeanStatus;
        let req_bean_unpair = IpcRequest::BeanUnpair {
            timestamp_ms: None,
        };
        let req_qwen_backend = IpcRequest::DebugSetQwenBackend {
            qwen_backend: QwenBackendSelection::NcnnQwen35_4bInt8,
        };

        let mut wire_bytes = serde_json::to_vec(&req_line).expect("json serialize");
        wire_bytes.push(b'\n');
        wire_bytes.extend_from_slice(&encode_binary_request(&req_bin).expect("bin encode"));
        wire_bytes.extend_from_slice(&serde_json::to_vec(&req_bean_pair).unwrap());
        wire_bytes.push(b'\n');
        wire_bytes.extend_from_slice(&encode_binary_request(&req_bean_hot).unwrap());
        wire_bytes.extend_from_slice(&serde_json::to_vec(&req_bean_status).unwrap());
        wire_bytes.push(b'\n');
        wire_bytes.extend_from_slice(&encode_binary_request(&req_bean_unpair).unwrap());
        wire_bytes.extend_from_slice(&serde_json::to_vec(&req_qwen_backend).unwrap());
        wire_bytes.push(b'\n');
        wire_bytes.extend_from_slice(&encode_binary_request(&req_qwen_backend).unwrap());

        let mut reader = BufReader::new(wire_bytes.as_slice());
        let first = read_ipc_frame(&mut reader).unwrap().unwrap();
        assert_eq!(first, (req_line, WireFraming::LineDelimitedJson));

        let second = read_ipc_frame(&mut reader).unwrap().unwrap();
        assert_eq!(second, (req_bin, WireFraming::LengthPrefixedBinary));

        let third = read_ipc_frame(&mut reader).unwrap().unwrap();
        assert_eq!(third, (req_bean_pair, WireFraming::LineDelimitedJson));

        let fourth = read_ipc_frame(&mut reader).unwrap().unwrap();
        assert_eq!(fourth, (req_bean_hot, WireFraming::LengthPrefixedBinary));

        let fifth = read_ipc_frame(&mut reader).unwrap().unwrap();
        assert_eq!(fifth, (req_bean_status, WireFraming::LineDelimitedJson));

        let sixth = read_ipc_frame(&mut reader).unwrap().unwrap();
        assert_eq!(sixth, (req_bean_unpair, WireFraming::LengthPrefixedBinary));

        let seventh = read_ipc_frame(&mut reader).unwrap().unwrap();
        assert_eq!(
            seventh,
            (req_qwen_backend.clone(), WireFraming::LineDelimitedJson)
        );

        let eighth = read_ipc_frame(&mut reader).unwrap().unwrap();
        assert_eq!(eighth, (req_qwen_backend, WireFraming::LengthPrefixedBinary));

        assert!(read_ipc_frame(&mut reader).expect("eof").is_none());

        let bean_summary = BeanStatusSummary {
            phase: BeanPhaseTag::ReadyIdle,
            paired_mac: Some("00:7F:1D:3E:9F:4F".to_owned()),
            firmware: "04.88".to_owned(),
            bean_battery_pct: Some(100),
            case_battery_pct: Some(80),
            bean_charging: true,
            case_charging: false,
            hot_mic_standby: true,
            bean_capturing_audio: false,
            status_text: "Soundcore Work ready".to_owned(),
        };
        let ev = IpcEvent::BeanStatusReport {
            bean: bean_summary.clone(),
        };
        let mut ev_buf = Vec::new();
        write_ipc_event(&mut ev_buf, &ev, WireFraming::LineDelimitedJson).unwrap();
        let ev_json: serde_json::Value = serde_json::from_slice(&ev_buf).unwrap();
        assert_eq!(ev_json["bean"]["phase"], "ReadyIdle");
        assert_eq!(ev_json["bean"]["paired_mac"], "00:7F:1D:3E:9F:4F");
        assert_eq!(ev_json["bean"]["firmware"], "04.88");
        assert_eq!(ev_json["bean"]["bean_battery_pct"], 100);
        assert_eq!(ev_json["bean"]["case_battery_pct"], 80);
        assert_eq!(ev_json["bean"]["hot_mic_standby"], true);
        assert_eq!(ev_json["bean"]["status_text"], "Soundcore Work ready");
        let parsed_ev: IpcEvent = serde_json::from_slice(&ev_buf).unwrap();
        assert_eq!(parsed_ev, ev);
    }

    #[test]
    fn tray_action_tags_map_all_four_popup_menu_items() {
        assert_eq!(LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_NONE), None);
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_PAIR_BEAN),
            Some(LinuxTrayAction::PairBean)
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_TOGGLE_BEAN_HOT_MIC),
            Some(LinuxTrayAction::ToggleBeanHotMic)
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_UNPAIR_BEAN),
            Some(LinuxTrayAction::UnpairBean)
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_TOGGLE_DICTATION),
            Some(LinuxTrayAction::ToggleDictation)
        );
    }

    #[test]
    fn offline_bean_status_hot_mic_and_unpair_work_without_running_daemon() {
        let store_dir = unique_temp_dir("bean-offline");
        let store = BeanPairingStore::in_dir(&store_dir);
        let absent_sock = unique_temp_path("bean-absent", "sock");

        let unpaired = send_cli_bean_action_with_store(
            CliBeanAction::Status,
            Some(&absent_sock),
            &store,
            false,
        )
        .unwrap();
        assert_eq!(unpaired.phase, BeanPhaseTag::Unpaired);
        assert_eq!(unpaired.paired_mac, None);

        let record = BeanPairingRecord {
            mac: BeanMac::parse_colon_hex("00:7F:1D:3E:9F:4F").unwrap(),
            serial_number: "3200007f1d3e9f4f".to_owned(),
            firmware_version: "04.88".to_owned(),
            peripheral_hint: Some("/org/bluez/hci0/dev_00_7F_1D_3E_9F_4F".to_owned()),
            hot_mic_standby: false,
            credentials: None,
        };
        store.save(&record).unwrap();

        let offline_status = send_cli_bean_action_with_store(
            CliBeanAction::Status,
            Some(&absent_sock),
            &store,
            false,
        )
        .unwrap();
        assert_eq!(
            offline_status.paired_mac.as_deref(),
            Some("00:7F:1D:3E:9F:4F")
        );
        assert_eq!(offline_status.firmware, "04.88");
        assert!(!offline_status.hot_mic_standby);

        let hot_on = send_cli_bean_action_with_store(
            CliBeanAction::SetHotMic { enabled: true },
            Some(&absent_sock),
            &store,
            false,
        )
        .unwrap();
        assert!(hot_on.hot_mic_standby);
        assert!(store.load().unwrap().unwrap().hot_mic_standby);

        let cleared = send_cli_bean_action_with_store(
            CliBeanAction::Unpair,
            Some(&absent_sock),
            &store,
            false,
        )
        .unwrap();
        assert_eq!(cleared.phase, BeanPhaseTag::Unpaired);
        assert!(store.load().unwrap().is_none());

        let _ = std::fs::remove_dir_all(&store_dir);
    }

    #[test]
    fn daemon_bean_driver_suppresses_local_cpal_handles_button_dictation_and_0ms_disconnect_fallback()
    {
        let store_dir = unique_temp_dir("bean-session");
        let store = BeanPairingStore::in_dir(&store_dir);
        let mut bean = BeanController::try_new(store).unwrap();

        let commits = Arc::new(Mutex::new(Vec::new()));
        let mut orch = VoxOrchestrator::builder()
            .speech_engine(Box::new(MockBeanSpeechEngine { samples_seen: 0 }))
            .text_injector(Box::new(RecordingInjector {
                commits: Arc::clone(&commits),
            }))
            .build();

        let (unpaired_out, suppresses_unpaired) = step_bean_and_orchestrator(
            &mut bean,
            &mut orch,
            false,
            false,
            Millis::new(100),
            || (AppContextProfile::ProseDocument, SurroundingContext::default()),
        );
        assert_eq!(unpaired_out.phase, BeanPhaseTag::Unpaired);
        assert!(
            !suppresses_unpaired,
            "local cpal mic must remain eligible at t=0ms when Bean is unpaired"
        );

        bean.pair_one_click(Millis::new(200));
        while bean.poll_transport_cmd().is_some() {}
        let mfr = [0x00, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F, 0x11, 0x00];
        bean.on_discovered(
            "/org/bluez/hci0/dev_00_7F_1D_3E_9F_4F",
            Some("soundcore Work"),
            -38,
            true,
            &mfr,
            Millis::new(250),
        );
        let _ = step_bean_and_orchestrator(
            &mut bean,
            &mut orch,
            false,
            false,
            Millis::new(600),
            || (AppContextProfile::ProseDocument, SurroundingContext::default()),
        );
        while bean.poll_transport_cmd().is_some() {}

        bean.on_connected(
            "/org/bluez/hci0/dev_00_7F_1D_3E_9F_4F",
            244,
            Millis::new(700),
        );
        while bean.poll_transport_cmd().is_some() {}
        bean.on_gatt_notify(
            &decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            Millis::new(720),
        );
        let mut hs_tx = Vec::new();
        while let Some(cmd) = bean.poll_transport_cmd() {
            if let voxflow_bean::BeanTransportCmd::WriteGatt { data } = cmd {
                hs_tx.push(data);
            }
        }
        assert_eq!(hs_tx.len(), 1);
        let (dev_pub, dev_shared, session_key) = compute_test_ecdh_reply(&hs_tx[0][9..74]);
        bean.on_gatt_notify(
            &build_rx_frame(
                0x01,
                0x2E,
                0x01,
                &[dev_pub.as_slice(), dev_shared.as_slice()].concat(),
            ),
            Millis::new(740),
        );
        while bean.poll_transport_cmd().is_some() {}
        bean.on_gatt_notify(&decode_hex(REAL_0488_FILE_LIST_92B_HEX), Millis::new(760));
        assert_eq!(bean.phase_tag(), BeanPhaseTag::ReadyIdle);
        assert!(bean.is_ready_for_capture());

        let (ready_out, suppresses_ready) = step_bean_and_orchestrator(
            &mut bean,
            &mut orch,
            false,
            false,
            Millis::new(800),
            || (AppContextProfile::ProseDocument, SurroundingContext::default()),
        );
        assert_eq!(ready_out.phase, BeanPhaseTag::ReadyIdle);
        assert!(
            suppresses_ready,
            "connected Bean must suppress opening local cpal AudioCaptureEngine"
        );

        let file_id: u32 = 1_736_100_000;
        bean.on_gatt_notify(
            &build_rx_frame(0x01, 0x1A, 0x06, &file_id.to_le_bytes()),
            Millis::new(1_000),
        );
        let (btn_start_out, suppresses_streaming) = step_bean_and_orchestrator(
            &mut bean,
            &mut orch,
            false,
            false,
            Millis::new(1_005),
            || (AppContextProfile::TerminalCli, SurroundingContext::default()),
        );
        assert!(btn_start_out.button_start_requested);
        assert!(suppresses_streaming);
        assert!(matches!(
            orch.state(),
            VoxSessionState::Capturing {
                mode: TriggerMode::ToggleToTalk,
                ..
            }
        ));

        let file_key = [0x44_u8; 32];
        let file_nonce = [0x21_u8; 16];
        bean.on_gatt_notify(
            &build_encrypted_file_head_rx(file_id, &session_key, &file_key, &file_nonce),
            Millis::new(1_020),
        );
        let mut opus_160 = [0_u8; 160];
        opus_160.copy_from_slice(&decode_hex(REAL_0488_OPUS_FRAME_HEX));
        for seq in 0..2 {
            bean.on_gatt_notify(
                &build_encrypted_slice_rx(seq, 0, &file_key, &file_nonce, &opus_160),
                Millis::new(1_040 + u64::from(seq) * 20),
            );
        }
        let (live_out, suppresses_live) = step_bean_and_orchestrator(
            &mut bean,
            &mut orch,
            false,
            false,
            Millis::new(1_080),
            || (AppContextProfile::TerminalCli, SurroundingContext::default()),
        );
        assert!(live_out.bean_capturing_audio);
        assert!(suppresses_live);

        bean.on_gatt_notify(&build_rx_frame(0x01, 0x18, 0x82, &[0x00]), Millis::new(2_000));
        let (drained_out, _) = step_bean_and_orchestrator(
            &mut bean,
            &mut orch,
            false,
            false,
            Millis::new(2_390),
            || (AppContextProfile::TerminalCli, SurroundingContext::default()),
        );
        assert!(drained_out.button_commit_requested);
        assert_eq!(
            commits.lock().unwrap().as_slice(),
            &["bean committed 640 samples".to_owned()]
        );

        orch.trigger_down(
            Millis::new(3_000),
            AppContextProfile::ProseDocument,
            SurroundingContext::default(),
        )
        .unwrap();
        let _ = step_bean_and_orchestrator(
            &mut bean,
            &mut orch,
            false,
            false,
            Millis::new(3_010),
            || (AppContextProfile::ProseDocument, SurroundingContext::default()),
        );
        bean.on_gatt_notify(
            &build_rx_frame(0x01, 0x1A, 0x06, &(file_id + 5).to_le_bytes()),
            Millis::new(3_030),
        );
        bean.on_gatt_notify(
            &build_encrypted_file_head_rx(file_id + 5, &session_key, &file_key, &file_nonce),
            Millis::new(3_050),
        );
        bean.on_gatt_notify(
            &build_encrypted_slice_rx(0, 0, &file_key, &file_nonce, &opus_160),
            Millis::new(3_070),
        );
        let _ = step_bean_and_orchestrator(
            &mut bean,
            &mut orch,
            false,
            false,
            Millis::new(3_080),
            || (AppContextProfile::ProseDocument, SurroundingContext::default()),
        );

        bean.on_disconnected(Millis::new(3_100));
        let (lost_out, suppresses_after_drop) = step_bean_and_orchestrator(
            &mut bean,
            &mut orch,
            false,
            false,
            Millis::new(3_100),
            || (AppContextProfile::ProseDocument, SurroundingContext::default()),
        );
        assert!(lost_out.stream_lost);
        assert!(
            !suppresses_after_drop,
            "disconnect must restore 0ms fallback to local cpal capture immediately"
        );
        assert!(!orch.is_mic_active());
        assert_eq!(commits.lock().unwrap().len(), 2);

        let _ = std::fs::remove_dir_all(&store_dir);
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
            classify_hud_backend(Some("wayland-0"), Some(":0"), false),
            LinuxHudBackend::SuppressedMutterWayland
        );
        assert_eq!(
            classify_hud_backend(Some("wayland-0"), None, false),
            LinuxHudBackend::SuppressedMutterWayland
        );
        assert_eq!(
            classify_hud_backend(Some("wayland-1"), Some(":1"), true),
            LinuxHudBackend::WaylandLayerShell
        );
        assert_eq!(
            classify_hud_backend(None, Some(":99"), false),
            LinuxHudBackend::X11OverrideRedirect
        );
        assert_eq!(
            classify_hud_backend(None, None, false),
            LinuxHudBackend::HeadlessNone
        );
    }

    #[test]
    fn local_status_and_unix_socket_ipc_end_to_end_session_with_undo_lexicon_and_bean_ipc() {
        let _env_guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let models_dir = ensure_test_models_dir();
        let data_dir = unique_temp_dir("daemon-data");
        std::env::set_var(ENV_DATA_DIR, &data_dir);

        let status = query_local_status(None).expect("hardware auto-profile");
        assert!(!status.capabilities.cpu_brand.is_empty());
        assert_eq!(status.bean.phase, BeanPhaseTag::Unpaired);

        let zh_wav = models_dir.join("sense-voice-int8/test_wavs/zh.wav");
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

        let bean_store = BeanPairingStore::in_dir(&data_dir);
        let live_unpaired = send_cli_bean_action_with_store(
            CliBeanAction::Status,
            Some(&sock_path),
            &bean_store,
            false,
        )
        .expect("live bean status");
        assert_eq!(live_unpaired.phase, BeanPhaseTag::Unpaired);

        let live_scanning = send_cli_bean_action_with_store(
            CliBeanAction::Pair,
            Some(&sock_path),
            &bean_store,
            false,
        )
        .expect("live bean pair");
        assert_eq!(live_scanning.phase, BeanPhaseTag::Scanning);

        let live_daemon_status = query_local_status(Some(&sock_path)).expect("live daemon status");
        assert!(live_daemon_status.daemon_running);
        assert_eq!(live_daemon_status.bean.phase, BeanPhaseTag::Scanning);

        let live_unpaired_again = send_cli_bean_action_with_store(
            CliBeanAction::Unpair,
            Some(&sock_path),
            &bean_store,
            false,
        )
        .expect("live bean unpair");
        assert_eq!(live_unpaired_again.phase, BeanPhaseTag::Unpaired);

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
                assert!(
                    new_text.is_empty(),
                    "Stage-2 Undo must delete raw transcript"
                );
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
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn cli_start_stop_toggle_cancel_control_resident_daemon_without_latching_short_stops() {
        use crate::runtime::{send_cli_session_action, CliSessionAction};

        let _env_guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = ensure_test_models_dir();
        let data_dir = unique_temp_dir("cli-data");
        std::env::set_var(ENV_DATA_DIR, &data_dir);

        let idle_sock = unique_temp_path("cli-idle", "sock");
        let noop_stop = send_cli_session_action(CliSessionAction::Stop, Some(&idle_sock))
            .expect("stop against absent daemon must succeed idempotently");
        assert_eq!(noop_stop.acknowledged_op, "noop_idle");
        assert!(!noop_stop.daemon_autostarted);

        let sock_path = unique_temp_path("cli-live", "sock");
        let daemon_sock = sock_path.clone();
        let handle = thread::spawn(move || {
            run_daemon(Some(&daemon_sock), true).expect("daemon exited cleanly");
        });

        for _ in 0..80 {
            if UnixStream::connect(&sock_path).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }

        let start_rep = send_cli_session_action(CliSessionAction::Start, Some(&sock_path))
            .expect("cli start");
        assert_eq!(start_rep.acknowledged_op, "cli_start");

        let stop_rep = send_cli_session_action(CliSessionAction::Stop, Some(&sock_path))
            .expect("cli stop immediately (<220ms) must stop rather than latch toggle");
        assert_eq!(stop_rep.acknowledged_op, "cli_stop");

        let toggle_on = send_cli_session_action(CliSessionAction::Toggle, Some(&sock_path))
            .expect("cli toggle on");
        assert_eq!(toggle_on.acknowledged_op, "cli_toggle");

        let cancel_rep = send_cli_session_action(CliSessionAction::Cancel, Some(&sock_path))
            .expect("cli cancel");
        assert_eq!(cancel_rep.acknowledged_op, "cancel");

        let mut shutdown_stream = UnixStream::connect(&sock_path).expect("connect for shutdown");
        use std::io::Write;
        let mut payload = serde_json::to_vec(&IpcRequest::Shutdown).unwrap();
        payload.push(b'\n');
        shutdown_stream.write_all(&payload).unwrap();
        handle.join().expect("join daemon thread");
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn tray_and_debug_inspector_action_tags_map_exhaustively() {
        use crate::platform_bridge::{
            VF_LINUX_TRAY_ACTION_CLEAR_DEBUG_HISTORY, VF_LINUX_TRAY_ACTION_CYCLE_QWEN,
            VF_LINUX_TRAY_ACTION_OPEN_DEBUG, VF_LINUX_TRAY_ACTION_SET_ASR_AUTO,
            VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_0_6B, VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_1_7B,
            VF_LINUX_TRAY_ACTION_SET_ASR_SENSE_VOICE, VF_LINUX_TRAY_ACTION_SET_ASR_ZIPFORMER,
            VF_LINUX_TRAY_ACTION_SET_QWEN_AUTO, VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_0_6B,
            VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_2B, VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_4B,
            VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_AUTO, VF_LINUX_TRAY_ACTION_SET_QWEN_BYPASS,
            VF_LINUX_TRAY_ACTION_SET_QWEN_FORCE_ON, VF_LINUX_TRAY_ACTION_SET_QWEN_OFF,
        };
        use voxflow_types::{AsrModelSelection, QwenBackendSelection, QwenPolishMode};

        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_OPEN_DEBUG),
            Some(LinuxTrayAction::OpenDebugInspector)
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_CYCLE_QWEN),
            Some(LinuxTrayAction::CycleQwenMode)
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_ASR_AUTO),
            Some(LinuxTrayAction::SetAsrModel(AsrModelSelection::Auto))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_ASR_SENSE_VOICE),
            Some(LinuxTrayAction::SetAsrModel(
                AsrModelSelection::NcnnSenseVoiceInt8
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_ASR_ZIPFORMER),
            Some(LinuxTrayAction::SetAsrModel(
                AsrModelSelection::NcnnZipformerBilingual
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_0_6B),
            Some(LinuxTrayAction::SetAsrModel(
                AsrModelSelection::NcnnQwen3Asr0_6bInt8
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_ASR_QWEN3_1_7B),
            Some(LinuxTrayAction::SetAsrModel(
                AsrModelSelection::NcnnQwen3Asr1_7bInt8
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_QWEN_AUTO),
            Some(LinuxTrayAction::SetQwenMode(QwenPolishMode::Auto))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_QWEN_FORCE_ON),
            Some(LinuxTrayAction::SetQwenMode(QwenPolishMode::ForceOn))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_QWEN_OFF),
            Some(LinuxTrayAction::SetQwenMode(
                QwenPolishMode::OffDeterministicOnly
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_QWEN_BYPASS),
            Some(LinuxTrayAction::SetQwenMode(QwenPolishMode::BypassRaw))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_AUTO),
            Some(LinuxTrayAction::SetQwenBackend(QwenBackendSelection::Auto))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_0_6B),
            Some(LinuxTrayAction::SetQwenBackend(
                QwenBackendSelection::NcnnQwenInt8
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_2B),
            Some(LinuxTrayAction::SetQwenBackend(
                QwenBackendSelection::NcnnQwen35_2bInt8
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_SET_QWEN_BACKEND_4B),
            Some(LinuxTrayAction::SetQwenBackend(
                QwenBackendSelection::NcnnQwen35_4bInt8
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_CLEAR_DEBUG_HISTORY),
            Some(LinuxTrayAction::ClearDebugHistory)
        );
        assert_eq!(LinuxTrayAction::from_tag(999), None);
    }

    #[test]
    fn configurable_polish_backend_switches_all_four_qwen_modes_and_enforces_password_shield() {
        use std::sync::atomic::AtomicUsize;
        use voxflow_core::{PolishBackend, PolishRequest, PolishTierUsed, SessionId};
        use voxflow_polish::Tier3SlmRewriter;
        use voxflow_types::QwenPolishMode;

        use crate::debug_inspector::ConfigurableLinuxPolishBackend;

        struct CountingMockSlm {
            calls: AtomicUsize,
        }

        impl Tier3SlmRewriter for CountingMockSlm {
            fn rewrite_selection(
                &self,
                selected_text: &str,
                _spoken_instruction: &str,
                _locale: &str,
                _budget_ms: u64,
            ) -> Option<String> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Some(selected_text.to_uppercase())
            }

            fn polish_dictation(
                &self,
                _profile_tag: u32,
                raw_transcript: &str,
                _locale: &str,
                _budget_ms: u64,
            ) -> Option<String> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Some(format!("<think>reasoning</think>Sure, here it is: {raw_transcript}"))
            }
        }

        let slm = Arc::new(CountingMockSlm {
            calls: AtomicUsize::new(0),
        });
        let mode_arc = Arc::new(Mutex::new(QwenPolishMode::BypassRaw));
        let backend = ConfigurableLinuxPolishBackend::with_slm_rewriter(
            Arc::clone(&mode_arc),
            Some(Arc::clone(&slm) as Arc<dyn Tier3SlmRewriter>),
            None,
        );

        let base_req = PolishRequest {
            session_id: SessionId::INITIAL,
            raw: RawTranscript::from_plain_text("  um hello world  ", true),
            profile: AppContextProfile::ProseDocument,
            surrounding: SurroundingContext {
                locale: "en-US".to_owned(),
                is_secure_field: false,
                ..SurroundingContext::default()
            },
            lexicon: Vec::new(),
            budget: Millis::FAST_POLISH_BUDGET,
        };

        let bypass_res = backend.polish(&base_req).unwrap();
        assert_eq!(bypass_res.tier_used, PolishTierUsed::BypassPassthrough);
        assert_eq!(bypass_res.polished_text, "um hello world");
        assert_eq!(slm.calls.load(Ordering::SeqCst), 0);

        backend.set_mode(QwenPolishMode::OffDeterministicOnly);
        let repair_req = PolishRequest {
            raw: RawTranscript::from_plain_text("we ship tomorrow i mean next Monday", true),
            ..base_req.clone()
        };
        let off_res = backend.polish(&repair_req).unwrap();
        assert_ne!(off_res.tier_used, PolishTierUsed::Tier3SpeculativeSlm);
        assert_eq!(slm.calls.load(Ordering::SeqCst), 0);

        backend.set_mode(QwenPolishMode::Auto);
        let auto_short = backend.polish(&base_req).unwrap();
        assert_eq!(auto_short.polished_text, "Hello world.");
        assert_eq!(slm.calls.load(Ordering::SeqCst), 0);

        backend.set_mode(QwenPolishMode::ForceOn);
        let force_res = backend.polish(&base_req).unwrap();
        assert_eq!(force_res.tier_used, PolishTierUsed::Tier3SpeculativeSlm);
        assert_eq!(force_res.polished_text, "Hello world.");
        assert_eq!(slm.calls.load(Ordering::SeqCst), 1);

        let secure_req = PolishRequest {
            surrounding: SurroundingContext {
                locale: "en-US".to_owned(),
                is_secure_field: true,
                ..SurroundingContext::default()
            },
            ..base_req
        };
        let secure_res = backend.polish(&secure_req).unwrap();
        assert_ne!(secure_res.tier_used, PolishTierUsed::Tier3SpeculativeSlm);
        assert_eq!(
            slm.calls.load(Ordering::SeqCst),
            1,
            "Password Shield must block Qwen3-0.6B calls even in ForceOn mode"
        );
    }

    #[test]
    fn debug_capture_ring_bounds_20_wavs_distinguishes_bean_vs_mic_and_enforces_password_shield() {
        use voxflow_audio::read_wav_file;
        use voxflow_core::{PolishResult, PolishTierUsed};
        use voxflow_types::{AsrModelSelection, AudioCaptureSourceKind, QwenPolishMode};

        use crate::debug_inspector::{DebugCaptureStore, UtteranceCaptureTap, MAX_DEBUG_CAPTURES};

        let cap_dir = unique_temp_dir("debug-captures");
        let mut store = DebugCaptureStore::open(cap_dir.clone());
        let mut tap = UtteranceCaptureTap::new();

        let pcm_100ms: Vec<f32> = (0..1_600)
            .map(|i| 0.25 * ((i as f32) * 0.1).sin())
            .collect();

        tap.arm_session(
            AudioCaptureSourceKind::AnkerBeanBle,
            "com.1password.1Password".to_owned(),
            AppContextProfile::ProseDocument,
            true,
        );
        assert!(tap.is_shielded());
        tap.push_pcm(&pcm_100ms, SampleRateHz::PCM_16KHZ);
        tap.seal_asr(
            AsrModelSelection::NcnnSenseVoiceInt8,
            "my-secret-passphrase".to_owned(),
            12,
        );
        tap.seal_polish(
            true,
            QwenPolishMode::Auto,
            &PolishResult {
                polished_text: "my-secret-passphrase".to_owned(),
                tier_used: PolishTierUsed::Tier1DeterministicAst,
                latency: Millis::new(1),
                applied_lexicon_terms: Vec::new(),
                stripped_filler_count: 0,
                resolved_backtrack: false,
            },
        );
        assert!(
            tap.take_completed(QwenPolishMode::Auto).is_none(),
            "Password Shield must yield zero CompletedDebugUtterance records"
        );
        assert!(store.records().is_empty());
        assert_eq!(std::fs::read_dir(&cap_dir).unwrap().count(), 0);

        for idx in 1..=25_u64 {
            let src = if idx % 2 == 0 {
                AudioCaptureSourceKind::AnkerBeanBle
            } else {
                AudioCaptureSourceKind::LocalMicrophone
            };
            tap.arm_session(
                src,
                "org.telegram.desktop".to_owned(),
                AppContextProfile::ChatMessaging,
                false,
            );
            tap.push_pcm(&pcm_100ms, SampleRateHz::PCM_16KHZ);
            tap.seal_asr(
                AsrModelSelection::NcnnSenseVoiceInt8,
                format!("raw utterance {idx}"),
                22,
            );
            tap.seal_polish(
                false,
                QwenPolishMode::OffDeterministicOnly,
                &PolishResult {
                    polished_text: format!("Polished utterance {idx}."),
                    tier_used: PolishTierUsed::Tier1DeterministicAst,
                    latency: Millis::new(1),
                    applied_lexicon_terms: Vec::new(),
                    stripped_filler_count: 0,
                    resolved_backtrack: false,
                },
            );
            let done = tap
                .take_completed(QwenPolishMode::OffDeterministicOnly)
                .expect("non-secure utterance sealed");
            let rec = store.record_completed(done).expect("persist debug capture");
            if src == AudioCaptureSourceKind::AnkerBeanBle {
                assert_eq!(rec.wav_filename, format!("utt-{idx}-bean.wav"));
            } else {
                assert_eq!(rec.wav_filename, format!("utt-{idx}-mic.wav"));
            }
        }

        assert_eq!(store.records().len(), MAX_DEBUG_CAPTURES);
        assert_eq!(store.records()[0].utterance_id, 25);
        assert_eq!(store.records()[MAX_DEBUG_CAPTURES - 1].utterance_id, 6);
        assert!(!cap_dir.join("utt-1-mic.wav").exists());
        assert!(!cap_dir.join("utt-5-mic.wav").exists());
        assert!(cap_dir.join("utt-6-bean.wav").is_file());
        assert!(cap_dir.join("utt-25-mic.wav").is_file());

        let wav_audio = read_wav_file(&cap_dir.join("utt-25-mic.wav")).expect("valid PCM16 WAV");
        assert_eq!(wav_audio.sample_rate, SampleRateHz::PCM_16KHZ);
        assert_eq!(wav_audio.channels, 1);
        assert_eq!(wav_audio.samples.len(), 1_600);

        let reopened = DebugCaptureStore::open(cap_dir.clone());
        assert_eq!(reopened.records().len(), MAX_DEBUG_CAPTURES);
        assert_eq!(reopened.records()[0].utterance_id, 25);

        store.clear_all().expect("clear history");
        assert!(store.records().is_empty());
        let wav_files_left = std::fs::read_dir(&cap_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".wav"))
            .count();
        assert_eq!(wav_files_left, 0);

        let _ = std::fs::remove_dir_all(&cap_dir);
    }

    #[test]
    fn live_daemon_ipc_model_and_qwen_switching_debug_captures_password_shield_and_ab_wav() {
        use voxflow_types::{AsrModelSelection, QwenBackendSelection, QwenPolishMode};

        use crate::debug_inspector::{
            evaluate_ab_wav, format_ab_wav_table, DebugStatusSummary,
        };
        use crate::ipc::ENV_DEBUG_CAPTURE_DIR;
        use crate::runtime::{
            query_debug_status, send_cli_set_asr_model, send_cli_set_qwen_backend,
            send_cli_set_qwen_mode,
        };

        let _env_guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let models_dir = ensure_test_models_dir();
        let data_dir = unique_temp_dir("debug-ipc-data");
        let cap_dir = unique_temp_dir("debug-ipc-captures");
        std::env::set_var(ENV_DATA_DIR, &data_dir);
        std::env::set_var(ENV_DEBUG_CAPTURE_DIR, &cap_dir);

        let sock_path = unique_temp_path("debug-ipc", "sock");
        let lex_path = unique_temp_path("debug-lex", "json");
        std::env::set_var("VOXFLOW_LEXICON_PATH", &lex_path);

        let offline_asr = send_cli_set_asr_model(
            AsrModelSelection::NcnnSenseVoiceInt8,
            Some(&sock_path),
        )
        .expect("offline set-asr-model");
        assert!(!offline_asr.daemon_running);
        assert_eq!(
            offline_asr.overrides.asr_model,
            AsrModelSelection::NcnnSenseVoiceInt8
        );
        assert!(offline_asr
            .installed_asr_models
            .contains(&"ncnn-sense-voice-int8".to_owned()));

        let offline_qwen =
            send_cli_set_qwen_mode(QwenPolishMode::OffDeterministicOnly, Some(&sock_path))
                .expect("offline set-qwen");
        assert_eq!(
            offline_qwen.overrides.qwen_mode,
            QwenPolishMode::OffDeterministicOnly
        );

        let offline_backend = send_cli_set_qwen_backend(
            QwenBackendSelection::NcnnQwen35_2bInt8,
            Some(&sock_path),
        )
        .expect("offline set-qwen-backend");
        assert_eq!(
            offline_backend.overrides.qwen_backend,
            QwenBackendSelection::NcnnQwen35_2bInt8
        );

        let mut legacy_json = serde_json::to_value(&offline_backend).unwrap();
        legacy_json
            .as_object_mut()
            .unwrap()
            .remove("installed_asr_models");
        legacy_json
            .as_object_mut()
            .unwrap()
            .remove("installed_qwen_backends");
        let back_compat: DebugStatusSummary =
            serde_json::from_value(legacy_json).expect("backwards compatible serde default");
        assert!(back_compat.installed_asr_models.is_empty());
        assert!(back_compat.installed_qwen_backends.is_empty());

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
        let mut writer = stream_opt.expect("connected to daemon socket");
        writer
            .set_read_timeout(Some(Duration::from_secs(15)))
            .expect("set read timeout");
        let mut reader = BufReader::new(writer.try_clone().expect("clone socket"));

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
            let n = r.read_line(&mut line).expect("read daemon event");
            assert!(n > 0);
            serde_json::from_str(line.trim()).expect("parse IpcEvent")
        }

        let boot_dbg = query_debug_status(Some(&sock_path)).expect("boot debug-status");
        assert!(boot_dbg.daemon_running);
        assert_eq!(
            boot_dbg.overrides.asr_model,
            AsrModelSelection::NcnnSenseVoiceInt8
        );
        assert_eq!(
            boot_dbg.overrides.qwen_mode,
            QwenPolishMode::OffDeterministicOnly
        );
        assert_eq!(
            boot_dbg.overrides.qwen_backend,
            QwenBackendSelection::NcnnQwen35_2bInt8
        );
        assert!(boot_dbg
            .installed_asr_models
            .contains(&"ncnn-sense-voice-int8".to_owned()));

        let switched_backend =
            send_cli_set_qwen_backend(QwenBackendSelection::NcnnQwenInt8, Some(&sock_path))
                .expect("live switch to qwen3-0.6b-int8");
        assert_eq!(
            switched_backend.overrides.qwen_backend,
            QwenBackendSelection::NcnnQwenInt8
        );
        let switched_auto_backend =
            send_cli_set_qwen_backend(QwenBackendSelection::Auto, Some(&sock_path))
                .expect("live switch to auto qwen backend");
        assert_eq!(
            switched_auto_backend.overrides.qwen_backend,
            QwenBackendSelection::Auto
        );

        let has_zipformer = models_dir
            .join("streaming-zipformer-small/encoder_jit_trace-pnnx.ncnn.bin")
            .is_file();
        let target_asr = if has_zipformer {
            AsrModelSelection::NcnnZipformerBilingual
        } else {
            AsrModelSelection::NcnnSenseVoiceInt8
        };
        let switched_asr =
            send_cli_set_asr_model(target_asr, Some(&sock_path)).expect("live switch asr");
        assert_eq!(switched_asr.overrides.asr_model, target_asr);

        let switched_bypass =
            send_cli_set_qwen_mode(QwenPolishMode::BypassRaw, Some(&sock_path))
                .expect("live switch to bypass");
        assert_eq!(switched_bypass.overrides.qwen_mode, QwenPolishMode::BypassRaw);

        let zh_wav = models_dir.join("sense-voice-int8/test_wavs/zh.wav");
        assert!(zh_wav.is_file());

        send_req(
            &mut writer,
            &IpcRequest::Hello {
                client_kind: "fcitx5".to_owned(),
                client_id: "dbg-ic".to_owned(),
                pid: Some(std::process::id()),
            },
        );
        let _ = next_event(&mut reader);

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
        for _ in 0..512 {
            if matches!(next_event(&mut reader), IpcEvent::CommitText { .. }) {
                break;
            }
        }

        let after_non_secure = query_debug_status(Some(&sock_path)).unwrap();
        assert_eq!(after_non_secure.recent_captures.len(), 1);
        let first_cap = &after_non_secure.recent_captures[0];
        assert_eq!(first_cap.asr_model, target_asr);
        assert_eq!(first_cap.qwen_mode, QwenPolishMode::BypassRaw);
        assert!(Path::new(&first_cap.wav_path).is_file());
        assert!(!first_cap.raw_transcript.trim().is_empty());

        send_req(
            &mut writer,
            &IpcRequest::TriggerDown {
                timestamp_ms: Some(4_000),
                context: IpcContextPayload {
                    app_name: "1Password".to_owned(),
                    app_id: "com.1password.1Password".to_owned(),
                    is_password: true,
                    fcitx_capability_flags: FCITX5_CAPABILITY_PASSWORD,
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
                timestamp_ms: Some(7_500),
            },
        );
        for _ in 0..512 {
            if matches!(next_event(&mut reader), IpcEvent::CommitText { .. }) {
                break;
            }
        }

        let after_secure = query_debug_status(Some(&sock_path)).unwrap();
        assert_eq!(
            after_secure.recent_captures.len(),
            1,
            "Password Shield utterance must write zero WAVs and zero debug_index records"
        );
        let wav_count = std::fs::read_dir(&cap_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".wav"))
            .count();
        assert_eq!(wav_count, 1);

        send_req(&mut writer, &IpcRequest::Shutdown);
        handle.join().expect("join daemon thread");

        let ab_report =
            evaluate_ab_wav(&zh_wav, Some("org.telegram.desktop")).expect("ab-wav matrix");
        assert!(ab_report.entries.len() >= 2);
        for entry in &ab_report.entries {
            assert!(!entry.raw_transcript.trim().is_empty());
            assert!(!entry.polished_text.trim().is_empty());
        }
        if ab_report.qwen_model_installed {
            for entry in ab_report
                .entries
                .iter()
                .filter(|e| e.qwen_mode == QwenPolishMode::ForceOn)
            {
                assert_eq!(
                    entry.polish_tier,
                    voxflow_core::PolishTierUsed::Tier3SpeculativeSlm
                );
            }
        }
        let table = format_ab_wav_table(&ab_report);
        assert!(table.contains("SenseVoiceSmall-INT8"));
        if has_zipformer {
            assert!(table.contains("StreamingZipformer-Bi"));
        }
        assert!(table.contains("Qwen Force On"));
        assert!(table.contains("Qwen SLM"));

        std::env::remove_var(ENV_DEBUG_CAPTURE_DIR);
        let _ = std::fs::remove_file(&lex_path);
        let _ = std::fs::remove_dir_all(&cap_dir);
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn record_completed_with_raw_bean_persists_distinct_raw_and_pipeline_wavs_and_clears_both() {
        use crate::debug_inspector::{DebugCaptureStore, UtteranceCaptureTap};
        use voxflow_types::{AsrModelSelection, AudioCaptureSourceKind, QwenPolishMode};

        let cap_dir = unique_temp_path("bean-raw-vs-pipe", "dir");
        let mut store = DebugCaptureStore::open(cap_dir.clone());
        let mut tap = UtteranceCaptureTap::new();
        tap.arm_session(
            AudioCaptureSourceKind::AnkerBeanBle,
            "org.telegram.desktop".to_owned(),
            AppContextProfile::ChatMessaging,
            false,
        );
        let conditioned: Vec<f32> = (0..1_600).map(|i| (i as f32 * 0.05).sin() * 0.25).collect();
        let raw_bean: Vec<f32> = (0..1_600).map(|i| (i as f32 * 0.07).cos() * 0.45).collect();
        tap.push_pcm(&conditioned, SampleRateHz::PCM_16KHZ);
        tap.seal_asr(AsrModelSelection::Auto, "hello bean".to_owned(), 12);
        tap.seal_polish(
            false,
            QwenPolishMode::Auto,
            &voxflow_core::PolishResult {
                polished_text: "Hello bean.".to_owned(),
                tier_used: voxflow_core::PolishTierUsed::Tier1DeterministicAst,
                latency: Millis::new(1),
                applied_lexicon_terms: Vec::new(),
                stripped_filler_count: 0,
                resolved_backtrack: false,
            },
        );
        let done = tap.take_completed(QwenPolishMode::Auto).expect("sealed");
        let rec = store
            .record_completed_with_raw_bean(done, &raw_bean)
            .expect("persist bean raw and conditioned wavs");
        assert_eq!(rec.wav_filename, "utt-1-bean.wav");
        assert_eq!(rec.raw_bean_wav_filename.as_deref(), Some("utt-1-bean-raw.wav"));
        assert_ne!(Some(rec.wav_path.as_str()), rec.raw_bean_wav_path.as_deref());
        let pipe_path = std::path::PathBuf::from(&rec.wav_path);
        let raw_path = std::path::PathBuf::from(rec.raw_bean_wav_path.as_ref().unwrap());
        assert!(pipe_path.is_file());
        assert!(raw_path.is_file());
        let decoded_pipe = voxflow_audio::read_wav_16khz_mono(&pipe_path).unwrap();
        let decoded_raw = voxflow_audio::read_wav_16khz_mono(&raw_path).unwrap();
        assert!((decoded_pipe[10] - conditioned[10]).abs() < 0.002);
        assert!((decoded_raw[10] - raw_bean[10]).abs() < 0.002);
        assert!((decoded_pipe[10] - decoded_raw[10]).abs() > 0.05);
        store.clear_all().expect("clear all");
        assert!(!pipe_path.exists());
        assert!(!raw_path.exists());
        let _ = std::fs::remove_dir_all(&cap_dir);
    }

    #[test]
    fn linux_polish_controller_auto_upgrades_0_6b_to_2b_to_4b_and_rebinds_dynamically() {
        use voxflow_hw::{auto_profile, ModelBundlePaths};
        use voxflow_types::{AsrModelSelection, QwenBackendSelection, QwenPolishMode};

        use crate::debug_inspector::{
            detect_installed_linux_asr_models, detect_installed_linux_qwen_backends,
            preferred_auto_linux_qwen_backend, ConfigurableLinuxPolishBackend,
        };

        let (_, profile) = auto_profile().expect("hardware profile");
        let fake_models = unique_temp_dir("qwen-auto-priority");
        let bundles = ModelBundlePaths::resolve(&fake_models, &profile);
        let mode_arc = Arc::new(Mutex::new(QwenPolishMode::Auto));
        let ctrl = ConfigurableLinuxPolishBackend::from_profile_bundle_and_backend(
            &profile,
            &bundles,
            mode_arc,
            QwenBackendSelection::Auto,
            None,
        );

        assert_eq!(preferred_auto_linux_qwen_backend(&fake_models), None);
        assert_eq!(ctrl.resolved_qwen_backend(), None);
        assert!(!ctrl.has_qwen_model());

        let q06_dir = fake_models.join("qwen3-0.6b-int8");
        std::fs::create_dir_all(&q06_dir).unwrap();
        std::fs::write(q06_dir.join("qwen3_decoder.ncnn.bin"), b"sentinel-0.6b").unwrap();
        assert_eq!(
            preferred_auto_linux_qwen_backend(&fake_models),
            Some(QwenBackendSelection::NcnnQwenInt8)
        );
        assert_eq!(
            ctrl.resolved_qwen_backend(),
            Some(QwenBackendSelection::NcnnQwenInt8)
        );
        assert!(ctrl.has_qwen_model());

        let q4b_dir = fake_models.join("qwen3.5-4b-int8");
        std::fs::create_dir_all(&q4b_dir).unwrap();
        std::fs::write(
            q4b_dir.join("qwen3.5_4b_decoder.ncnn.bin"),
            b"sentinel-4b",
        )
        .unwrap();
        assert_eq!(
            preferred_auto_linux_qwen_backend(&fake_models),
            Some(QwenBackendSelection::NcnnQwen35_4bInt8)
        );
        assert_eq!(
            ctrl.resolved_qwen_backend(),
            Some(QwenBackendSelection::NcnnQwen35_4bInt8),
            "installing qwen3.5-4b-int8 must immediately upgrade Auto backend above 0.6B"
        );

        let q2b_dir = fake_models.join("qwen3.5-2b-int8");
        std::fs::create_dir_all(&q2b_dir).unwrap();
        std::fs::write(
            q2b_dir.join("qwen3.5_2b_decoder.ncnn.bin"),
            b"sentinel-2b",
        )
        .unwrap();
        assert_eq!(
            preferred_auto_linux_qwen_backend(&fake_models),
            Some(QwenBackendSelection::NcnnQwen35_2bInt8)
        );
        assert_eq!(
            ctrl.resolved_qwen_backend(),
            Some(QwenBackendSelection::NcnnQwen35_2bInt8),
            "installing qwen3.5-2b-int8 must select the latency-Pareto 2B bundle for Auto"
        );
        assert_eq!(
            detect_installed_linux_qwen_backends(&fake_models),
            vec![
                "ncnn-qwen3-0.6b-int8".to_owned(),
                "ncnn-qwen3.5-2b-int8".to_owned(),
                "ncnn-qwen3.5-4b-int8".to_owned(),
            ]
        );

        ctrl.set_qwen_backend(QwenBackendSelection::NcnnQwenInt8)
            .unwrap();
        assert_eq!(ctrl.qwen_backend(), QwenBackendSelection::NcnnQwenInt8);
        assert_eq!(
            ctrl.resolved_qwen_backend(),
            Some(QwenBackendSelection::NcnnQwenInt8)
        );
        assert!(ctrl
            .set_qwen_backend(QwenBackendSelection::CoreMlQwen3_4bAne)
            .is_err());

        let asr06 = fake_models.join("qwen3-asr-0.6b-int8");
        let asr17 = fake_models.join("qwen3-asr-1.7b-int8");
        std::fs::create_dir_all(&asr06).unwrap();
        std::fs::create_dir_all(&asr17).unwrap();
        std::fs::write(asr06.join("qwen3_asr_decoder.ncnn.bin"), b"asr06").unwrap();
        std::fs::write(asr17.join("qwen3_asr_decoder.ncnn.bin"), b"asr17").unwrap();
        assert_eq!(
            detect_installed_linux_asr_models(&fake_models),
            vec![
                AsrModelSelection::NcnnQwen3Asr0_6bInt8.as_slug().to_owned(),
                AsrModelSelection::NcnnQwen3Asr1_7bInt8.as_slug().to_owned(),
            ]
        );

        let _ = std::fs::remove_dir_all(&fake_models);
    }

    #[test]
    fn download_model_stages_atomically_via_curl_verifies_min_bytes_and_converges_idempotently() {
        use voxflow_types::QwenBackendSelection;

        use crate::debug_inspector::{
            download_optional_model_bundle_from_mirror, is_linux_qwen_backend_installed,
            DownloadableModelBundle,
        };

        let mirror_root = unique_temp_dir("mock-modelzoo");
        let target_models = unique_temp_dir("target-models");
        let bundle = DownloadableModelBundle::Qwen35_2bInt8;
        let mirror_bundle_dir = mirror_root.join(bundle.mirror_subdir());
        std::fs::create_dir_all(&mirror_bundle_dir).unwrap();
        let mirror_url = format!("file://{}", mirror_root.display());

        for &(file_name, _) in bundle.files() {
            let payload = if file_name.ends_with(".ncnn.param") {
                b"7767517\n1 1\n".to_vec()
            } else {
                vec![0xAB_u8; 32]
            };
            std::fs::write(mirror_bundle_dir.join(file_name), payload).unwrap();
        }

        let too_small = download_optional_model_bundle_from_mirror(
            bundle,
            &target_models,
            &mirror_url,
            true,
            true,
        );
        assert!(
            too_small.is_err(),
            "files below production min_bytes must be rejected"
        );
        assert!(!target_models.join(bundle.target_subdir()).exists());
        assert_eq!(std::fs::read_dir(&target_models).unwrap().count(), 0);

        std::fs::write(
            mirror_bundle_dir.join("qwen3.5_2b_decoder.ncnn.param"),
            b"<html>404 Not Found</html>",
        )
        .unwrap();
        let bad_magic = download_optional_model_bundle_from_mirror(
            bundle,
            &target_models,
            &mirror_url,
            false,
            true,
        );
        assert!(
            bad_magic.is_err(),
            "corrupt .ncnn.param magic must be rejected"
        );
        assert_eq!(std::fs::read_dir(&target_models).unwrap().count(), 0);

        std::fs::write(
            mirror_bundle_dir.join("qwen3.5_2b_decoder.ncnn.param"),
            b"7767517\n2 2\n",
        )
        .unwrap();
        let first = download_optional_model_bundle_from_mirror(
            bundle,
            &target_models,
            &mirror_url,
            false,
            true,
        )
        .expect("atomic curl download succeeded");
        assert!(!first.already_installed);
        assert_eq!(first.files_verified, bundle.files().len());
        assert!(is_linux_qwen_backend_installed(
            &target_models,
            QwenBackendSelection::NcnnQwen35_2bInt8
        ));

        let second = download_optional_model_bundle_from_mirror(
            bundle,
            &target_models,
            &mirror_url,
            false,
            true,
        )
        .expect("idempotent second download succeeded");
        assert!(second.already_installed);
        assert_eq!(second.total_bytes, first.total_bytes);

        let _ = std::fs::remove_dir_all(&mirror_root);
        let _ = std::fs::remove_dir_all(&target_models);
    }

    #[test]
    fn download_model_supports_all_eight_base_and_pareto_bundles_and_inspector_commands() {
        use crate::debug_inspector::{
            download_optional_model_bundle_from_mirror, DownloadableModelBundle,
        };
        use crate::platform_bridge::{
            LinuxInspectorCommand, VfLinuxDebugInspectorCommand,
            VF_LINUX_INSPECTOR_CMD_RUN_EVAL, VF_LINUX_INSPECTOR_CMD_SAVE_FEEDBACK,
            VF_LINUX_INSPECTOR_CMD_UPLOAD_HF, VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN35_2B,
            VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN35_4B,
            VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_0_6B,
            VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_1_7B,
        };

        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_0_6B),
            Some(LinuxTrayAction::DownloadModel(
                DownloadableModelBundle::Qwen3Asr0_6bInt8
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN3_ASR_1_7B),
            Some(LinuxTrayAction::DownloadModel(
                DownloadableModelBundle::Qwen3Asr1_7bInt8
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN35_2B),
            Some(LinuxTrayAction::DownloadModel(
                DownloadableModelBundle::Qwen35_2bInt8
            ))
        );
        assert_eq!(
            LinuxTrayAction::from_tag(VF_LINUX_TRAY_ACTION_DOWNLOAD_QWEN35_4B),
            Some(LinuxTrayAction::DownloadModel(
                DownloadableModelBundle::Qwen35_4bInt8
            ))
        );

        let all_bundles = [
            ("silero-vad", DownloadableModelBundle::SileroVad),
            ("sense-voice-int8", DownloadableModelBundle::SenseVoiceInt8),
            ("qwen3-0.6b-int8", DownloadableModelBundle::Qwen3_0_6bInt8),
            (
                "streaming-zipformer-small",
                DownloadableModelBundle::StreamingZipformerSmall,
            ),
            ("qwen3-asr-0.6b-int8", DownloadableModelBundle::Qwen3Asr0_6bInt8),
            ("qwen3-asr-1.7b-int8", DownloadableModelBundle::Qwen3Asr1_7bInt8),
            ("qwen3.5-2b-int8", DownloadableModelBundle::Qwen35_2bInt8),
            ("qwen3.5-4b-int8", DownloadableModelBundle::Qwen35_4bInt8),
        ];

        let mirror_root = unique_temp_dir("mock-all-bundles");
        let target_models = unique_temp_dir("target-all-bundles");
        let mirror_url = format!("file://{}", mirror_root.display());

        for (slug, bundle) in all_bundles {
            assert_eq!(DownloadableModelBundle::from_slug(slug).unwrap(), bundle);
            assert_eq!(bundle.as_slug(), slug);
            let dir = mirror_root.join(bundle.mirror_subdir());
            std::fs::create_dir_all(&dir).unwrap();
            for &(fname, _) in bundle.files() {
                let body = if fname.ends_with(".ncnn.param") {
                    b"7767517\n1 1\n".to_vec()
                } else {
                    vec![0x5A_u8; 24]
                };
                std::fs::write(dir.join(fname), body).unwrap();
            }
            let rep = download_optional_model_bundle_from_mirror(
                bundle,
                &target_models,
                &mirror_url,
                false,
                true,
            )
            .expect("download bundle from local mock mirror");
            assert!(!rep.already_installed);
            assert_eq!(rep.files_verified, bundle.files().len());
            assert!(target_models.join(slug).is_dir());
        }

        let mut raw_cmd = VfLinuxDebugInspectorCommand {
            cmd_tag: VF_LINUX_INSPECTOR_CMD_RUN_EVAL,
            utterance_id: 9,
            include_app_context: true,
            ..VfLinuxDebugInspectorCommand::default()
        };
        for (idx, &b) in b"expected text".iter().enumerate() {
            raw_cmd.expected_utf8[idx] = b as core::ffi::c_char;
        }
        for (idx, &b) in b"http://127.0.0.1:3425/v1".iter().enumerate() {
            raw_cmd.magpie_url_utf8[idx] = b as core::ffi::c_char;
        }
        assert_eq!(
            raw_cmd.into_domain(),
            Some(LinuxInspectorCommand::RunMultiModelEval {
                utterance_id: 9,
                expected_transcript: "expected text".to_owned(),
                magpie_url: "http://127.0.0.1:3425/v1".to_owned(),
                magpie_models: String::new(),
            })
        );

        raw_cmd.cmd_tag = VF_LINUX_INSPECTOR_CMD_SAVE_FEEDBACK;
        assert!(matches!(
            raw_cmd.into_domain(),
            Some(LinuxInspectorCommand::SaveFeedbackCase {
                utterance_id: 9,
                include_app_context: true,
                upload_hf: false,
                ..
            })
        ));
        raw_cmd.cmd_tag = VF_LINUX_INSPECTOR_CMD_UPLOAD_HF;
        assert!(matches!(
            raw_cmd.into_domain(),
            Some(LinuxInspectorCommand::SaveFeedbackCase {
                utterance_id: 9,
                include_app_context: true,
                upload_hf: true,
                ..
            })
        ));

        let _ = std::fs::remove_dir_all(&mirror_root);
        let _ = std::fs::remove_dir_all(&target_models);
    }

    #[test]
    fn no_double_conditioning_on_captured_mic_wavs_while_conditioning_raw_bean_and_raw_wav() {
        use voxflow_audio::{compute_rms, encode_wav_bytes, WavSampleFormat};
        use voxflow_core::Decibels;

        use crate::debug_inspector::{
            run_wav_ab_matrix_with_options, should_condition_eval_audio,
        };

        assert!(!should_condition_eval_audio(Path::new("/tmp/utt-1-mic.wav"), false));
        assert!(!should_condition_eval_audio(Path::new("/tmp/utt-2-bean.wav"), false));
        assert!(!should_condition_eval_audio(
            Path::new("/tmp/dsp_in_16k.flac"),
            false
        ));
        assert!(!should_condition_eval_audio(Path::new("/tmp/zh.wav"), false));

        assert!(should_condition_eval_audio(
            Path::new("/tmp/utt-2-bean-raw.wav"),
            false
        ));
        assert!(should_condition_eval_audio(
            Path::new("/tmp/raw_mic_16k.flac"),
            false
        ));
        assert!(should_condition_eval_audio(Path::new("/tmp/zh.wav"), true));

        let _env_guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = ensure_test_models_dir();
        let data_dir = unique_temp_dir("ab-cond-data");
        std::env::set_var(ENV_DATA_DIR, &data_dir);

        let quiet_speech_like: Vec<f32> = (0..16_000)
            .map(|i| {
                let t = (i as f32) / 16_000.0;
                0.015 * (2.0 * core::f32::consts::PI * 320.0 * t).sin()
            })
            .collect();
        let unconditioned_db = Decibels::from_rms(compute_rms(&quiet_speech_like)).as_f32();

        let wav_bytes = encode_wav_bytes(
            &quiet_speech_like,
            SampleRateHz::PCM_16KHZ,
            1,
            WavSampleFormat::Pcm16Le,
        )
        .unwrap();
        let cap_mic_path = data_dir.join("utt-1-mic.wav");
        let raw_bean_path = data_dir.join("utt-1-bean-raw.wav");
        std::fs::write(&cap_mic_path, &wav_bytes).unwrap();
        std::fs::write(&raw_bean_path, &wav_bytes).unwrap();

        let mic_rep =
            run_wav_ab_matrix_with_options(&cap_mic_path, Some("org.telegram.desktop"), false)
                .expect("ab-wav on conditioned utt-1-mic.wav");
        assert!(
            !mic_rep.conditioned_audio,
            "utt-1-mic.wav must never be double-conditioned"
        );
        assert!(
            (mic_rep.conditioned_rms_dbfs - unconditioned_db).abs() < 0.25,
            "conditioned_rms_dbfs changed unexpectedly ({:.2} vs {:.2})",
            mic_rep.conditioned_rms_dbfs,
            unconditioned_db
        );

        let raw_bean_rep =
            run_wav_ab_matrix_with_options(&raw_bean_path, Some("org.telegram.desktop"), false)
                .expect("ab-wav on raw utt-1-bean-raw.wav");
        assert!(
            raw_bean_rep.conditioned_audio,
            "utt-1-bean-raw.wav must receive VoxtConditioningChain"
        );
        assert!(
            (raw_bean_rep.conditioned_rms_dbfs - mic_rep.conditioned_rms_dbfs).abs() > 1.5,
            "VoxtConditioningChain AGC must measurably alter quiet raw Bean signal RMS ({:.2} vs {:.2})",
            raw_bean_rep.conditioned_rms_dbfs,
            mic_rep.conditioned_rms_dbfs
        );

        let forced_raw_rep =
            run_wav_ab_matrix_with_options(&cap_mic_path, Some("org.telegram.desktop"), true)
                .expect("ab-wav with --raw-wav override");
        assert!(forced_raw_rep.conditioned_audio);

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn debug_capture_record_persists_expected_transcript_eval_cells_and_mock_magpie_pareto_charts()
    {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        use voxflow_core::{PolishResult, PolishTierUsed};
        use voxflow_eval::{save_corpus_manifest, EvalClipManifestEntry};
        use voxflow_types::{AsrModelSelection, AudioCaptureSourceKind, QwenPolishMode};

        use crate::debug_inspector::{
            run_linux_eval_corpus, run_linux_eval_wav, DebugCaptureRecord, DebugCaptureStore,
            LinuxEvalCorpusOptions, LinuxEvalWavOptions, UtteranceCaptureTap,
        };
        use crate::ipc::{ENV_DEBUG_CAPTURE_DIR, ENV_STATE_DIR};

        let _env_guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let models_dir = ensure_test_models_dir();
        let state_dir = unique_temp_dir("eval-state");
        let cap_dir = state_dir.join("debug-captures");
        std::env::set_var(ENV_STATE_DIR, &state_dir);
        std::env::set_var(ENV_DEBUG_CAPTURE_DIR, &cap_dir);

        let zh_wav = models_dir.join("sense-voice-int8/test_wavs/zh.wav");
        let zh_pcm = voxflow_audio::read_wav_16khz_mono(&zh_wav).expect("read zh.wav");

        let mut store = DebugCaptureStore::open(cap_dir.clone());
        let mut tap = UtteranceCaptureTap::new();
        tap.arm_session(
            AudioCaptureSourceKind::LocalMicrophone,
            "org.telegram.desktop".to_owned(),
            AppContextProfile::ProseDocument,
            false,
        );
        tap.push_pcm(&zh_pcm, SampleRateHz::PCM_16KHZ);
        tap.seal_asr(
            AsrModelSelection::NcnnSenseVoiceInt8,
            "开放时间早上9点至下午5点".to_owned(),
            42,
        );
        tap.seal_polish(
            false,
            QwenPolishMode::OffDeterministicOnly,
            &PolishResult {
                polished_text: "开放时间早上9点至下午5点。".to_owned(),
                tier_used: PolishTierUsed::Tier1DeterministicAst,
                latency: Millis::new(1),
                applied_lexicon_terms: Vec::new(),
                stripped_filler_count: 0,
                resolved_backtrack: false,
            },
        );
        let completed = tap
            .take_completed(QwenPolishMode::OffDeterministicOnly)
            .expect("completed utterance");
        let rec = store.record_completed(completed).expect("persist utterance #1");
        assert_eq!(rec.wav_filename, "utt-1-mic.wav");

        let mut legacy_val = serde_json::to_value(&rec).unwrap();
        let obj = legacy_val.as_object_mut().unwrap();
        obj.remove("expected_transcript");
        obj.remove("error_tags");
        obj.remove("saved_case_dir");
        obj.remove("hf_dataset_url");
        obj.remove("last_chart_html_path");
        obj.remove("eval_cells");
        let legacy_parsed: DebugCaptureRecord =
            serde_json::from_value(legacy_val).expect("backwards-compatible DebugCaptureRecord");
        assert!(legacy_parsed.expected_transcript.is_empty());
        assert!(legacy_parsed.eval_cells.is_empty());

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock Magpie HTTP server");
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut req_buf = Vec::new();
                let mut chunk = [0_u8; 4_096];
                let mut hdr_end = None;
                let mut content_len = 0_usize;
                loop {
                    let Ok(n) = stream.read(&mut chunk) else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    req_buf.extend_from_slice(&chunk[..n]);
                    if hdr_end.is_none() {
                        if let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            hdr_end = Some(pos);
                            let hdr = String::from_utf8_lossy(&req_buf[..pos]);
                            for ln in hdr.lines() {
                                if let Some((k, v)) = ln.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(pos) = hdr_end {
                        if req_buf.len() >= pos + 4 + content_len {
                            break;
                        }
                    }
                }
                let req_line = String::from_utf8_lossy(&req_buf)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned();
                let body = if req_line.starts_with("POST /v1/audio/transcriptions ") {
                    r#"{"text":"开放时间早上9点至下午5点","language":"zh"}"#
                } else {
                    r#"{"choices":[{"message":{"content":"开放时间早上9点至下午5点。"}}]}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let eval_rep = run_linux_eval_wav(&LinuxEvalWavOptions {
            wav_path: PathBuf::from(&rec.wav_path),
            app_id: Some("org.telegram.desktop".to_owned()),
            raw_unconditioned: false,
            expected_transcript: Some("开放时间早上9点至下午5点。".to_owned()),
            asr_specs: vec![
                "ncnn-sense-voice-int8".to_owned(),
                "magpie:openai/gpt-4o-transcribe".to_owned(),
            ],
            polish_specs: vec![
                "bypass".to_owned(),
                "deterministic".to_owned(),
                "magpie:openai/gpt-4.1-mini".to_owned(),
            ],
            magpie_url: Some(format!("http://{addr}/v1")),
            magpie_key: Some("magpie-voxflow".to_owned()),
            svg_out: None,
            html_out: None,
            models_dir: Some(models_dir.clone()),
            utterance_id_hint: None,
            skip_capture_store_persist: false,
        })
        .expect("run subset + mock-Magpie eval-wav");

        server.join().expect("join mock Magpie server");

        assert!(
            !eval_rep.conditioned_audio,
            "utt-1-mic.wav must not be double-conditioned during eval-wav"
        );
        assert_eq!(eval_rep.utterance_report.cells.len(), 6);
        assert!(eval_rep
            .utterance_report
            .cells
            .iter()
            .any(|c| !c.weights.is_cloud_reference && c.metrics.is_some()));
        assert!(eval_rep
            .utterance_report
            .cells
            .iter()
            .any(|c| c.weights.is_cloud_reference && c.metrics.as_ref().unwrap().zero_edit));

        let svg_default = state_dir.join("benchmark-pareto.svg");
        let html_default = state_dir.join("benchmark-pareto.html");
        assert_eq!(PathBuf::from(&eval_rep.svg_path), svg_default);
        assert_eq!(PathBuf::from(&eval_rep.html_path), html_default);
        let svg_body = std::fs::read_to_string(&svg_default).expect("read Pareto SVG");
        let html_body = std::fs::read_to_string(&html_default).expect("read Pareto HTML");
        assert!(svg_body.starts_with("<svg "));
        assert!(svg_body.contains("Magpie 闭源云端参考轨"));
        assert!(html_body.contains("<!doctype html>"));
        assert!(html_body.contains("100% - MER% 上屏准确率"));

        let reopened = DebugCaptureStore::open(cap_dir.clone());
        let persisted = reopened.find_record(1).expect("persisted utterance #1");
        assert_eq!(persisted.expected_transcript, "开放时间早上9点至下午5点。");
        assert_eq!(
            persisted.last_chart_html_path.as_deref(),
            Some(html_default.display().to_string().as_str())
        );
        assert_eq!(persisted.eval_cells.len(), 6);

        let corpus_dir = state_dir.join("mini-corpus");
        std::fs::create_dir_all(&corpus_dir).unwrap();
        std::fs::copy(&rec.wav_path, corpus_dir.join("clip1.wav")).unwrap();
        let (_, sha) = voxflow_eval::sha256_file(&corpus_dir.join("clip1.wav")).unwrap();
        save_corpus_manifest(
            &corpus_dir,
            &[EvalClipManifestEntry {
                clip_id: "clip-1".to_owned(),
                slice: "zh_clean_aishell".to_owned(),
                source: "local_test".to_owned(),
                license: "Apache-2.0".to_owned(),
                commercial_ok: true,
                audio_relpath: "clip1.wav".to_owned(),
                audio_sha256: sha,
                duration_ms: rec.duration_ms,
                lang: "zh-CN".to_owned(),
                context_profile: AppContextProfile::ProseDocument,
                app_name: String::new(),
                app_id: String::new(),
                hotwords: Vec::new(),
                raw_verbatim_ref: None,
                dictation_polished_ref: "开放时间早上9点至下午5点。".to_owned(),
                audio_needs_conditioning: false,
            }],
            false,
        )
        .unwrap();

        let corpus_svg = state_dir.join("corpus-pareto.svg");
        let corpus_html = state_dir.join("corpus-pareto.html");
        let corpus_rep = run_linux_eval_corpus(&LinuxEvalCorpusOptions {
            corpus_dir,
            max_clips: Some(1),
            asr_specs: vec!["ncnn-sense-voice-int8".to_owned()],
            polish_specs: vec!["bypass".to_owned(), "deterministic".to_owned()],
            magpie_url: None,
            magpie_key: None,
            svg_out: Some(corpus_svg.clone()),
            html_out: Some(corpus_html.clone()),
            models_dir: Some(models_dir),
        })
        .expect("run mini corpus eval");
        assert_eq!(corpus_rep.corpus_report.clip_count, 1);
        assert_eq!(corpus_rep.corpus_report.pipelines.len(), 2);
        assert!(corpus_svg.is_file());
        assert!(corpus_html.is_file());

        std::env::remove_var(ENV_DEBUG_CAPTURE_DIR);
        std::env::remove_var(ENV_STATE_DIR);
        let _ = std::fs::remove_dir_all(&state_dir);
    }

    #[test]
    fn save_feedback_case_and_mock_hf_cli_upload_persist_flac_case_json_and_hf_url() {
        use std::os::unix::fs::PermissionsExt;

        use voxflow_core::{PolishResult, PolishTierUsed};
        use voxflow_eval::FeedbackErrorTag;
        use voxflow_types::{AsrModelSelection, AudioCaptureSourceKind, QwenPolishMode};

        use crate::debug_inspector::{
            save_and_optional_upload_feedback_case, DebugCaptureStore, LinuxSaveFeedbackOptions,
            UtteranceCaptureTap,
        };
        use crate::ipc::{ENV_DEBUG_CAPTURE_DIR, ENV_EVAL_SET_DIR, ENV_STATE_DIR};

        let _env_guard = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let state_dir = unique_temp_dir("fb-state");
        let cap_dir = state_dir.join("debug-captures");
        let eval_set_dir = state_dir.join("eval-set");
        std::env::set_var(ENV_STATE_DIR, &state_dir);
        std::env::set_var(ENV_DEBUG_CAPTURE_DIR, &cap_dir);
        std::env::set_var(ENV_EVAL_SET_DIR, &eval_set_dir);

        let pcm: Vec<f32> = (0..3_200)
            .map(|i| 0.3 * ((i as f32) * 0.08).sin())
            .collect();
        let mut store = DebugCaptureStore::open(cap_dir.clone());
        let mut tap = UtteranceCaptureTap::new();
        tap.arm_session(
            AudioCaptureSourceKind::LocalMicrophone,
            "com.todesktop.cursor".to_owned(),
            AppContextProfile::CodeIde {
                language_hint: None,
            },
            false,
        );
        tap.push_pcm(&pcm, SampleRateHz::PCM_16KHZ);
        tap.seal_asr(
            AsrModelSelection::NcnnSenseVoiceInt8,
            "把借口文档推到给特哈布".to_owned(),
            31,
        );
        tap.seal_polish(
            false,
            QwenPolishMode::OffDeterministicOnly,
            &PolishResult {
                polished_text: "把借口文档推到 GitHub。".to_owned(),
                tier_used: PolishTierUsed::Tier1DeterministicAst,
                latency: Millis::new(1),
                applied_lexicon_terms: Vec::new(),
                stripped_filler_count: 0,
                resolved_backtrack: false,
            },
        );
        let done = tap
            .take_completed(QwenPolishMode::OffDeterministicOnly)
            .expect("completed capture");
        let rec = store.record_completed(done).expect("persist capture #1");
        assert_eq!(rec.utterance_id, 1);

        let mock_hf_log = state_dir.join("mock_hf_args.log");
        let mock_hf_bin = state_dir.join("mock-hf");
        let script = format!(
            "#!/usr/bin/env sh\n\
             set -eu\n\
             printf '%s\\n' \"$*\" >> \"{}\"\n\
             if [ \"$1\" = \"auth\" ] && [ \"$2\" = \"whoami\" ]; then\n\
               printf '{{\"name\":\"linuxvaultuser\"}}\\n'\n\
               exit 0\n\
             fi\n\
             if [ \"$1\" = \"upload\" ]; then\n\
               test -f \"$3/dsp_in_16k.flac\"\n\
               test -f \"$3/case.json\"\n\
               test -f \"$3/metadata.jsonl\"\n\
               printf 'uploaded %s -> %s\\n' \"$2\" \"$4\"\n\
               exit 0\n\
             fi\n\
             exit 1\n",
            mock_hf_log.display()
        );
        std::fs::write(&mock_hf_bin, script).unwrap();
        std::fs::set_permissions(&mock_hf_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("VOXFLOW_HF_BIN", &mock_hf_bin);

        let fb_report = save_and_optional_upload_feedback_case(&LinuxSaveFeedbackOptions {
            target: "1".to_owned(),
            expected_transcript: Some("把接口文档推到 GitHub。".to_owned()),
            error_tags: vec![
                FeedbackErrorTag::Homophone,
                FeedbackErrorTag::ZhEnCodeSwitch,
            ],
            notes: "homophone bug with Bearer sk-secret123456789".to_owned(),
            include_app_context: false,
            upload_hf: true,
            hf_repo: None,
            eval_set_dir: Some(eval_set_dir.clone()),
            app_id: None,
        })
        .expect("save feedback case and upload via mock VOXFLOW_HF_BIN");

        std::env::remove_var("VOXFLOW_HF_BIN");

        assert_eq!(fb_report.utterance_id, Some(1));
        assert!(fb_report.saved_case.dsp_audio_path.is_file());
        let flac_head = std::fs::read(&fb_report.saved_case.dsp_audio_path).unwrap();
        assert!(flac_head.starts_with(b"fLaC"));
        assert!(fb_report.saved_case.metadata.app_id.is_empty());
        assert!(fb_report
            .saved_case
            .metadata
            .notes
            .contains("[REDACTED_TOKEN]"));

        let hf = fb_report.hf_upload.expect("HfUploadReceipt present");
        assert_eq!(hf.repo_id, "linuxvaultuser/voxflow-eval-vault");
        assert_eq!(
            hf.dataset_url,
            "https://huggingface.co/datasets/linuxvaultuser/voxflow-eval-vault"
        );
        let hf_log_text = std::fs::read_to_string(&mock_hf_log).unwrap();
        assert!(hf_log_text.contains("auth whoami"));
        assert!(hf_log_text.contains("--type dataset --private"));

        let reopened = DebugCaptureStore::open(cap_dir);
        let updated = reopened.find_record(1).expect("reloaded utterance #1");
        assert_eq!(updated.expected_transcript, "把接口文档推到 GitHub。");
        assert_eq!(
            updated.error_tags,
            vec!["homophone".to_owned(), "zh_en_code_switch".to_owned()]
        );
        assert_eq!(
            updated.saved_case_dir.as_deref(),
            Some(fb_report.saved_case.case_dir.display().to_string().as_str())
        );
        assert_eq!(updated.hf_dataset_url.as_deref(), Some(hf.dataset_url.as_str()));

        std::env::remove_var(ENV_EVAL_SET_DIR);
        std::env::remove_var(ENV_DEBUG_CAPTURE_DIR);
        std::env::remove_var(ENV_STATE_DIR);
        let _ = std::fs::remove_dir_all(&state_dir);
    }
}
