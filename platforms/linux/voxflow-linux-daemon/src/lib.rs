//! Linux Zero-Config Voice Input Method Daemon (`voxflow-linux-daemon`).
//!
//! Wires `voxflow-hw`, `voxflow-audio`, `voxflow-asr` (`ncnn` Silero VAD + StreamingZipformer +
//! SenseVoiceSmall-INT8), `voxflow-ctx`, `voxflow-dict`, `voxflow-polish` (`FastPolishEngine`),
//! `voxflow-bean` (Anker Soundcore Work `D3200` BLE GATT + Opus DSP), and `voxflow-core`
//! (`VoxOrchestrator`) behind a Unix domain socket IPC server for `fcitx5-voxflow` and
//! `ibus-voxflow`, paired with a non-activating Wayland `wlr-layer-shell` / X11 click-through
//! floating capsule HUD, `org.kde.StatusNotifierItem` tray, and BlueZ `org.bluez` `GDBus` adapter.

pub mod bluez_bean;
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
    use voxflow_types::{BeanMac, BeanPairingRecord, BeanPhaseTag};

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

        let mut wire_bytes = serde_json::to_vec(&req_line).expect("json serialize");
        wire_bytes.push(b'\n');
        wire_bytes.extend_from_slice(&encode_binary_request(&req_bin).expect("bin encode"));
        wire_bytes.extend_from_slice(&serde_json::to_vec(&req_bean_pair).unwrap());
        wire_bytes.push(b'\n');
        wire_bytes.extend_from_slice(&encode_binary_request(&req_bean_hot).unwrap());
        wire_bytes.extend_from_slice(&serde_json::to_vec(&req_bean_status).unwrap());
        wire_bytes.push(b'\n');
        wire_bytes.extend_from_slice(&encode_binary_request(&req_bean_unpair).unwrap());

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
}
