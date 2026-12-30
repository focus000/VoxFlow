#![forbid(unsafe_code)]

//! Pure-Rust sans-I/O Anker Soundcore Work (model D3200) BLE protocol, P-256 ECDH / HKDF /
//! AES-256-CTR crypto, `16 kHz` Opus + DSP audio pipeline, atomic pairing store, and deterministic
//! session controller.

pub mod advertisement;
pub mod audio;
pub mod controller;
pub mod crypto;
pub mod frame;
pub mod protocol;
pub mod store;

pub use advertisement::{
    combine_company_id_and_payload, has_d3200_manufacturer_signature, is_d3200_discovery,
    matches_d3200_name, matches_d3200_service_uuid, parse_company_manufacturer_data,
    parse_manufacturer_bytes, BeanAdvertisement, D3200_NOTIFY_CHAR_UUID, D3200_SERVICE_UUID,
    D3200_WRITE_CHAR_UUID,
};
pub use audio::{BeanAudioPipeline, DecodedBeanAudioFrame, BEAN_PCM_FRAME_SAMPLES_16K};
pub use controller::{BeanController, BeanDriveOutcome, BeanHostAction, BeanTransportCmd};
pub use crypto::{
    aes_256_ctr_apply, audio_slice_iv, decrypt_audio_slice, derive_hkdf_key,
    generate_random_account_id, generate_random_nonce, unwrap_file_key, P256KeyPair,
    P256_SHARED_SECRET_LEN, P256_UNCOMPRESSED_PUBKEY_LEN, WRAPPED_FILE_KEY_LEN,
};
pub use frame::{
    additive_checksum, encode_tx_frame, BeanFrameAssembler, RxFrame, MAX_ASSEMBLER_BUFFER_BYTES,
    MIN_FRAME_LEN, RX_MAGIC, TX_MAGIC,
};
pub use protocol::{
    decode_battery_pct, encode_account_email, encode_audio_control, encode_connection_auth,
    encode_delete_file, encode_encryption_handshake, encode_file_list, encode_get_device_info,
    encode_secure_bind, encode_start_file_transfer, encode_sync_time,
    encode_transfer_complete_ack, parse_audio_slices, parse_auth_reply, parse_battery_level_push,
    parse_bind_confirmation, parse_charging_push, parse_device_info, parse_file_head,
    parse_file_list_frame, parse_handshake_reply, parse_recording_started, parse_transfer_done,
    AudioControl, AuthReplyCode, BatteryLevelPush, ChargingPush, EcdhPeerReply, FileListEntry,
    FileListOutcome, ParsedAudioSlice, ParsedDeviceInfo, ParsedFileHead, ParsedFileList,
    ParsedTransferDone, RecordingStartedEvent, FILE_WIRE_SIZE_IN_PROGRESS, OPUS_PACKET_WIRE_LEN,
    TRANSPORT_SLICE_UNIT_LEN,
};
pub use store::{BeanPairingStore, BEAN_PAIRING_FILENAME};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use voxflow_core::VoxOrchestrator;
    use voxflow_types::{
        AppContextProfile, BeanBindingCredentials, BeanMac, BeanPhaseTag, InjectionOutcome,
        LexiconEntry, Millis, RawTranscript, SampleRateHz, SpeechEngine, SurroundingContext,
        TextInjector, VoxResult,
    };

    const REAL_0488_INFO_RECORDING_TRUE_HEX: &str = concat!(
        "09FF00000101014B00",
        "01090130342E383833323030303037663164336539663466",
        "00F1A3038085A30300312E322E3207212121212121320001",
        "00000130332E30360100544D7A6700000039"
    );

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

    const REAL_0488_FILE_LIST_OPEN_80B_HEX: &str = concat!(
        "09FF0000011B0E5000",
        "0500",
        "9690746775997467A4A72200",
        "0AA0776731A07767A4970000",
        "174C7A67674C7A6754FB0000",
        "A14C7A67CC4C7A676C9D0000",
        "344D7A67354D7A67A4060000",
        "544D7A672E000000",
        "66"
    );

    const REAL_0488_OPUS_FRAME_HEX: &str = concat!(
        "bc8969551dfbfc0e91c70d123c75e36ca7ca01d7a25152ea21b963e663f3fa4e",
        "abcb21a6b16c4592bad85620995e55437f8f6b2bc6c1cdd60b77e85c5eae846d",
        "e3585a664fa86144290ed9ee9978ff6c4c637b108ee6b5e017f94a01715731d1",
        "f291ee86d07cec90bf115d8b009cc79214592bc61f864df06fe99d66e23427d4",
        "cd6ff47197e78b0586a3c876fd475eac5cf33959121bedba0696b055f77f81cf"
    );

    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

    fn temp_store_dir() -> PathBuf {
        let id = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "voxflow_bean_test_{}_{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn decode_hex(hex: &str) -> Vec<u8> {
        let clean: Vec<u8> = hex
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .collect();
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

    fn device_test_keypair() -> P256KeyPair {
        let mut scalar = [0_u8; 32];
        scalar[31] = 0x07;
        P256KeyPair::from_secret_bytes(&scalar).unwrap()
    }

    fn compute_device_ecdh_reply(
        dev_key: &P256KeyPair,
        host_pubkey: &[u8],
    ) -> ([u8; 65], [u8; 32], [u8; 32]) {
        use p256::ecdh::diffie_hellman;
        use p256::{PublicKey, SecretKey};

        let mut scalar_bytes = [0_u8; 32];
        scalar_bytes[31] = 0x07;
        let secret = SecretKey::from_slice(&scalar_bytes).unwrap();
        let peer = PublicKey::from_sec1_bytes(host_pubkey).unwrap();
        let shared = diffie_hellman(secret.to_nonzero_scalar(), peer.as_affine());
        let mut shared_32 = [0_u8; 32];
        shared_32.copy_from_slice(shared.raw_secret_bytes());
        let session_key = derive_hkdf_key(&shared_32);
        (dev_key.public_key_bytes(), shared_32, session_key)
    }

    fn build_encrypted_file_head_rx(
        file_id: u32,
        session_key: &[u8; 32],
        file_key: &[u8; 32],
        file_nonce: &[u8; 16],
    ) -> Vec<u8> {
        let session_nonce = [0x42_u8; 16];
        let mut plain_key_material = Vec::with_capacity(46);
        plain_key_material.extend_from_slice(b"soundcored3200");
        plain_key_material.extend_from_slice(file_key);
        let wrapped = aes_256_ctr_apply(session_key, &session_nonce, &plain_key_material);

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

    fn collect_written_frames(ctrl: &mut BeanController) -> Vec<Vec<u8>> {
        let mut writes = Vec::new();
        while let Some(cmd) = ctrl.poll_transport_cmd() {
            if let BeanTransportCmd::WriteGatt { data } = cmd {
                writes.push(data);
            }
        }
        writes
    }

    struct CountingSpeechEngine {
        samples_seen: usize,
    }

    impl SpeechEngine for CountingSpeechEngine {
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
                format!("bean samples {}", self.samples_seen),
                false,
            )))
        }

        fn finish_utterance(&mut self) -> VoxResult<RawTranscript> {
            Ok(RawTranscript::from_plain_text(
                format!("committed {} samples", self.samples_seen),
                true,
            ))
        }
    }

    #[derive(Default)]
    struct CapturingInjector {
        commits: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl TextInjector for CapturingInjector {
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
    fn parses_real_0488_device_info_75b_and_file_list_92b_frames() {
        let raw_rec_true = decode_hex(REAL_0488_INFO_RECORDING_TRUE_HEX);
        assert_eq!(raw_rec_true.len(), 75);
        let frame_true = RxFrame::decode_exact(&raw_rec_true).expect("valid 75B checksum");
        assert_eq!((frame_true.cmd_type, frame_true.cmd_id), (0x01, 0x01));
        assert!(frame_true.is_status_ok());

        let info_true = parse_device_info(frame_true.payload()).unwrap();
        assert_eq!(info_true.connect_status, 1);
        assert_eq!(info_true.bean_battery_pct, Some(100));
        assert!(info_true.bean_charging);
        assert_eq!(info_true.firmware_version, "04.88");
        assert_eq!(info_true.serial_number, "3200007f1d3e9f4f");
        assert_eq!(
            info_true.serial_derived_mac(),
            Some(BeanMac::parse_colon_hex("00:7F:1D:3E:9F:4F").unwrap())
        );
        assert_eq!(info_true.total_memory_kb, 0x03A3_F100);
        assert_eq!(info_true.free_memory_kb, 0x03A3_8580);
        assert!(!info_true.case_charging);
        assert_eq!(info_true.case_firmware_version, "1.2.2");
        assert_eq!(info_true.case_battery_pct, Some(80));
        assert_eq!(info_true.case_mac, None);
        assert_eq!(info_true.device_color, Some(0x32));
        assert!(info_true.recording);
        assert_eq!(info_true.wifi_firmware_version, "03.06");
        assert_eq!(info_true.recording_original_time, Some(1_736_068_436));

        let raw_rec_false = decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX);
        assert_eq!(raw_rec_false.len(), 75);
        let frame_false = RxFrame::decode_exact(&raw_rec_false).expect("valid 75B checksum");
        let info_false = parse_device_info(frame_false.payload()).unwrap();
        assert_eq!(info_false.firmware_version, "04.88");
        assert_eq!(info_false.serial_number, "3200007f1d3e9f4f");
        assert_eq!(info_false.bean_battery_pct, Some(100));
        assert_eq!(info_false.case_battery_pct, Some(80));
        assert_eq!(info_false.free_memory_kb, 0x03A3_7000);
        assert!(!info_false.recording);
        assert_eq!(info_false.wifi_firmware_version, "03.06");
        assert_eq!(info_false.recording_original_time, None);

        let raw_list_92 = decode_hex(REAL_0488_FILE_LIST_92B_HEX);
        assert_eq!(raw_list_92.len(), 92);
        let frame_list = RxFrame::decode_exact(&raw_list_92).expect("valid 92B 1B/0E checksum");
        let FileListOutcome::Page(page) = parse_file_list_frame(&frame_list).unwrap() else {
            panic!("expected decoded 1B/0E file list page");
        };
        assert_eq!(page.declared_count, 6);
        assert_eq!(page.files.len(), 6);
        assert_eq!(page.current_transport_file_id, None);
        assert_eq!(page.files[5].file_id, 1_736_068_436);
        assert_eq!(page.files[5].end_time, Some(0x677A_4FDF));
        assert_eq!(page.files[5].duration_ms, 650_200);

        let raw_list_80 = decode_hex(REAL_0488_FILE_LIST_OPEN_80B_HEX);
        assert_eq!(raw_list_80.len(), 80);
        let frame_open = RxFrame::decode_exact(&raw_list_80).unwrap();
        let FileListOutcome::Page(open_page) = parse_file_list_frame(&frame_open).unwrap() else {
            panic!("expected decoded open-recording 1B/0E page");
        };
        assert_eq!(open_page.declared_count, 5);
        assert_eq!(open_page.current_transport_file_id, Some(1_736_068_436));
        assert_eq!(open_page.current_transport_duration, 46);
    }

    #[test]
    fn advertisement_parser_handles_corebluetooth_and_bluez_winrt_company_id() {
        let cb_mfr = [0x00, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F, 0x11, 0x00];
        let adv = parse_manufacturer_bytes(&cb_mfr).expect("parse CoreBluetooth mfr");
        assert_eq!(adv.mac.to_string(), "00:7F:1D:3E:9F:4F");
        assert!(!adv.bound);
        assert!(adv.is_black_model);
        assert_eq!(adv.channel, 1);
        assert!(has_d3200_manufacturer_signature(&adv));

        let bluez_adv =
            parse_company_manufacturer_data(0x7F00, &[0x1D, 0x3E, 0x9F, 0x4F, 0x91, 0x00])
                .expect("parse BlueZ/WinRT company_id + payload");
        assert_eq!(bluez_adv.mac, adv.mac);
        assert!(bluez_adv.bound);

        assert!(matches_d3200_service_uuid(D3200_SERVICE_UUID));
        assert!(matches_d3200_service_uuid("0000F5DA-0000-1000-8000-00805F9B34FB"));
        assert!(matches_d3200_name("Anker soundcore Work"));

        let apple_continuity = [0x4C, 0x00, 0x10, 0x05, 0x01, 0x18, 0x44, 0x22];
        let apple_adv = parse_manufacturer_bytes(&apple_continuity).unwrap();
        assert!(!is_d3200_discovery(None, false, Some(&apple_adv)));
    }

    #[test]
    fn frame_assembler_resyncs_across_splits_corrupt_headers_and_64kib_cap() {
        let mut assembler = BeanFrameAssembler::new();
        let valid1 = decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX);
        let mut bad_csum = valid1.clone();
        *bad_csum.last_mut().unwrap() ^= 0xFF;

        let mut stream = Vec::new();
        stream.extend_from_slice(b"junk_prefix");
        stream.extend_from_slice(&[0x09, 0xFF, 0x00, 0x00, 0x01, 0x01, 0x01, 0x04, 0x00]);
        stream.extend_from_slice(&bad_csum);
        stream.extend_from_slice(&valid1);

        let mut recovered = Vec::new();
        for chunk in stream.chunks(7) {
            recovered.extend(assembler.push_bytes(chunk));
        }
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].raw, valid1);
        assert_eq!(assembler.bad_checksum_count(), 1);

        let mut flood = vec![0x09, 0xFF, 0x00, 0x00, 0x01, 0x1A, 0x08, 0xFF, 0xFF];
        flood.resize(MAX_ASSEMBLER_BUFFER_BYTES + 4_096, 0xAA);
        let _ = assembler.push_bytes(&flood);
        assert!(assembler.buffered_len() <= MAX_ASSEMBLER_BUFFER_BYTES);
        assert!(assembler.bad_checksum_count() >= 2);
        let after_flood = assembler.push_bytes(&valid1);
        assert_eq!(after_flood.len(), 1);
        assert_eq!(after_flood[0].raw, valid1);
    }

    #[test]
    fn ecdh_aes_ctr_unwrap_and_real_0xbc_opus_frame_decode_to_320_conditioned_samples() {
        let mut host_scalar = [0_u8; 32];
        host_scalar[31] = 0x03;
        let host_kp = P256KeyPair::from_secret_bytes(&host_scalar).unwrap();
        let dev_kp = device_test_keypair();
        let (dev_pub, dev_shared, expected_session_key) =
            compute_device_ecdh_reply(&dev_kp, &host_kp.public_key_bytes());

        let derived = host_kp.verify_and_derive_key(&dev_pub, &dev_shared).unwrap();
        assert_eq!(*derived, expected_session_key);

        let file_key = [0x5A_u8; 32];
        let file_nonce = [0x19_u8; 16];
        let head_rx = RxFrame::decode_exact(&build_encrypted_file_head_rx(
            1_736_068_436,
            &derived,
            &file_key,
            &file_nonce,
        ))
        .unwrap();
        let head = parse_file_head(head_rx.payload()).unwrap();
        let unwrapped_key =
            unwrap_file_key(&derived, &head.session_nonce, &head.wrapped_file_key).unwrap();
        assert_eq!(*unwrapped_key, file_key);

        let opus_vec = decode_hex(REAL_0488_OPUS_FRAME_HEX);
        assert_eq!(opus_vec.len(), 160);
        assert_eq!(opus_vec[0], 0xBC);
        let mut opus_160 = [0_u8; 160];
        opus_160.copy_from_slice(&opus_vec);

        let slice_rx = RxFrame::decode_exact(&build_encrypted_slice_rx(
            3,
            0x02,
            &unwrapped_key,
            &head.file_nonce,
            &opus_160,
        ))
        .unwrap();
        let slices = parse_audio_slices(slice_rx.payload()).unwrap();
        assert_eq!(slices.len(), 1);
        assert_eq!(slices[0].sequence, 3);

        let decrypted_opus = decrypt_audio_slice(
            &unwrapped_key,
            &head.file_nonce,
            slices[0].sequence,
            &slices[0].ciphertext,
        )
        .unwrap();
        assert_eq!(decrypted_opus, opus_vec);

        let mut pipeline = BeanAudioPipeline::try_new().unwrap();
        let decoded = pipeline
            .decode_and_condition(&decrypted_opus)
            .expect("decode real D3200 0xBC Opus packet");
        assert_eq!(decoded.pcm_16khz.len(), BEAN_PCM_FRAME_SAMPLES_16K);
        assert!(decoded.pcm_16khz.iter().all(|s| s.is_finite()));
        assert!(decoded.pcm_16khz.iter().any(|s| s.abs() > 1.0e-5));
        for bar in decoded.bars {
            assert!((0.0..=1.0).contains(&bar));
        }

        for _ in 0..3 {
            assert!(pipeline.decode_and_condition(&[0xFF, 0xFF, 0xFF]).is_err());
        }
        assert_eq!(pipeline.consecutive_corrupt_frames(), 0);
        let recovered = pipeline.decode_and_condition(&decrypted_opus).unwrap();
        assert_eq!(recovered.pcm_16khz.len(), BEAN_PCM_FRAME_SAMPLES_16K);
    }

    #[test]
    fn one_click_pair_and_ble_rpa_uuid_rotation_reconnect_via_manufacturer_mac() {
        let dir = temp_store_dir();
        let store = BeanPairingStore::in_dir(&dir);
        let mut ctrl = BeanController::try_new(store.clone()).unwrap();
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::Unpaired);
        assert!(!ctrl.is_ready_for_capture());

        ctrl.pair_one_click(Millis::new(1_000));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::Scanning);
        assert_eq!(ctrl.poll_transport_cmd(), Some(BeanTransportCmd::StartScan));

        let mfr = [0x00, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F, 0x11, 0x00];
        ctrl.on_discovered(
            "AF8C19E3-87CF-0C9B-BC19-D6E8DF3E79C3",
            None,
            -35,
            true,
            &mfr,
            Millis::new(1_100),
        );
        let mut orch = VoxOrchestrator::default();
        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(1_450));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::Connecting);
        assert_eq!(ctrl.poll_transport_cmd(), Some(BeanTransportCmd::StopScan));
        assert_eq!(
            ctrl.poll_transport_cmd(),
            Some(BeanTransportCmd::Connect {
                mac: BeanMac::parse_colon_hex("00:7F:1D:3E:9F:4F").unwrap(),
                peripheral_hint: Some("AF8C19E3-87CF-0C9B-BC19-D6E8DF3E79C3".to_owned()),
            })
        );

        ctrl.on_connected("AF8C19E3-87CF-0C9B-BC19-D6E8DF3E79C3", 185, Millis::new(1_600));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::Handshaking);
        let writes = collect_written_frames(&mut ctrl);
        assert_eq!(writes, vec![encode_get_device_info()]);

        ctrl.on_gatt_notify(
            &decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            Millis::new(1_650),
        );
        let ecdh_writes = collect_written_frames(&mut ctrl);
        assert_eq!(ecdh_writes.len(), 1);
        assert_eq!((ecdh_writes[0][5], ecdh_writes[0][6]), (0x2E, 0x01));
        let host_pub = &ecdh_writes[0][9..74];
        let dev_kp = device_test_keypair();
        let (dev_pub, dev_shared, _) = compute_device_ecdh_reply(&dev_kp, host_pub);
        let mut hs_payload = Vec::with_capacity(97);
        hs_payload.extend_from_slice(&dev_pub);
        hs_payload.extend_from_slice(&dev_shared);
        ctrl.on_gatt_notify(
            &build_rx_frame(0x01, 0x2E, 0x01, &hs_payload),
            Millis::new(1_700),
        );

        let probe_writes = collect_written_frames(&mut ctrl);
        assert_eq!(probe_writes, vec![encode_file_list(0, true)]);
        ctrl.on_gatt_notify(&decode_hex(REAL_0488_FILE_LIST_92B_HEX), Millis::new(1_750));

        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::ReadyIdle);
        assert!(ctrl.is_ready_for_capture());
        let saved = store.load().unwrap().expect("persisted BeanPairingRecord");
        assert_eq!(saved.mac.to_string(), "00:7F:1D:3E:9F:4F");
        assert_eq!(saved.firmware_version, "04.88");

        ctrl.on_disconnected(Millis::new(5_000));
        assert!(!ctrl.is_ready_for_capture());
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::Scanning);
        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(5_600));
        assert_eq!(ctrl.poll_transport_cmd(), Some(BeanTransportCmd::StartScan));

        let rotated_uuid = "9911AA22-BB33-CC44-DD55-EE6677889900";
        ctrl.on_discovered(rotated_uuid, None, -41, false, &mfr, Millis::new(5_700));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::Connecting);
        assert_eq!(ctrl.poll_transport_cmd(), Some(BeanTransportCmd::StopScan));
        assert_eq!(
            ctrl.poll_transport_cmd(),
            Some(BeanTransportCmd::Connect {
                mac: BeanMac::parse_colon_hex("00:7F:1D:3E:9F:4F").unwrap(),
                peripheral_hint: Some(rotated_uuid.to_owned()),
            })
        );
        assert_eq!(
            store.load().unwrap().unwrap().peripheral_hint.as_deref(),
            Some(rotated_uuid)
        );
    }

    #[test]
    fn unbound_0xfe_runs_0b87_0b88_case_button_bind_and_0xff_enters_auth_locked() {
        let dir = temp_store_dir();
        let store = BeanPairingStore::in_dir(&dir).with_external_auth_paths(Vec::new());
        let mut ctrl = BeanController::try_new(store.clone()).unwrap();
        let mfr = [0x00, 0x7F, 0x1D, 0x3E, 0x9F, 0x4F, 0x11, 0x00];

        ctrl.pair_one_click(Millis::new(1_000));
        let _ = ctrl.poll_transport_cmd();
        ctrl.on_discovered("uuid-bind", Some("soundcore Work"), -38, true, &mfr, Millis::new(1_050));
        let mut orch = VoxOrchestrator::default();
        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(1_400));
        let _ = collect_written_frames(&mut ctrl);

        ctrl.on_connected("uuid-bind", 247, Millis::new(1_500));
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(
            &decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            Millis::new(1_550),
        );
        let hs_tx = collect_written_frames(&mut ctrl);
        let dev_kp = device_test_keypair();
        let (dev_pub, dev_shared, _) = compute_device_ecdh_reply(&dev_kp, &hs_tx[0][9..74]);
        let hs_rx = [dev_pub.as_slice(), dev_shared.as_slice()].concat();
        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x2E, 0x01, &hs_rx), Millis::new(1_600));
        let _ = collect_written_frames(&mut ctrl);

        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x1B, 0x0E, &[0xFE]), Millis::new(1_650));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::AwaitingCaseButton);
        let bind_writes = collect_written_frames(&mut ctrl);
        assert_eq!(bind_writes.len(), 1);
        assert_eq!((bind_writes[0][5], bind_writes[0][6]), (0x0B, 0x87));
        let uid_len = bind_writes[0][10] as usize;
        assert_eq!(uid_len, 40);
        let pubkey_offset = 9 + 2 + uid_len + 4 + 1;
        let bind_host_pub = &bind_writes[0][pubkey_offset..pubkey_offset + 65];

        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x0B, 0x87, &[]), Millis::new(1_700));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::AwaitingCaseButton);

        let (bind_dev_pub, bind_shared, expected_binding_key) =
            compute_device_ecdh_reply(&dev_kp, bind_host_pub);
        let mut confirm_payload = Vec::with_capacity(100);
        confirm_payload.push(0x01);
        confirm_payload.push(0x41);
        confirm_payload.extend_from_slice(&bind_dev_pub);
        confirm_payload.push(0x20);
        confirm_payload.extend_from_slice(&bind_shared);
        ctrl.on_gatt_notify(
            &build_rx_frame(0x00, 0x0B, 0x88, &confirm_payload),
            Millis::new(4_000),
        );

        let auth_writes = collect_written_frames(&mut ctrl);
        assert_eq!(auth_writes.len(), 1);
        assert_eq!((auth_writes[0][5], auth_writes[0][6]), (0x0B, 0x8B));
        let persisted = store.load().unwrap().unwrap();
        let saved_creds = persisted.credentials.expect("persisted binding credentials");
        assert_eq!(saved_creds.decode_key_bytes().unwrap(), expected_binding_key);

        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x0B, 0x8B, &[0x00]), Millis::new(4_050));
        let list_writes = collect_written_frames(&mut ctrl);
        assert_eq!(list_writes, vec![encode_file_list(0, true)]);
        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x1B, 0x0E, &[]), Millis::new(4_100));
        let fallback_1a = collect_written_frames(&mut ctrl);
        assert_eq!(fallback_1a, vec![encode_file_list(0, false)]);
        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x1A, 0x0E, &[]), Millis::new(4_150));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::ReadyIdle);

        let dir_locked = temp_store_dir();
        let store_locked = BeanPairingStore::in_dir(&dir_locked).with_external_auth_paths(Vec::new());
        let mut ctrl_locked = BeanController::try_new(store_locked).unwrap();
        ctrl_locked.on_connected("uuid-locked", 247, Millis::new(1_000));
        let _ = collect_written_frames(&mut ctrl_locked);
        ctrl_locked.on_gatt_notify(
            &decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            Millis::new(1_050),
        );
        let hs2 = collect_written_frames(&mut ctrl_locked);
        let (p2, s2, _) = compute_device_ecdh_reply(&dev_kp, &hs2[0][9..74]);
        let rx2 = [p2.as_slice(), s2.as_slice()].concat();
        ctrl_locked.on_gatt_notify(&build_rx_frame(0x01, 0x2E, 0x01, &rx2), Millis::new(1_100));
        let _ = collect_written_frames(&mut ctrl_locked);
        ctrl_locked.on_gatt_notify(&build_rx_frame(0x01, 0x1B, 0x0E, &[0xFF]), Millis::new(1_150));
        assert_eq!(ctrl_locked.phase_tag(), BeanPhaseTag::AuthLocked);
    }

    #[test]
    fn physical_bean_button_dictation_drains_380ms_tail_commits_and_auto_deletes() {
        let dir = temp_store_dir();
        let store = BeanPairingStore::in_dir(&dir);
        let mut ctrl = BeanController::try_new(store).unwrap();
        let dev_kp = device_test_keypair();

        ctrl.on_connected("uuid-btn", 247, Millis::new(1_000));
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(
            &decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            Millis::new(1_020),
        );
        let hs = collect_written_frames(&mut ctrl);
        let (dev_pub, dev_shared, session_key) = compute_device_ecdh_reply(&dev_kp, &hs[0][9..74]);
        ctrl.on_gatt_notify(
            &build_rx_frame(
                0x01,
                0x2E,
                0x01,
                &[dev_pub.as_slice(), dev_shared.as_slice()].concat(),
            ),
            Millis::new(1_040),
        );
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(&decode_hex(REAL_0488_FILE_LIST_92B_HEX), Millis::new(1_060));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::ReadyIdle);

        let commits = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut orch = VoxOrchestrator::builder()
            .speech_engine(Box::new(CountingSpeechEngine { samples_seen: 0 }))
            .text_injector(Box::new(CapturingInjector {
                commits: std::sync::Arc::clone(&commits),
            }))
            .build();

        let new_file_id: u32 = 1_736_099_900;
        ctrl.on_gatt_notify(
            &build_rx_frame(0x01, 0x1A, 0x06, &new_file_id.to_le_bytes()),
            Millis::new(2_000),
        );
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::StartingStream);
        let req_writes = collect_written_frames(&mut ctrl);
        assert_eq!(
            req_writes,
            vec![encode_start_file_transfer(new_file_id, 0, true)]
        );

        let outcome = ctrl.drive_orchestrator(&mut orch, false, Millis::new(2_005));
        assert!(outcome.button_start_requested);
        orch.trigger_down(
            Millis::new(2_005),
            AppContextProfile::ProseDocument,
            SurroundingContext::default(),
        )
        .unwrap();
        orch.trigger_up(Millis::new(2_020)).unwrap();

        let file_key = [0x33_u8; 32];
        let file_nonce = [0x77_u8; 16];
        ctrl.on_gatt_notify(
            &build_encrypted_file_head_rx(new_file_id, &session_key, &file_key, &file_nonce),
            Millis::new(2_030),
        );
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::StreamingLive);

        let mut opus_160 = [0_u8; 160];
        opus_160.copy_from_slice(&decode_hex(REAL_0488_OPUS_FRAME_HEX));
        for seq in 0..3 {
            ctrl.on_gatt_notify(
                &build_encrypted_slice_rx(seq, 0, &file_key, &file_nonce, &opus_160),
                Millis::new(2_050 + u64::from(seq) * 20),
            );
        }
        let live_out = ctrl.drive_orchestrator(&mut orch, true, Millis::new(2_120));
        assert!(live_out.bean_capturing_audio);

        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x18, 0x82, &[0x00]), Millis::new(3_000));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::DrainingTail);

        ctrl.on_gatt_notify(
            &build_encrypted_slice_rx(3, 0x04, &file_key, &file_nonce, &opus_160),
            Millis::new(3_150),
        );
        let mid_drain = ctrl.drive_orchestrator(&mut orch, true, Millis::new(3_200));
        assert_eq!(mid_drain.phase, BeanPhaseTag::DrainingTail);
        assert!(!mid_drain.button_commit_requested);

        let drained = ctrl.drive_orchestrator(&mut orch, true, Millis::new(3_385));
        assert_eq!(drained.phase, BeanPhaseTag::ReadyIdle);
        assert!(drained.button_commit_requested);
        orch.enter_pressed(Millis::new(3_385)).unwrap();
        assert_eq!(
            commits.lock().unwrap().as_slice(),
            &["committed 1280 samples".to_owned()]
        );

        assert!(collect_written_frames(&mut ctrl).is_empty());
        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(4_600));
        let delete_writes = collect_written_frames(&mut ctrl);
        assert_eq!(delete_writes, vec![encode_delete_file(new_file_id)]);
    }

    #[test]
    fn listen_in_meeting_piggybacks_non_destructively_and_never_sends_1882_or_1a10() {
        let dir = temp_store_dir();
        let store = BeanPairingStore::in_dir(&dir);
        let mut ctrl = BeanController::try_new(store).unwrap();
        let dev_kp = device_test_keypair();

        ctrl.on_connected("uuid-meeting", 247, Millis::new(1_000));
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(
            &decode_hex(REAL_0488_INFO_RECORDING_TRUE_HEX),
            Millis::new(1_020),
        );
        let hs = collect_written_frames(&mut ctrl);
        let (dev_pub, dev_shared, session_key) = compute_device_ecdh_reply(&dev_kp, &hs[0][9..74]);
        ctrl.on_gatt_notify(
            &build_rx_frame(
                0x01,
                0x2E,
                0x01,
                &[dev_pub.as_slice(), dev_shared.as_slice()].concat(),
            ),
            Millis::new(1_040),
        );
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(
            &decode_hex(REAL_0488_FILE_LIST_OPEN_80B_HEX),
            Millis::new(1_060),
        );
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::ReadyIdle);
        assert!(ctrl.telemetry().unwrap().device_recording);

        let mut orch = VoxOrchestrator::builder()
            .speech_engine(Box::new(CountingSpeechEngine { samples_seen: 0 }))
            .build();
        orch.trigger_down(
            Millis::new(2_000),
            AppContextProfile::ProseDocument,
            SurroundingContext::default(),
        )
        .unwrap();

        let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(2_000));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::StartingStream);

        let start_writes = collect_written_frames(&mut ctrl);
        assert_eq!(
            start_writes,
            vec![encode_start_file_transfer(1_736_068_436, 0, true)]
        );

        let file_key = [0x91_u8; 32];
        let file_nonce = [0x24_u8; 16];
        ctrl.on_gatt_notify(
            &build_encrypted_file_head_rx(1_736_068_436, &session_key, &file_key, &file_nonce),
            Millis::new(2_030),
        );
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::StreamingLive);

        let mut opus_160 = [0_u8; 160];
        opus_160.copy_from_slice(&decode_hex(REAL_0488_OPUS_FRAME_HEX));
        ctrl.on_gatt_notify(
            &build_encrypted_slice_rx(10, 0, &file_key, &file_nonce, &opus_160),
            Millis::new(2_050),
        );
        let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(2_060));

        orch.trigger_up(Millis::new(2_600)).unwrap();
        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(2_600));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::DrainingTail);

        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(3_000));
        let mut saw_disconnect = false;
        while let Some(cmd) = ctrl.poll_transport_cmd() {
            match cmd {
                BeanTransportCmd::Disconnect => saw_disconnect = true,
                BeanTransportCmd::WriteGatt { data } => {
                    assert_ne!(
                        (data[5], data[6]),
                        (0x18, 0x82),
                        "ListenInMeeting must never send 18/82 audio control"
                    );
                    assert_ne!(
                        (data[5], data[6]),
                        (0x1A, 0x10),
                        "ListenInMeeting must never send 1A/10 delete"
                    );
                }
                _ => {}
            }
        }
        assert!(
            saw_disconnect,
            "ListenInMeeting must disconnect BLE after 380ms drain to stop 1A/08 stream"
        );
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::Scanning);
    }

    #[test]
    fn auto_imports_external_d3200_auth_json_on_0xff_and_chunks_20b_mtu_fallback() {
        let dir = temp_store_dir();
        let ext_auth_path = dir.join("external_d3200_auth.json");
        let auth_json = r#"{
            "accountId": "0123456789abcdef0123456789abcdef01234567",
            "bindingKeyHex": "101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f",
            "email": "user@example.com"
        }"#;
        std::fs::write(&ext_auth_path, auth_json).unwrap();

        let store = BeanPairingStore::in_dir(&dir).with_external_auth_paths(vec![ext_auth_path]);
        let mut ctrl = BeanController::try_new(store.clone()).unwrap();
        let mut orch = VoxOrchestrator::default();

        ctrl.on_connected("uuid-20b", 20, Millis::new(1_000));
        assert!(collect_written_frames(&mut ctrl).is_empty());

        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(3_550));
        let info_tx = collect_written_frames(&mut ctrl);
        assert_eq!(info_tx, vec![encode_get_device_info()]);

        ctrl.on_gatt_notify(
            &decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            Millis::new(3_600),
        );
        let chunked_ecdh = collect_written_frames(&mut ctrl);
        assert_eq!(chunked_ecdh.len(), 4);
        assert!(chunked_ecdh.iter().all(|c| c.len() <= 20));
        let reassembled_ecdh: Vec<u8> = chunked_ecdh.into_iter().flatten().collect();
        assert_eq!(reassembled_ecdh.len(), 75);

        let dev_kp = device_test_keypair();
        let (dev_pub, dev_shared, _) =
            compute_device_ecdh_reply(&dev_kp, &reassembled_ecdh[9..74]);
        ctrl.on_mtu_updated(247, Millis::new(3_620));
        ctrl.on_gatt_notify(
            &build_rx_frame(
                0x01,
                0x2E,
                0x01,
                &[dev_pub.as_slice(), dev_shared.as_slice()].concat(),
            ),
            Millis::new(3_650),
        );
        let _ = collect_written_frames(&mut ctrl);

        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x1B, 0x0E, &[0xFF]), Millis::new(3_700));
        let auth_tx = collect_written_frames(&mut ctrl);
        assert_eq!(auth_tx.len(), 2);
        assert_eq!((auth_tx[0][5], auth_tx[0][6]), (0x0B, 0x03));
        assert_eq!((auth_tx[1][5], auth_tx[1][6]), (0x0B, 0x8B));

        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x0B, 0x8B, &[0x00]), Millis::new(3_750));
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(&decode_hex(REAL_0488_FILE_LIST_92B_HEX), Millis::new(3_800));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::ReadyIdle);
        let saved = store.load().unwrap().unwrap();
        let saved_creds: BeanBindingCredentials = saved.credentials.unwrap();
        assert_eq!(
            saved_creds.account_id,
            "0123456789abcdef0123456789abcdef01234567"
        );
    }

    #[test]
    fn hot_mic_standby_feeds_preroll_and_unnotified_fallback_never_deletes() {
        let dir = temp_store_dir();
        let store = BeanPairingStore::in_dir(&dir);
        let mut ctrl = BeanController::try_new(store).unwrap();
        let dev_kp = device_test_keypair();

        ctrl.on_connected("uuid-standby", 247, Millis::new(1_000));
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(
            &decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            Millis::new(1_020),
        );
        let hs = collect_written_frames(&mut ctrl);
        let (dev_pub, dev_shared, session_key) = compute_device_ecdh_reply(&dev_kp, &hs[0][9..74]);
        ctrl.on_gatt_notify(
            &build_rx_frame(
                0x01,
                0x2E,
                0x01,
                &[dev_pub.as_slice(), dev_shared.as_slice()].concat(),
            ),
            Millis::new(1_040),
        );
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(&decode_hex(REAL_0488_FILE_LIST_92B_HEX), Millis::new(1_060));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::ReadyIdle);

        let commits = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut orch = VoxOrchestrator::builder()
            .speech_engine(Box::new(CountingSpeechEngine { samples_seen: 0 }))
            .text_injector(Box::new(CapturingInjector {
                commits: std::sync::Arc::clone(&commits),
            }))
            .build();

        ctrl.set_hot_mic_standby(true, Millis::new(2_000)).unwrap();
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::StartingStream);
        let start_tx = collect_written_frames(&mut ctrl);
        assert_eq!(start_tx, vec![encode_audio_control(AudioControl::Start)]);

        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(2_500));
        let fallback_list_tx = collect_written_frames(&mut ctrl);
        assert_eq!(fallback_list_tx, vec![encode_file_list(0, true)]);

        ctrl.on_gatt_notify(&decode_hex(REAL_0488_FILE_LIST_92B_HEX), Millis::new(2_550));
        let transfer_tx = collect_written_frames(&mut ctrl);
        assert_eq!(
            transfer_tx,
            vec![encode_start_file_transfer(1_736_068_436, 0, true)]
        );

        let file_key = [0x66_u8; 32];
        let file_nonce = [0x12_u8; 16];
        ctrl.on_gatt_notify(
            &build_encrypted_file_head_rx(1_736_068_436, &session_key, &file_key, &file_nonce),
            Millis::new(2_600),
        );
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::StreamingLive);

        let mut opus_160 = [0_u8; 160];
        opus_160.copy_from_slice(&decode_hex(REAL_0488_OPUS_FRAME_HEX));
        ctrl.on_gatt_notify(
            &build_encrypted_slice_rx(0, 0x02, &file_key, &file_nonce, &opus_160),
            Millis::new(2_620),
        );
        let idle_standby = ctrl.drive_orchestrator(&mut orch, false, Millis::new(2_630));
        assert!(idle_standby.hot_mic_standby);
        assert!(!idle_standby.bean_capturing_audio);

        orch.trigger_down(
            Millis::new(2_700),
            AppContextProfile::ProseDocument,
            SurroundingContext::default(),
        )
        .unwrap();
        let active_standby = ctrl.drive_orchestrator(&mut orch, true, Millis::new(2_700));
        assert!(active_standby.bean_capturing_audio);
        orch.trigger_up(Millis::new(3_000)).unwrap();
        assert_eq!(
            commits.lock().unwrap().as_slice(),
            &["committed 320 samples".to_owned()]
        );

        ctrl.set_hot_mic_standby(false, Millis::new(3_100)).unwrap();
        let pause_tx = collect_written_frames(&mut ctrl);
        assert_eq!(pause_tx, vec![encode_audio_control(AudioControl::Pause)]);
        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x18, 0x82, &[0x02]), Millis::new(3_120));
        let stop_tx = collect_written_frames(&mut ctrl);
        assert_eq!(stop_tx, vec![encode_audio_control(AudioControl::Stop)]);

        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(5_000));
        for data in collect_written_frames(&mut ctrl) {
            assert_ne!(
                (data[5], data[6]),
                (0x1A, 0x10),
                "fallback-resolved file without 1A/06 proof must never be auto-deleted"
            );
        }
    }

    #[test]
    fn late_1a06_after_450ms_fallback_switches_to_live_file_and_auto_deletes() {
        let dir = temp_store_dir();
        let store = BeanPairingStore::in_dir(&dir);
        let mut ctrl = BeanController::try_new(store).unwrap();
        let dev_kp = device_test_keypair();

        ctrl.on_connected("uuid-cold", 247, Millis::new(1_000));
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(
            &decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            Millis::new(1_020),
        );
        let hs = collect_written_frames(&mut ctrl);
        let (dev_pub, dev_shared, session_key) = compute_device_ecdh_reply(&dev_kp, &hs[0][9..74]);
        ctrl.on_gatt_notify(
            &build_rx_frame(
                0x01,
                0x2E,
                0x01,
                &[dev_pub.as_slice(), dev_shared.as_slice()].concat(),
            ),
            Millis::new(1_040),
        );
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(&decode_hex(REAL_0488_FILE_LIST_92B_HEX), Millis::new(1_060));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::ReadyIdle);

        let commits = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut orch = VoxOrchestrator::builder()
            .speech_engine(Box::new(CountingSpeechEngine { samples_seen: 0 }))
            .text_injector(Box::new(CapturingInjector {
                commits: std::sync::Arc::clone(&commits),
            }))
            .build();

        orch.trigger_down(
            Millis::new(2_000),
            AppContextProfile::ProseDocument,
            SurroundingContext::default(),
        )
        .unwrap();
        orch.trigger_up(Millis::new(2_030)).unwrap();
        let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(2_030));
        assert_eq!(
            collect_written_frames(&mut ctrl),
            vec![encode_audio_control(AudioControl::Start)]
        );

        let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(2_500));
        assert_eq!(
            collect_written_frames(&mut ctrl),
            vec![encode_file_list(0, true)]
        );
        ctrl.on_gatt_notify(&decode_hex(REAL_0488_FILE_LIST_92B_HEX), Millis::new(2_540));
        assert_eq!(
            collect_written_frames(&mut ctrl),
            vec![encode_start_file_transfer(1_736_068_436, 0, true)]
        );

        let old_key = [0x11_u8; 32];
        let old_nonce = [0x22_u8; 16];
        ctrl.on_gatt_notify(
            &build_encrypted_file_head_rx(1_736_068_436, &session_key, &old_key, &old_nonce),
            Millis::new(2_580),
        );
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::StreamingLive);

        let real_new_id: u32 = 1_736_070_111;
        ctrl.on_gatt_notify(
            &build_rx_frame(0x01, 0x1A, 0x06, &real_new_id.to_le_bytes()),
            Millis::new(2_900),
        );
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::StartingStream);
        assert_eq!(
            collect_written_frames(&mut ctrl),
            vec![encode_start_file_transfer(real_new_id, 0, true)]
        );

        let new_key = [0x44_u8; 32];
        let new_nonce = [0x55_u8; 16];
        ctrl.on_gatt_notify(
            &build_encrypted_file_head_rx(real_new_id, &session_key, &new_key, &new_nonce),
            Millis::new(2_940),
        );
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::StreamingLive);

        let mut opus_160 = [0_u8; 160];
        opus_160.copy_from_slice(&decode_hex(REAL_0488_OPUS_FRAME_HEX));
        ctrl.on_gatt_notify(
            &build_encrypted_slice_rx(0, 0x02, &new_key, &new_nonce, &opus_160),
            Millis::new(2_960),
        );
        let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(2_970));

        orch.enter_pressed(Millis::new(3_100)).unwrap();
        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(3_100));
        assert_eq!(
            collect_written_frames(&mut ctrl),
            vec![encode_audio_control(AudioControl::Pause)]
        );
        ctrl.on_gatt_notify(&build_rx_frame(0x01, 0x18, 0x82, &[0x02]), Millis::new(3_130));
        assert_eq!(
            collect_written_frames(&mut ctrl),
            vec![encode_audio_control(AudioControl::Stop)]
        );
        ctrl.on_gatt_notify(
            &build_rx_frame(0x01, 0x1A, 0x0A, &[0, 0, 0, 0, 0, 0xDF, 0xE7, 0x7A, 0x67]),
            Millis::new(3_200),
        );
        assert!(collect_written_frames(&mut ctrl).is_empty());

        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(4_450));
        assert_eq!(
            collect_written_frames(&mut ctrl),
            vec![encode_delete_file(real_new_id)]
        );
    }

    #[test]
    fn raw_opus_pcm_preserves_unconditioned_samples_preroll_overflow_and_password_shield() {
        let opus_vec = decode_hex(REAL_0488_OPUS_FRAME_HEX);
        let mut opus_160 = [0_u8; 160];
        opus_160.copy_from_slice(&opus_vec);

        let mut pipeline = BeanAudioPipeline::try_new().unwrap();
        let first_frame = pipeline.decode_and_condition(&opus_160).unwrap();
        assert_eq!(first_frame.raw_pcm_16khz.len(), BEAN_PCM_FRAME_SAMPLES_16K);
        assert_eq!(first_frame.pcm_16khz.len(), BEAN_PCM_FRAME_SAMPLES_16K);
        assert_ne!(
            first_frame.raw_pcm_16khz, first_frame.pcm_16khz,
            "raw_pcm_16khz must be captured prior to Butterworth/AGC/Limiter conditioning"
        );
        assert!(first_frame.raw_rms_db.as_f32() > -90.0);
        assert_eq!(pipeline.decoded_packets(), 1);
        assert_eq!(pipeline.corrupt_packets(), 0);

        for _ in 0..3 {
            assert!(pipeline.decode_and_condition(&[0xFF, 0xFF, 0xFF]).is_err());
        }
        assert_eq!(pipeline.consecutive_corrupt_frames(), 0);
        let _ = pipeline.decode_and_condition(&opus_160).unwrap();
        assert_eq!(pipeline.decoded_packets(), 2);
        assert_eq!(pipeline.corrupt_packets(), 3);

        let dir = temp_store_dir();
        let store = BeanPairingStore::in_dir(&dir);
        let mut ctrl = BeanController::try_new(store).unwrap();
        let dev_kp = device_test_keypair();

        ctrl.on_connected("uuid-raw-debug", 247, Millis::new(1_000));
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(
            &decode_hex(REAL_0488_INFO_RECORDING_FALSE_HEX),
            Millis::new(1_020),
        );
        let hs = collect_written_frames(&mut ctrl);
        let (dev_pub, dev_shared, session_key) = compute_device_ecdh_reply(&dev_kp, &hs[0][9..74]);
        ctrl.on_gatt_notify(
            &build_rx_frame(
                0x01,
                0x2E,
                0x01,
                &[dev_pub.as_slice(), dev_shared.as_slice()].concat(),
            ),
            Millis::new(1_040),
        );
        let _ = collect_written_frames(&mut ctrl);
        ctrl.on_gatt_notify(&decode_hex(REAL_0488_FILE_LIST_92B_HEX), Millis::new(1_060));
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::ReadyIdle);

        let mut orch = VoxOrchestrator::builder()
            .speech_engine(Box::new(CountingSpeechEngine { samples_seen: 0 }))
            .build();

        ctrl.set_hot_mic_standby(true, Millis::new(2_000)).unwrap();
        let _ = collect_written_frames(&mut ctrl);
        let standby_file_id: u32 = 1_736_088_001;
        ctrl.on_gatt_notify(
            &build_rx_frame(0x01, 0x1A, 0x06, &standby_file_id.to_le_bytes()),
            Millis::new(2_020),
        );
        let _ = collect_written_frames(&mut ctrl);
        let file_key = [0x51_u8; 32];
        let file_nonce = [0x62_u8; 16];
        ctrl.on_gatt_notify(
            &build_encrypted_file_head_rx(standby_file_id, &session_key, &file_key, &file_nonce),
            Millis::new(2_040),
        );
        assert_eq!(ctrl.phase_tag(), BeanPhaseTag::StreamingLive);

        for seq in 0..20_u32 {
            ctrl.on_gatt_notify(
                &build_encrypted_slice_rx(seq, 0x02, &file_key, &file_nonce, &opus_160),
                Millis::new(2_060 + u64::from(seq) * 20),
            );
        }
        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(2_500));
        assert_eq!(
            ctrl.raw_utterance_len(),
            0,
            "idle HotMicStandby must only populate 300ms pre-roll, not raw_utterance_pcm_16k"
        );
        let standby_stats = ctrl.debug_stats();
        assert_eq!(standby_stats.active_file_id, Some(standby_file_id));
        assert_eq!(standby_stats.last_sequence, Some(19));
        assert_eq!(standby_stats.opus_packets_decoded, 20);
        assert_eq!(standby_stats.opus_corrupt_packets, 0);
        assert_eq!(standby_stats.buffered_raw_samples, 0);
        assert!(standby_stats.raw_rms_db.as_f32() > -90.0);
        assert!(standby_stats.conditioned_rms_db.as_f32() > -90.0);

        orch.trigger_down(
            Millis::new(2_600),
            AppContextProfile::ProseDocument,
            SurroundingContext::default(),
        )
        .unwrap();
        for seq in 20..22_u32 {
            ctrl.on_gatt_notify(
                &build_encrypted_slice_rx(seq, 0x02, &file_key, &file_nonce, &opus_160),
                Millis::new(2_600 + u64::from(seq - 20) * 20),
            );
        }
        let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(2_650));
        assert_eq!(
            ctrl.raw_utterance_len(),
            4_800 + 640,
            "active capture must promote 4,800-sample (300ms) raw pre-roll plus 2 live frames"
        );
        orch.trigger_up(Millis::new(2_900)).unwrap();
        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(2_900));
        assert_eq!(ctrl.raw_utterance_len(), 5_440);

        let chunk = ctrl.take_raw_utterance_pcm(320);
        assert_eq!(chunk.len(), 320);
        assert_ne!(chunk, first_frame.pcm_16khz);
        assert_eq!(ctrl.raw_utterance_len(), 5_120);

        orch.trigger_down(
            Millis::new(3_000),
            AppContextProfile::ProseDocument,
            SurroundingContext {
                is_secure_field: true,
                ..SurroundingContext::default()
            },
        )
        .unwrap();
        ctrl.on_gatt_notify(
            &build_encrypted_slice_rx(22, 0x02, &file_key, &file_nonce, &opus_160),
            Millis::new(3_020),
        );
        let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(3_030));
        assert_eq!(
            ctrl.raw_utterance_len(),
            0,
            "Password Shield must immediately purge and suppress raw Bean PCM capture on secure fields"
        );
        orch.cancel(Millis::new(3_050)).unwrap();
        let _ = ctrl.drive_orchestrator(&mut orch, false, Millis::new(3_050));

        orch.trigger_down(
            Millis::new(3_200),
            AppContextProfile::ProseDocument,
            SurroundingContext::default(),
        )
        .unwrap();
        ctrl.on_gatt_notify(
            &build_encrypted_slice_rx(23, 0x02, &file_key, &file_nonce, &opus_160),
            Millis::new(3_220),
        );
        let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(3_230));
        assert_eq!(ctrl.raw_utterance_len(), 320);

        ctrl.set_raw_capture_enabled(false);
        assert_eq!(ctrl.raw_utterance_len(), 0);
        ctrl.on_gatt_notify(
            &build_encrypted_slice_rx(24, 0x02, &file_key, &file_nonce, &opus_160),
            Millis::new(3_250),
        );
        let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(3_260));
        assert_eq!(ctrl.raw_utterance_len(), 0);

        ctrl.set_raw_capture_enabled(true);
        for seq in 25..6_035_u32 {
            ctrl.on_gatt_notify(
                &build_encrypted_slice_rx(seq, 0x02, &file_key, &file_nonce, &opus_160),
                Millis::new(3_300 + u64::from(seq - 25)),
            );
            if seq % 200 == 0 {
                let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(3_300 + u64::from(seq - 25)));
            }
        }
        let _ = ctrl.drive_orchestrator(&mut orch, true, Millis::new(10_000));
        assert_eq!(
            ctrl.raw_utterance_len(),
            16_000 * 120,
            "raw utterance buffer must cap at 1,920,000 samples (120s @ 16 kHz)"
        );

        ctrl.clear_raw_utterance_pcm();
        assert_eq!(ctrl.raw_utterance_len(), 0);
    }
}
