use std::collections::{BTreeSet, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

use voxflow_audio::WAVEFORM_BAR_COUNT;
use voxflow_core::{PreRollRingBuffer, VoxOrchestrator};
use voxflow_types::{
    BeanBindingCredentials, BeanCaptureMode, BeanMac, BeanPairingRecord, BeanPhaseTag,
    BeanStreamDebugStats, BeanTelemetry, Decibels, Millis, SampleRateHz, VoxResult,
};
use zeroize::Zeroizing;

use crate::advertisement::{is_d3200_discovery, parse_manufacturer_bytes};
use crate::audio::{BeanAudioPipeline, DecodedBeanAudioFrame};
use crate::crypto::{
    decrypt_audio_slice, generate_random_account_id, generate_random_nonce, unwrap_file_key,
    P256KeyPair,
};
use crate::frame::{BeanFrameAssembler, RxFrame};
use crate::protocol::{
    encode_account_email, encode_audio_control, encode_connection_auth, encode_delete_file,
    encode_encryption_handshake, encode_file_list, encode_get_device_info, encode_secure_bind,
    encode_start_file_transfer, parse_audio_slices, parse_auth_reply, parse_battery_level_push,
    parse_bind_confirmation, parse_charging_push, parse_device_info, parse_file_head,
    parse_file_list_frame, parse_handshake_reply, parse_recording_started, parse_transfer_done,
    AudioControl, AuthReplyCode, FileListOutcome, ParsedDeviceInfo, ParsedFileList,
};
use crate::store::BeanPairingStore;

const ONE_CLICK_SCAN_WINDOW_MS: u64 = 8_000;
const ONE_CLICK_COALESCE_MS: u64 = 300;
const RECONNECT_SCAN_WINDOW_MS: u64 = 5_000;
const CONNECT_TIMEOUT_MS: u64 = 10_000;
const MTU_WAIT_WINDOW_MS: u64 = 2_500;
const HANDSHAKE_STEP_TIMEOUT_MS: u64 = 6_000;
const CASE_BUTTON_BIND_TIMEOUT_MS: u64 = 60_000;
const NEW_FILE_NOTIFY_WAIT_MS: u64 = 450;
const TAIL_DRAIN_WINDOW_MS: u64 = 380;
const PAUSE_ACK_FALLBACK_MS: u64 = 300;
const DELETE_SETTLE_DELAY_MS: u64 = 1_200;
const BUTTON_HOST_LATCH_WINDOW_MS: u64 = 1_500;
const LISTEN_IN_RELINK_BACKOFF_MS: u64 = 150;
const DISCONNECT_INITIAL_BACKOFF_MS: u64 = 500;
const MIN_BLE_WRITE_CHUNK: usize = 20;
const MAX_PENDING_AUDIO_FRAMES: usize = 250;
const MAX_RAW_UTTERANCE_SAMPLES_16K: usize = 16_000 * 120;
const RAW_PREROLL_SAMPLES_16K: usize = 4_800;
const EARLIEST_PLAUSIBLE_EPOCH_MS: u64 = 1_577_836_800_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawBufferState {
    Standby,
    Capturing,
}

struct BeanRawAudioInspector {
    raw_capture_enabled: bool,
    buffer_state: RawBufferState,
    raw_preroll_16k: PreRollRingBuffer,
    raw_utterance_pcm_16k: Vec<f32>,
    last_active_file_id: Option<u32>,
    last_sequence: Option<u32>,
    last_raw_rms_db: Decibels,
    last_conditioned_rms_db: Decibels,
}

impl BeanRawAudioInspector {
    fn new() -> Self {
        Self {
            raw_capture_enabled: true,
            buffer_state: RawBufferState::Standby,
            raw_preroll_16k: PreRollRingBuffer::new(
                SampleRateHz::PCM_16KHZ,
                Millis::PRE_ROLL_WINDOW,
            ),
            raw_utterance_pcm_16k: Vec::new(),
            last_active_file_id: None,
            last_sequence: None,
            last_raw_rms_db: Decibels::SILENCE_FLOOR,
            last_conditioned_rms_db: Decibels::SILENCE_FLOOR,
        }
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.raw_capture_enabled = enabled;
        if !enabled {
            self.purge_raw_buffers();
        }
    }

    fn purge_raw_buffers(&mut self) {
        self.raw_utterance_pcm_16k.clear();
        self.raw_preroll_16k.clear();
        self.buffer_state = RawBufferState::Standby;
    }

    fn reset_all(&mut self) {
        self.purge_raw_buffers();
        self.last_active_file_id = None;
        self.last_sequence = None;
        self.last_raw_rms_db = Decibels::SILENCE_FLOOR;
        self.last_conditioned_rms_db = Decibels::SILENCE_FLOOR;
    }

    fn sync_capture_window(&mut self, active_dictation: bool) {
        if active_dictation {
            if self.buffer_state == RawBufferState::Standby {
                let preroll = self.raw_preroll_16k.drain_recent(RAW_PREROLL_SAMPLES_16K);
                if !preroll.is_empty() {
                    self.append_utterance_samples(&preroll);
                }
                self.buffer_state = RawBufferState::Capturing;
            }
        } else {
            self.buffer_state = RawBufferState::Standby;
        }
    }

    fn ingest_frame_raw_samples(&mut self, active_dictation: bool, raw_pcm_16khz: &[f32]) {
        if active_dictation {
            self.append_utterance_samples(raw_pcm_16khz);
        } else {
            self.raw_preroll_16k.push_samples(raw_pcm_16khz);
        }
    }

    fn append_utterance_samples(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        if samples.len() >= MAX_RAW_UTTERANCE_SAMPLES_16K {
            self.raw_utterance_pcm_16k.clear();
            self.raw_utterance_pcm_16k
                .extend_from_slice(&samples[samples.len() - MAX_RAW_UTTERANCE_SAMPLES_16K..]);
            return;
        }
        let total = self.raw_utterance_pcm_16k.len() + samples.len();
        if total > MAX_RAW_UTTERANCE_SAMPLES_16K {
            let overflow = total - MAX_RAW_UTTERANCE_SAMPLES_16K;
            self.raw_utterance_pcm_16k.drain(..overflow);
        }
        self.raw_utterance_pcm_16k.extend_from_slice(samples);
    }

    fn take_samples(&mut self, max_samples: usize) -> Vec<f32> {
        let take = max_samples.min(self.raw_utterance_pcm_16k.len());
        if take == 0 {
            return Vec::new();
        }
        self.raw_utterance_pcm_16k.drain(..take).collect()
    }
}

/// Downward BLE GATT action emitted by [`BeanController`] for platform transports to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeanTransportCmd {
    StartScan,
    StopScan,
    Connect {
        mac: BeanMac,
        peripheral_hint: Option<String>,
    },
    Disconnect,
    WriteGatt {
        data: Vec<u8>,
    },
}

/// Upward dictation lifecycle request triggered by the physical button on the D3200 recorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeanHostAction {
    ButtonStartDictation,
    ButtonCommitDictation,
}

/// Snapshot returned by [`BeanController::drive_orchestrator`] and [`BeanController::status_snapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeanDriveOutcome {
    pub phase: BeanPhaseTag,
    pub bean_battery_pct: Option<u8>,
    pub case_battery_pct: Option<u8>,
    pub bean_charging: bool,
    pub case_charging: bool,
    pub hot_mic_standby: bool,
    pub bean_capturing_audio: bool,
    pub button_start_requested: bool,
    pub button_commit_requested: bool,
    pub stream_lost: bool,
    pub paired_mac: Option<BeanMac>,
    pub firmware_version: String,
    pub status_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DeletableDictationProof {
    file_id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScanCandidate {
    mac: BeanMac,
    has_real_mac: bool,
    peripheral_id: String,
    rssi: i16,
}

#[derive(Debug, Clone)]
enum ScanMode {
    OneClickPair {
        deadline: Millis,
        first_match_at: Option<Millis>,
        candidates: Vec<ScanCandidate>,
    },
    ReconnectActive {
        deadline: Millis,
        attempt: u32,
    },
    ReconnectBackoff {
        resume_at: Millis,
        attempt: u32,
    },
}

enum HandshakeStep {
    AwaitingMtu {
        deadline: Millis,
    },
    AwaitingDeviceInfo {
        deadline: Millis,
    },
    AwaitingEcdh {
        info: ParsedDeviceInfo,
        telemetry: BeanTelemetry,
        ecdh_key: P256KeyPair,
        deadline: Millis,
    },
    AwaitingAuth {
        info: ParsedDeviceInfo,
        telemetry: BeanTelemetry,
        session_key: Zeroizing<[u8; 32]>,
        deadline: Millis,
    },
    AwaitingFileListProbe {
        info: ParsedDeviceInfo,
        telemetry: BeanTelemetry,
        session_key: Zeroizing<[u8; 32]>,
        deadline: Millis,
    },
}

struct HandshakeContext {
    mac: BeanMac,
    has_confirmed_mac: bool,
    peripheral_id: String,
    max_write_len: usize,
    tried_external_auth: bool,
    use_1a_list: bool,
    step: HandshakeStep,
}

struct CaseBindContext {
    mac: BeanMac,
    peripheral_id: String,
    max_write_len: usize,
    info: ParsedDeviceInfo,
    telemetry: BeanTelemetry,
    session_key: Zeroizing<[u8; 32]>,
    account_id: String,
    bind_key: P256KeyPair,
    deadline: Millis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdleCleanup {
    AwaitingPauseAck {
        proof: Option<DeletableDictationProof>,
        sent_at: Millis,
    },
    AwaitingStopSettle {
        proof: Option<DeletableDictationProof>,
        stop_sent_at: Millis,
    },
    ScheduledDelete {
        proof: DeletableDictationProof,
        send_at: Millis,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonSync {
    AwaitingHostLatch { deadline: Millis },
    HostCapturing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamOrigin {
    HostTrigger,
    BeanButton(ButtonSync),
    StandbyLoop,
}

#[derive(Debug, Clone)]
enum StartingStep {
    AwaitingRecordNotify {
        started_at: Millis,
    },
    AwaitingFallbackFileList {
        deadline: Millis,
    },
    AwaitingFileHead {
        file_id: u32,
        proof: Option<DeletableDictationProof>,
        deadline: Millis,
    },
}

#[derive(Debug, Clone)]
struct StartingFlow {
    mode: BeanCaptureMode,
    origin: StreamOrigin,
    step: StartingStep,
}

struct LiveStream {
    mode: BeanCaptureMode,
    origin: StreamOrigin,
    file_id: u32,
    file_nonce: [u8; 16],
    file_key: Zeroizing<[u8; 32]>,
    proof: Option<DeletableDictationProof>,
    seen_sequences: BTreeSet<u32>,
}

struct TailDrain {
    mode: BeanCaptureMode,
    until: Millis,
    emit_button_commit: bool,
    file_nonce: Option<[u8; 16]>,
    file_key: Option<Zeroizing<[u8; 32]>>,
    proof: Option<DeletableDictationProof>,
    seen_sequences: BTreeSet<u32>,
}

enum ActiveFlow {
    ReadyIdle {
        cleanup: Option<IdleCleanup>,
        awaiting_host_release: bool,
    },
    StartingStream(StartingFlow),
    StreamingLive(LiveStream),
    DrainingTail(TailDrain),
}

struct ConnectedSession {
    mac: BeanMac,
    peripheral_id: String,
    max_write_len: usize,
    telemetry: BeanTelemetry,
    recording_original_time: Option<u32>,
    session_key: Zeroizing<[u8; 32]>,
    use_1a_list: bool,
    known_files: BTreeSet<u32>,
    latest_file_id: Option<u32>,
    flow: ActiveFlow,
}

enum LinkPhase {
    Unpaired {
        timed_out_last_scan: bool,
    },
    Scanning(ScanMode),
    Connecting {
        mac: BeanMac,
        has_confirmed_mac: bool,
        peripheral_hint: Option<String>,
        deadline: Millis,
        from_one_click: bool,
        attempt: u32,
    },
    Handshaking(Box<HandshakeContext>),
    AwaitingCaseButton(Box<CaseBindContext>),
    AuthLocked {
        mac: BeanMac,
        peripheral_id: String,
        max_write_len: usize,
        telemetry: BeanTelemetry,
    },
    Active(Box<ConnectedSession>),
}

/// Deterministic sans-I/O statechart driving Anker Soundcore Work (D3200) pairing, crypto, Opus DSP, and dictation.
pub struct BeanController {
    store: BeanPairingStore,
    paired: Option<BeanPairingRecord>,
    staged_credentials: Option<BeanBindingCredentials>,
    phase: LinkPhase,
    assembler: BeanFrameAssembler,
    audio_pipeline: BeanAudioPipeline,
    transport_cmds: VecDeque<BeanTransportCmd>,
    pending_host_actions: VecDeque<BeanHostAction>,
    pending_audio_frames: VecDeque<DecodedBeanAudioFrame>,
    raw_inspector: BeanRawAudioInspector,
    latest_bars: Option<[f32; WAVEFORM_BAR_COUNT]>,
    pending_stream_lost: bool,
}

impl BeanController {
    /// Creates a [`BeanController`] backed by `store`, auto-entering reconnect scanning if already paired.
    pub fn try_new(store: BeanPairingStore) -> VoxResult<Self> {
        let paired = store.load()?;
        let audio_pipeline = BeanAudioPipeline::try_new()?;
        let mut transport_cmds = VecDeque::new();
        let phase = if paired.is_some() {
            transport_cmds.push_back(BeanTransportCmd::StartScan);
            LinkPhase::Scanning(ScanMode::ReconnectActive {
                deadline: Millis::new(RECONNECT_SCAN_WINDOW_MS),
                attempt: 0,
            })
        } else {
            LinkPhase::Unpaired {
                timed_out_last_scan: false,
            }
        };
        let staged_credentials = paired.as_ref().and_then(|p| p.credentials.clone());

        Ok(Self {
            store,
            paired,
            staged_credentials,
            phase,
            assembler: BeanFrameAssembler::new(),
            audio_pipeline,
            transport_cmds,
            pending_host_actions: VecDeque::new(),
            pending_audio_frames: VecDeque::new(),
            raw_inspector: BeanRawAudioInspector::new(),
            latest_bars: None,
            pending_stream_lost: false,
        })
    }

    /// Returns the current C99-compatible [`BeanPhaseTag`].
    pub fn phase_tag(&self) -> BeanPhaseTag {
        match &self.phase {
            LinkPhase::Unpaired { .. } => BeanPhaseTag::Unpaired,
            LinkPhase::Scanning(_) => BeanPhaseTag::Scanning,
            LinkPhase::Connecting { .. } => BeanPhaseTag::Connecting,
            LinkPhase::Handshaking(_) => BeanPhaseTag::Handshaking,
            LinkPhase::AwaitingCaseButton(_) => BeanPhaseTag::AwaitingCaseButton,
            LinkPhase::AuthLocked { .. } => BeanPhaseTag::AuthLocked,
            LinkPhase::Active(conn) => match conn.flow {
                ActiveFlow::ReadyIdle { .. } => BeanPhaseTag::ReadyIdle,
                ActiveFlow::StartingStream(_) => BeanPhaseTag::StartingStream,
                ActiveFlow::StreamingLive(_) => BeanPhaseTag::StreamingLive,
                ActiveFlow::DrainingTail(_) => BeanPhaseTag::DrainingTail,
            },
        }
    }

    /// Returns `true` iff the bean is connected, authenticated, and ready to capture audio with `0 ms` fallback delay when `false`.
    pub fn is_ready_for_capture(&self) -> bool {
        matches!(self.phase, LinkPhase::Active(_))
    }

    /// Returns the persisted [`BeanPairingRecord`] if paired.
    pub fn pairing_record(&self) -> Option<&BeanPairingRecord> {
        self.paired.as_ref()
    }

    /// Returns live [`BeanTelemetry`] when connected past `01/01`.
    pub fn telemetry(&self) -> Option<&BeanTelemetry> {
        match &self.phase {
            LinkPhase::Handshaking(ctx) => match &ctx.step {
                HandshakeStep::AwaitingEcdh { telemetry, .. }
                | HandshakeStep::AwaitingAuth { telemetry, .. }
                | HandshakeStep::AwaitingFileListProbe { telemetry, .. } => Some(telemetry),
                HandshakeStep::AwaitingMtu { .. } | HandshakeStep::AwaitingDeviceInfo { .. } => {
                    None
                }
            },
            LinkPhase::AwaitingCaseButton(ctx) => Some(&ctx.telemetry),
            LinkPhase::AuthLocked { telemetry, .. } => Some(telemetry),
            LinkPhase::Active(conn) => Some(&conn.telemetry),
            LinkPhase::Unpaired { .. }
            | LinkPhase::Scanning(_)
            | LinkPhase::Connecting { .. } => None,
        }
    }

    /// Pops the next queued [`BeanTransportCmd`] for the OS BLE adapter.
    pub fn poll_transport_cmd(&mut self) -> Option<BeanTransportCmd> {
        self.transport_cmds.pop_front()
    }

    /// Peeks the front queued [`BeanTransportCmd`] without removing it.
    pub fn peek_transport_cmd(&self) -> Option<&BeanTransportCmd> {
        self.transport_cmds.front()
    }

    /// Initiates an 8-second one-click BLE pairing scan for the strongest nearby D3200.
    pub fn pair_one_click(&mut self, now: Millis) {
        self.disconnect_or_stop_active_link();
        self.assembler.reset();
        self.pending_audio_frames.clear();
        self.latest_bars = None;
        self.transport_cmds.push_back(BeanTransportCmd::StartScan);
        self.phase = LinkPhase::Scanning(ScanMode::OneClickPair {
            deadline: now.saturating_add(Millis::new(ONE_CLICK_SCAN_WINDOW_MS)),
            first_match_at: None,
            candidates: Vec::new(),
        });
    }

    /// Unpairs the stored D3200, deletes `bean_pairing_v1.json`, disconnects BLE, and enters [`BeanPhaseTag::Unpaired`].
    pub fn unpair(&mut self, _now: Millis) -> VoxResult<()> {
        self.disconnect_or_stop_active_link();
        self.store.clear()?;
        self.paired = None;
        self.staged_credentials = None;
        self.assembler.reset();
        self.audio_pipeline.reset_counters();
        self.pending_audio_frames.clear();
        self.pending_host_actions.clear();
        self.raw_inspector.reset_all();
        self.latest_bars = None;
        self.pending_stream_lost = false;
        self.phase = LinkPhase::Unpaired {
            timed_out_last_scan: false,
        };
        Ok(())
    }

    /// Enables or disables `HotMicStandby` (`0 ms` pre-roll standby streaming while idle).
    pub fn set_hot_mic_standby(&mut self, enabled: bool, now: Millis) -> VoxResult<()> {
        if let Some(ref mut record) = self.paired {
            record.hot_mic_standby = enabled;
            self.store.save(record)?;
        }
        let mut gatt_writes: Vec<(usize, Vec<u8>)> = Vec::new();
        if let LinkPhase::Active(ref mut conn) = self.phase {
            match (&mut conn.flow, enabled) {
                (
                    ActiveFlow::ReadyIdle {
                        cleanup: None,
                        awaiting_host_release: false,
                    },
                    true,
                ) if !conn.telemetry.device_recording =>
                {
                    let _ = self.audio_pipeline.reset();
                    conn.telemetry.device_recording = true;
                    conn.flow = ActiveFlow::StartingStream(StartingFlow {
                        mode: BeanCaptureMode::HotMicStandby,
                        origin: StreamOrigin::StandbyLoop,
                        step: StartingStep::AwaitingRecordNotify { started_at: now },
                    });
                    gatt_writes.push((
                        conn.max_write_len,
                        encode_audio_control(AudioControl::Start),
                    ));
                }
                (ActiveFlow::StartingStream(st), false)
                    if st.mode == BeanCaptureMode::HotMicStandby =>
                {
                    let proof = match st.step {
                        StartingStep::AwaitingFileHead { proof, .. } => proof,
                        _ => None,
                    };
                    conn.telemetry.device_recording = false;
                    conn.flow = ActiveFlow::ReadyIdle {
                        cleanup: Some(IdleCleanup::AwaitingPauseAck {
                            proof,
                            sent_at: now,
                        }),
                        awaiting_host_release: false,
                    };
                    gatt_writes.push((
                        conn.max_write_len,
                        encode_audio_control(AudioControl::Pause),
                    ));
                }
                (ActiveFlow::StreamingLive(live), false)
                    if live.mode == BeanCaptureMode::HotMicStandby =>
                {
                    let proof = live.proof;
                    conn.telemetry.device_recording = false;
                    conn.flow = ActiveFlow::ReadyIdle {
                        cleanup: Some(IdleCleanup::AwaitingPauseAck {
                            proof,
                            sent_at: now,
                        }),
                        awaiting_host_release: false,
                    };
                    gatt_writes.push((
                        conn.max_write_len,
                        encode_audio_control(AudioControl::Pause),
                    ));
                }
                _ => {}
            }
        }
        for (limit, frame) in gatt_writes {
            self.enqueue_gatt_frame(limit, &frame);
        }
        Ok(())
    }

    /// Imports `d3200-auth.json` or `BeanBindingCredentials` JSON (`accountId` / `bindingKeyHex`) and authenticates.
    pub fn import_credentials_json(&mut self, json_utf8: &str, now: Millis) -> VoxResult<()> {
        let creds: BeanBindingCredentials =
            serde_json::from_str(json_utf8.trim()).map_err(|err| {
                voxflow_types::VoxError::InvalidValue {
                    field: "credentials_json",
                    reason: format!("invalid BeanBindingCredentials JSON: {err}"),
                }
            })?;
        creds.decode_key_bytes()?;
        self.staged_credentials = Some(creds.clone());
        if let Some(ref mut record) = self.paired {
            record.credentials = Some(creds);
            self.store.save(record)?;
        }

        if let LinkPhase::AuthLocked {
            mac,
            peripheral_id,
            max_write_len,
            ..
        } = &self.phase
        {
            let mac = *mac;
            let peripheral_id = peripheral_id.clone();
            let max_write_len = *max_write_len;
            self.phase = LinkPhase::Handshaking(Box::new(HandshakeContext {
                mac,
                has_confirmed_mac: true,
                peripheral_id,
                max_write_len,
                tried_external_auth: true,
                use_1a_list: false,
                step: HandshakeStep::AwaitingDeviceInfo {
                    deadline: now.saturating_add(Millis::new(HANDSHAKE_STEP_TIMEOUT_MS)),
                },
            }));
            self.enqueue_gatt_frame(max_write_len, &encode_get_device_info());
        }
        Ok(())
    }

    /// Processes a BLE peripheral advertisement observation during active scanning.
    pub fn on_discovered(
        &mut self,
        peripheral_id: &str,
        local_name: Option<&str>,
        rssi: i16,
        service_matched: bool,
        mfr_bytes: &[u8],
        now: Millis,
    ) {
        let adv = parse_manufacturer_bytes(mfr_bytes);
        let paired_mac = self.paired.as_ref().map(|p| p.mac);
        let paired_hint = self
            .paired
            .as_ref()
            .and_then(|p| p.peripheral_hint.clone());

        let mut connect_target: Option<(BeanMac, bool, String, bool, u32)> = None;

        if let LinkPhase::Scanning(ref mut scan_mode) = self.phase {
            match scan_mode {
                ScanMode::ReconnectActive { attempt, .. } => {
                    if let Some(target_mac) = paired_mac {
                        let mac_matched = adv.as_ref().map(|a| a.mac) == Some(target_mac);
                        let hint_matched = adv.is_none()
                            && paired_hint.as_deref() == Some(peripheral_id)
                            && is_d3200_discovery(local_name, service_matched, None);
                        if mac_matched || hint_matched {
                            connect_target = Some((
                                target_mac,
                                true,
                                peripheral_id.to_owned(),
                                false,
                                *attempt,
                            ));
                        }
                    }
                }
                ScanMode::OneClickPair {
                    deadline,
                    first_match_at,
                    candidates,
                } => {
                    if is_d3200_discovery(local_name, service_matched, adv.as_ref()) {
                        let (cand_mac, has_real_mac) = match adv {
                            Some(ref a) => (a.mac, true),
                            None => (provisional_mac_from_id(peripheral_id), false),
                        };
                        if let Some(existing) = candidates.iter_mut().find(|c| {
                            c.peripheral_id == peripheral_id
                                || (has_real_mac && c.has_real_mac && c.mac == cand_mac)
                        }) {
                            if rssi > existing.rssi {
                                existing.rssi = rssi;
                            }
                            if has_real_mac {
                                existing.mac = cand_mac;
                                existing.has_real_mac = true;
                            }
                            if !peripheral_id.is_empty() {
                                existing.peripheral_id = peripheral_id.to_owned();
                            }
                        } else {
                            candidates.push(ScanCandidate {
                                mac: cand_mac,
                                has_real_mac,
                                peripheral_id: peripheral_id.to_owned(),
                                rssi,
                            });
                        }

                        let first = *first_match_at.get_or_insert(now);
                        let pick_at = first
                            .saturating_add(Millis::new(ONE_CLICK_COALESCE_MS))
                            .min(*deadline);
                        if now >= pick_at {
                            if let Some(best) = select_strongest_candidate(candidates) {
                                connect_target = Some((
                                    best.mac,
                                    best.has_real_mac,
                                    best.peripheral_id.clone(),
                                    true,
                                    0,
                                ));
                            }
                        }
                    }
                }
                ScanMode::ReconnectBackoff { .. } => {}
            }
        }

        if let Some((mac, has_confirmed_mac, periph, from_one_click, attempt)) = connect_target {
            if let Some(ref mut record) = self.paired {
                if record.mac == mac && !periph.is_empty() {
                    if record.peripheral_hint.as_deref() != Some(periph.as_str()) {
                        record.peripheral_hint = Some(periph.clone());
                        let _ = self.store.save(record);
                    }
                }
            }
            let hint = (!periph.is_empty()).then_some(periph);
            self.transport_cmds.push_back(BeanTransportCmd::StopScan);
            self.transport_cmds.push_back(BeanTransportCmd::Connect {
                mac,
                peripheral_hint: hint.clone(),
            });
            self.phase = LinkPhase::Connecting {
                mac,
                has_confirmed_mac,
                peripheral_hint: hint,
                deadline: now.saturating_add(Millis::new(CONNECT_TIMEOUT_MS)),
                from_one_click,
                attempt,
            };
        }
    }

    /// Notifies the controller that BLE GATT characteristics (`7777` write + `8888` notify) are connected.
    pub fn on_connected(&mut self, peripheral_id: &str, max_write_len: usize, now: Millis) {
        let (mac, has_confirmed_mac, connecting_hint) = match &self.phase {
            LinkPhase::Connecting {
                mac,
                has_confirmed_mac,
                peripheral_hint,
                ..
            } => (*mac, *has_confirmed_mac, peripheral_hint.clone()),
            _ => match self.paired.as_ref() {
                Some(p) => (p.mac, true, p.peripheral_hint.clone()),
                None => (provisional_mac_from_id(peripheral_id), false, None),
            },
        };

        self.assembler.reset();
        let resolved_id = if peripheral_id.is_empty() {
            connecting_hint
                .or_else(|| self.paired.as_ref().and_then(|p| p.peripheral_hint.clone()))
                .unwrap_or_default()
        } else {
            peripheral_id.to_owned()
        };
        let eff_len = max_write_len.max(MIN_BLE_WRITE_CHUNK);

        if max_write_len > MIN_BLE_WRITE_CHUNK {
            self.phase = LinkPhase::Handshaking(Box::new(HandshakeContext {
                mac,
                has_confirmed_mac,
                peripheral_id: resolved_id,
                max_write_len: eff_len,
                tried_external_auth: false,
                use_1a_list: false,
                step: HandshakeStep::AwaitingDeviceInfo {
                    deadline: now.saturating_add(Millis::new(HANDSHAKE_STEP_TIMEOUT_MS)),
                },
            }));
            self.enqueue_gatt_frame(eff_len, &encode_get_device_info());
        } else {
            self.phase = LinkPhase::Handshaking(Box::new(HandshakeContext {
                mac,
                has_confirmed_mac,
                peripheral_id: resolved_id,
                max_write_len: eff_len,
                tried_external_auth: false,
                use_1a_list: false,
                step: HandshakeStep::AwaitingMtu {
                    deadline: now.saturating_add(Millis::new(MTU_WAIT_WINDOW_MS)),
                },
            }));
        }
    }

    /// Updates the negotiated GATT maximum write payload length (`MTU - 3`).
    pub fn on_mtu_updated(&mut self, max_write_len: usize, now: Millis) {
        let eff_len = max_write_len.max(MIN_BLE_WRITE_CHUNK);
        let mut send_info = false;

        match &mut self.phase {
            LinkPhase::Handshaking(ctx) => {
                ctx.max_write_len = eff_len;
                if matches!(ctx.step, HandshakeStep::AwaitingMtu { .. })
                    && max_write_len > MIN_BLE_WRITE_CHUNK
                {
                    ctx.step = HandshakeStep::AwaitingDeviceInfo {
                        deadline: now.saturating_add(Millis::new(HANDSHAKE_STEP_TIMEOUT_MS)),
                    };
                    send_info = true;
                }
            }
            LinkPhase::AwaitingCaseButton(ctx) => {
                ctx.max_write_len = eff_len;
            }
            LinkPhase::AuthLocked {
                max_write_len: slot,
                ..
            } => {
                *slot = eff_len;
            }
            LinkPhase::Active(conn) => {
                conn.max_write_len = eff_len;
            }
            _ => {}
        }

        if send_info {
            self.enqueue_gatt_frame(eff_len, &encode_get_device_info());
        }
    }

    /// Handles BLE link disconnection, flagging mid-dictation stream drops and entering auto-reconnect when paired.
    pub fn on_disconnected(&mut self, now: Millis) {
        let was_active_dictation = matches!(
            &self.phase,
            LinkPhase::Active(conn)
                if match &conn.flow {
                    ActiveFlow::StartingStream(s) => !matches!(s.origin, StreamOrigin::StandbyLoop),
                    ActiveFlow::StreamingLive(s) => !matches!(s.origin, StreamOrigin::StandbyLoop),
                    ActiveFlow::DrainingTail(_) => true,
                    ActiveFlow::ReadyIdle { .. } => false,
                }
        );
        if was_active_dictation {
            self.pending_stream_lost = true;
        }
        self.assembler.reset();
        self.latest_bars = None;
        self.enter_disconnected_state(now, DISCONNECT_INITIAL_BACKOFF_MS, false);
    }

    /// Feeds raw BLE GATT notification bytes from characteristic `00008888-...` into the frame assembler and statechart.
    pub fn on_gatt_notify(&mut self, bytes: &[u8], now: Millis) {
        let frames = self.assembler.push_bytes(bytes);
        for frame in frames {
            self.handle_rx_frame(frame, now);
        }
    }

    /// Returns a point-in-time status snapshot without mutating state or draining host action queues.
    pub fn status_snapshot(&self) -> BeanDriveOutcome {
        let phase = self.phase_tag();
        let telemetry = self.telemetry();
        let hot_mic_standby = self.paired.as_ref().is_some_and(|p| p.hot_mic_standby);
        let bean_capturing_audio = self.is_bean_owning_capture();
        let paired_mac = self
            .paired
            .as_ref()
            .map(|p| p.mac)
            .or_else(|| telemetry.map(|t| t.mac));
        let firmware_version = telemetry
            .map(|t| t.firmware_version.clone())
            .or_else(|| self.paired.as_ref().map(|p| p.firmware_version.clone()))
            .unwrap_or_default();

        BeanDriveOutcome {
            phase,
            bean_battery_pct: telemetry.and_then(|t| t.bean_battery_pct),
            case_battery_pct: telemetry.and_then(|t| t.case_battery_pct),
            bean_charging: telemetry.is_some_and(|t| t.bean_charging),
            case_charging: telemetry.is_some_and(|t| t.case_charging),
            hot_mic_standby,
            bean_capturing_audio,
            button_start_requested: false,
            button_commit_requested: false,
            stream_lost: false,
            paired_mac,
            firmware_version,
            status_text: self.build_status_text(),
        }
    }

    /// Returns live BLE Opus packet counters, active file/sequence metadata, raw vs conditioned RMS dBFS, and buffered raw sample count.
    pub fn debug_stats(&self) -> BeanStreamDebugStats {
        let live_file_id = match &self.phase {
            LinkPhase::Active(conn) => match &conn.flow {
                ActiveFlow::StreamingLive(live) => Some(live.file_id),
                ActiveFlow::StartingStream(st) => match st.step {
                    StartingStep::AwaitingFileHead { file_id, .. } if file_id != 0 => Some(file_id),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        BeanStreamDebugStats {
            active_file_id: live_file_id.or(self.raw_inspector.last_active_file_id),
            last_sequence: self.raw_inspector.last_sequence,
            opus_packets_decoded: self.audio_pipeline.decoded_packets(),
            opus_corrupt_packets: self.audio_pipeline.corrupt_packets(),
            raw_rms_db: self.raw_inspector.last_raw_rms_db,
            conditioned_rms_db: self.raw_inspector.last_conditioned_rms_db,
            buffered_raw_samples: self.raw_inspector.raw_utterance_pcm_16k.len(),
        }
    }

    /// Enables or disables buffering of unconditioned `16 kHz` Opus-decoded raw samples, purging buffered samples immediately when `false`.
    pub fn set_raw_capture_enabled(&mut self, enabled: bool) {
        self.raw_inspector.set_enabled(enabled);
    }

    /// Returns the number of unconditioned `16 kHz` mono `f32` PCM samples currently buffered.
    pub fn raw_utterance_len(&self) -> usize {
        self.raw_inspector.raw_utterance_pcm_16k.len()
    }

    /// Copies and drains up to `max_samples` unconditioned `16 kHz` mono `f32` PCM samples from the front of the utterance buffer.
    pub fn take_raw_utterance_pcm(&mut self, max_samples: usize) -> Vec<f32> {
        self.raw_inspector.take_samples(max_samples)
    }

    /// Clears all buffered unconditioned `16 kHz` raw utterance and pre-roll PCM samples.
    pub fn clear_raw_utterance_pcm(&mut self) {
        self.raw_inspector.purge_raw_buffers();
    }

    /// Advances timers, synchronizes capture start/stop with `host_wants_capture`, and pumps `16 kHz` conditioned PCM into `orchestrator`.
    pub fn drive_orchestrator(
        &mut self,
        orchestrator: &mut VoxOrchestrator,
        host_wants_capture: bool,
        now: Millis,
    ) -> BeanDriveOutcome {
        let is_secure_field = orchestrator.machine().active_is_secure_field();
        let active_dictation = host_wants_capture
            || orchestrator.state().is_capturing_audio()
            || self.is_bean_owning_capture();

        if is_secure_field || !self.raw_inspector.raw_capture_enabled {
            self.raw_inspector.purge_raw_buffers();
        } else {
            self.raw_inspector.sync_capture_window(active_dictation);
        }

        while let Some(frame) = self.pending_audio_frames.pop_front() {
            if !is_secure_field && self.raw_inspector.raw_capture_enabled {
                self.raw_inspector
                    .ingest_frame_raw_samples(active_dictation, &frame.raw_pcm_16khz);
            }
            self.latest_bars = Some(frame.bars);
            if orchestrator.state().is_capturing_audio() {
                orchestrator.set_custom_meter_bars(Some(frame.bars));
                let _ = orchestrator.push_audio(&frame.pcm_16khz, SampleRateHz::PCM_16KHZ, now);
            } else {
                orchestrator.feed_preroll_pcm(&frame.pcm_16khz, SampleRateHz::PCM_16KHZ);
            }
        }

        self.advance_timers(now);

        let wants_capture = host_wants_capture || orchestrator.state().is_capturing_audio();
        self.sync_capture_intent(wants_capture, now);

        let stream_lost = self.pending_stream_lost;
        self.pending_stream_lost = false;
        if stream_lost {
            orchestrator.set_custom_meter_bars(None);
            if orchestrator.state().is_capturing_audio() {
                let _ = orchestrator.mic_disconnected(now);
            }
        } else if !orchestrator.state().is_capturing_audio() {
            orchestrator.set_custom_meter_bars(None);
        } else if let Some(bars) = self.latest_bars {
            if self.is_bean_owning_capture() {
                orchestrator.set_custom_meter_bars(Some(bars));
            }
        }

        let mut button_start_requested = false;
        let mut button_commit_requested = false;
        while let Some(action) = self.pending_host_actions.pop_front() {
            match action {
                BeanHostAction::ButtonStartDictation => button_start_requested = true,
                BeanHostAction::ButtonCommitDictation => button_commit_requested = true,
            }
        }

        let mut outcome = self.status_snapshot();
        outcome.button_start_requested = button_start_requested;
        outcome.button_commit_requested = button_commit_requested;
        outcome.stream_lost = stream_lost;
        outcome
    }

    fn is_bean_owning_capture(&self) -> bool {
        let LinkPhase::Active(ref conn) = self.phase else {
            return false;
        };
        match &conn.flow {
            ActiveFlow::ReadyIdle { .. } => false,
            ActiveFlow::StartingStream(st) => !matches!(st.origin, StreamOrigin::StandbyLoop),
            ActiveFlow::StreamingLive(live) => !matches!(live.origin, StreamOrigin::StandbyLoop),
            ActiveFlow::DrainingTail(_) => true,
        }
    }

    fn build_status_text(&self) -> String {
        match &self.phase {
            LinkPhase::Unpaired {
                timed_out_last_scan: true,
            } => "No Soundcore Work found nearby".to_owned(),
            LinkPhase::Unpaired {
                timed_out_last_scan: false,
            } => "Not paired".to_owned(),
            LinkPhase::Scanning(ScanMode::OneClickPair { .. }) => {
                "Searching for Soundcore Work".to_owned()
            }
            LinkPhase::Scanning(
                ScanMode::ReconnectActive { .. } | ScanMode::ReconnectBackoff { .. },
            ) => "Waiting for Soundcore Work".to_owned(),
            LinkPhase::Connecting { .. } => "Connecting to Soundcore Work".to_owned(),
            LinkPhase::Handshaking(_) => "Verifying Soundcore Work session".to_owned(),
            LinkPhase::AwaitingCaseButton(_) => {
                "Press the Soundcore Work case button to confirm pairing".to_owned()
            }
            LinkPhase::AuthLocked { .. } => {
                "Soundcore Work is bound to another app. Unbind it or import d3200-auth.json"
                    .to_owned()
            }
            LinkPhase::Active(conn) => match &conn.flow {
                ActiveFlow::ReadyIdle { .. } => {
                    if conn.telemetry.device_recording {
                        "Soundcore Work ready in meeting mode".to_owned()
                    } else {
                        "Soundcore Work ready".to_owned()
                    }
                }
                ActiveFlow::StartingStream(_) => "Starting Soundcore Work audio stream".to_owned(),
                ActiveFlow::StreamingLive(live) => match (live.mode, live.origin) {
                    (BeanCaptureMode::HotMicStandby, StreamOrigin::StandbyLoop) => {
                        "Soundcore Work standby ready".to_owned()
                    }
                    (BeanCaptureMode::ListenInMeeting, _) => {
                        "Listening to active Soundcore Work recording".to_owned()
                    }
                    _ => "Streaming live audio from Soundcore Work".to_owned(),
                },
                ActiveFlow::DrainingTail(_) => "Finishing Soundcore Work audio capture".to_owned(),
            },
        }
    }

    fn disconnect_or_stop_active_link(&mut self) {
        match &self.phase {
            LinkPhase::Scanning(
                ScanMode::OneClickPair { .. } | ScanMode::ReconnectActive { .. },
            ) => {
                self.transport_cmds.push_back(BeanTransportCmd::StopScan);
            }
            LinkPhase::Connecting { .. }
            | LinkPhase::Handshaking(_)
            | LinkPhase::AwaitingCaseButton(_)
            | LinkPhase::AuthLocked { .. }
            | LinkPhase::Active(_) => {
                self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
            }
            LinkPhase::Unpaired { .. } | LinkPhase::Scanning(ScanMode::ReconnectBackoff { .. }) => {
            }
        }
    }

    fn enter_disconnected_state(&mut self, now: Millis, backoff_ms: u64, timed_out_one_click: bool) {
        if self.paired.is_some() {
            if backoff_ms == 0 {
                self.transport_cmds.push_back(BeanTransportCmd::StartScan);
                self.phase = LinkPhase::Scanning(ScanMode::ReconnectActive {
                    deadline: now.saturating_add(Millis::new(RECONNECT_SCAN_WINDOW_MS)),
                    attempt: 0,
                });
            } else {
                self.phase = LinkPhase::Scanning(ScanMode::ReconnectBackoff {
                    resume_at: now.saturating_add(Millis::new(backoff_ms)),
                    attempt: 0,
                });
            }
        } else {
            self.phase = LinkPhase::Unpaired {
                timed_out_last_scan: timed_out_one_click,
            };
        }
    }

    fn enqueue_gatt_frame(&mut self, max_write_len: usize, frame: &[u8]) {
        let chunk_size = max_write_len.max(MIN_BLE_WRITE_CHUNK);
        for chunk in frame.chunks(chunk_size) {
            self.transport_cmds.push_back(BeanTransportCmd::WriteGatt {
                data: chunk.to_vec(),
            });
        }
    }

    fn advance_timers(&mut self, now: Millis) {
        let mut gatt_writes: Vec<(usize, Vec<u8>)> = Vec::new();
        let mut disconnect_with_backoff: Option<(u64, bool)> = None;
        let mut connect_pick: Option<ScanCandidate> = None;

        match &mut self.phase {
            LinkPhase::Unpaired { .. } | LinkPhase::AuthLocked { .. } => {}
            LinkPhase::Scanning(scan_mode) => match scan_mode {
                ScanMode::OneClickPair {
                    deadline,
                    first_match_at,
                    candidates,
                } => {
                    if let Some(first) = *first_match_at {
                        let pick_at = first
                            .saturating_add(Millis::new(ONE_CLICK_COALESCE_MS))
                            .min(*deadline);
                        if now >= pick_at {
                            connect_pick = select_strongest_candidate(candidates).cloned();
                        }
                    }
                    if connect_pick.is_none() && now >= *deadline {
                        self.transport_cmds.push_back(BeanTransportCmd::StopScan);
                        disconnect_with_backoff = Some((1_000, true));
                    }
                }
                ScanMode::ReconnectActive { deadline, attempt } => {
                    if now >= *deadline {
                        let next_attempt = attempt.saturating_add(1);
                        let wait_ms = reconnect_backoff_ms(next_attempt);
                        self.transport_cmds.push_back(BeanTransportCmd::StopScan);
                        *scan_mode = ScanMode::ReconnectBackoff {
                            resume_at: now.saturating_add(Millis::new(wait_ms)),
                            attempt: next_attempt,
                        };
                    }
                }
                ScanMode::ReconnectBackoff { resume_at, attempt } => {
                    if now >= *resume_at {
                        let cur_attempt = *attempt;
                        self.transport_cmds.push_back(BeanTransportCmd::StartScan);
                        *scan_mode = ScanMode::ReconnectActive {
                            deadline: now.saturating_add(Millis::new(RECONNECT_SCAN_WINDOW_MS)),
                            attempt: cur_attempt,
                        };
                    }
                }
            },
            LinkPhase::Connecting {
                deadline,
                from_one_click,
                attempt,
                ..
            } => {
                if now >= *deadline {
                    let one_click = *from_one_click;
                    let wait = reconnect_backoff_ms(attempt.saturating_add(1));
                    self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                    disconnect_with_backoff = Some((wait, one_click));
                }
            }
            LinkPhase::Handshaking(ctx) => match &ctx.step {
                HandshakeStep::AwaitingMtu { deadline } => {
                    if now >= *deadline {
                        let limit = ctx.max_write_len;
                        ctx.step = HandshakeStep::AwaitingDeviceInfo {
                            deadline: now.saturating_add(Millis::new(HANDSHAKE_STEP_TIMEOUT_MS)),
                        };
                        gatt_writes.push((limit, encode_get_device_info()));
                    }
                }
                HandshakeStep::AwaitingDeviceInfo { deadline }
                | HandshakeStep::AwaitingEcdh { deadline, .. }
                | HandshakeStep::AwaitingAuth { deadline, .. }
                | HandshakeStep::AwaitingFileListProbe { deadline, .. } => {
                    if now >= *deadline {
                        self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                        disconnect_with_backoff = Some((1_000, false));
                    }
                }
            },
            LinkPhase::AwaitingCaseButton(ctx) => {
                if now >= ctx.deadline {
                    self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                    disconnect_with_backoff = Some((2_000, true));
                }
            }
            LinkPhase::Active(conn) => {
                let limit = conn.max_write_len;
                match &mut conn.flow {
                    ActiveFlow::ReadyIdle { cleanup, .. } => {
                        match *cleanup {
                            Some(IdleCleanup::AwaitingPauseAck { proof, sent_at })
                                if now >= sent_at.saturating_add(Millis::new(PAUSE_ACK_FALLBACK_MS)) =>
                            {
                                gatt_writes
                                    .push((limit, encode_audio_control(AudioControl::Stop)));
                                *cleanup = Some(IdleCleanup::AwaitingStopSettle {
                                    proof,
                                    stop_sent_at: now,
                                });
                            }
                            Some(IdleCleanup::AwaitingStopSettle {
                                proof,
                                stop_sent_at,
                            }) if now
                                >= stop_sent_at
                                    .saturating_add(Millis::new(DELETE_SETTLE_DELAY_MS)) =>
                            {
                                if let Some(valid_proof) = proof {
                                    if !conn.telemetry.device_recording {
                                        conn.known_files.remove(&valid_proof.file_id);
                                        gatt_writes
                                            .push((limit, encode_delete_file(valid_proof.file_id)));
                                    }
                                }
                                *cleanup = None;
                            }
                            Some(IdleCleanup::ScheduledDelete { proof, send_at })
                                if now >= send_at =>
                            {
                                if !conn.telemetry.device_recording {
                                    conn.known_files.remove(&proof.file_id);
                                    gatt_writes.push((limit, encode_delete_file(proof.file_id)));
                                }
                                *cleanup = None;
                            }
                            _ => {}
                        }
                    }
                    ActiveFlow::StartingStream(st) => match &mut st.step {
                        StartingStep::AwaitingRecordNotify { started_at } => {
                            if now >= started_at.saturating_add(Millis::new(NEW_FILE_NOTIFY_WAIT_MS))
                            {
                                let with_end_time = !conn.use_1a_list;
                                gatt_writes.push((limit, encode_file_list(0, with_end_time)));
                                st.step = StartingStep::AwaitingFallbackFileList {
                                    deadline: now.saturating_add(Millis::new(2_500)),
                                };
                            }
                        }
                        StartingStep::AwaitingFallbackFileList { deadline }
                        | StartingStep::AwaitingFileHead { deadline, .. } => {
                            if now >= *deadline {
                                conn.flow = ActiveFlow::ReadyIdle {
    cleanup: None,
    awaiting_host_release: false,
};
                            }
                        }
                    },
                    ActiveFlow::StreamingLive(live) => {
                        if let StreamOrigin::BeanButton(ButtonSync::AwaitingHostLatch {
                            deadline,
                        }) = live.origin
                        {
                            if now >= deadline {
                                live.proof = None;
                                conn.flow = ActiveFlow::ReadyIdle {
    cleanup: None,
    awaiting_host_release: false,
};
                            }
                        }
                    }
                    ActiveFlow::DrainingTail(drain) => {
                        if now >= drain.until {
                            let mode = drain.mode;
                            let emit_commit = drain.emit_button_commit;
                            let proof = drain.proof;
                            if emit_commit {
                                self.pending_host_actions
                                    .push_back(BeanHostAction::ButtonCommitDictation);
                            }
                            if mode == BeanCaptureMode::ListenInMeeting {
                                // D3200 firmware provides no command to stop live 1A/08 slices once 1A/07
                                // starts on an active recording; dropping and immediately re-establishing
                                // the BLE GATT link stops slice notifications without touching the meeting.
                                self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                                disconnect_with_backoff = Some((LISTEN_IN_RELINK_BACKOFF_MS, false));
                            } else {
                                let cleanup = proof.map(|p| IdleCleanup::ScheduledDelete {
                                    proof: p,
                                    send_at: now
                                        .saturating_add(Millis::new(DELETE_SETTLE_DELAY_MS)),
                                });
                                conn.flow = ActiveFlow::ReadyIdle {
                                    cleanup,
                                    awaiting_host_release: emit_commit,
                                };
                            }
                        }
                    }
                }
            }
        }

        if let Some(best) = connect_pick {
            let hint = (!best.peripheral_id.is_empty()).then_some(best.peripheral_id);
            self.transport_cmds.push_back(BeanTransportCmd::StopScan);
            self.transport_cmds.push_back(BeanTransportCmd::Connect {
                mac: best.mac,
                peripheral_hint: hint.clone(),
            });
            self.phase = LinkPhase::Connecting {
                mac: best.mac,
                has_confirmed_mac: best.has_real_mac,
                peripheral_hint: hint,
                deadline: now.saturating_add(Millis::new(CONNECT_TIMEOUT_MS)),
                from_one_click: true,
                attempt: 0,
            };
        } else if let Some((backoff_ms, timed_out_one_click)) = disconnect_with_backoff {
            self.enter_disconnected_state(now, backoff_ms, timed_out_one_click);
        }

        for (limit, frame) in gatt_writes {
            self.enqueue_gatt_frame(limit, &frame);
        }
    }

    fn sync_capture_intent(&mut self, wants_capture: bool, now: Millis) {
        let mut gatt_writes: Vec<(usize, Vec<u8>)> = Vec::new();
        let standby_pref = self.paired.as_ref().is_some_and(|p| p.hot_mic_standby);

        let LinkPhase::Active(ref mut conn) = self.phase else {
            return;
        };
        let limit = conn.max_write_len;

        match &mut conn.flow {
            ActiveFlow::ReadyIdle {
                cleanup,
                awaiting_host_release,
            } => {
                if *awaiting_host_release {
                    if !wants_capture {
                        *awaiting_host_release = false;
                    }
                } else if wants_capture {
                    let _ = self.audio_pipeline.reset();
                    if conn.telemetry.device_recording {
                        if let Some(file_id) = conn
                            .latest_file_id
                            .or(conn.recording_original_time)
                        {
                            gatt_writes.push((
                                limit,
                                encode_start_file_transfer(file_id, 0, true),
                            ));
                            conn.flow = ActiveFlow::StartingStream(StartingFlow {
                                mode: BeanCaptureMode::ListenInMeeting,
                                origin: StreamOrigin::HostTrigger,
                                step: StartingStep::AwaitingFileHead {
                                    file_id,
                                    proof: None,
                                    deadline: now.saturating_add(Millis::new(3_000)),
                                },
                            });
                        } else {
                            let with_end_time = !conn.use_1a_list;
                            gatt_writes.push((limit, encode_file_list(0, with_end_time)));
                            conn.flow = ActiveFlow::StartingStream(StartingFlow {
                                mode: BeanCaptureMode::ListenInMeeting,
                                origin: StreamOrigin::HostTrigger,
                                step: StartingStep::AwaitingFallbackFileList {
                                    deadline: now.saturating_add(Millis::new(2_500)),
                                },
                            });
                        }
                    } else {
                        if let Some(IdleCleanup::ScheduledDelete { proof, .. }) = cleanup.take() {
                            conn.known_files.remove(&proof.file_id);
                            gatt_writes.push((limit, encode_delete_file(proof.file_id)));
                        }
                        conn.telemetry.device_recording = true;
                        gatt_writes.push((limit, encode_audio_control(AudioControl::Start)));
                        conn.flow = ActiveFlow::StartingStream(StartingFlow {
                            mode: BeanCaptureMode::OnDemandManaged,
                            origin: StreamOrigin::HostTrigger,
                            step: StartingStep::AwaitingRecordNotify { started_at: now },
                        });
                    }
                } else if standby_pref && cleanup.is_none() && !conn.telemetry.device_recording {
                    let _ = self.audio_pipeline.reset();
                    conn.telemetry.device_recording = true;
                    gatt_writes.push((limit, encode_audio_control(AudioControl::Start)));
                    conn.flow = ActiveFlow::StartingStream(StartingFlow {
                        mode: BeanCaptureMode::HotMicStandby,
                        origin: StreamOrigin::StandbyLoop,
                        step: StartingStep::AwaitingRecordNotify { started_at: now },
                    });
                }
            }
            ActiveFlow::StartingStream(st) => match &mut st.origin {
                StreamOrigin::BeanButton(sync) => {
                    if wants_capture {
                        *sync = ButtonSync::HostCapturing;
                    } else if matches!(sync, ButtonSync::HostCapturing) {
                        let proof = match st.step {
                            StartingStep::AwaitingFileHead { proof, .. } => proof,
                            _ => None,
                        };
                        conn.telemetry.device_recording = false;
                        gatt_writes.push((limit, encode_audio_control(AudioControl::Pause)));
                        conn.flow = ActiveFlow::ReadyIdle {
                            cleanup: Some(IdleCleanup::AwaitingPauseAck {
                                proof,
                                sent_at: now,
                            }),
                            awaiting_host_release: false,
                        };
                    }
                }
                StreamOrigin::StandbyLoop => {
                    if wants_capture {
                        st.origin = StreamOrigin::HostTrigger;
                    }
                }
                StreamOrigin::HostTrigger => {
                    if !wants_capture {
                        match st.mode {
                            BeanCaptureMode::ListenInMeeting => {
                                if matches!(st.step, StartingStep::AwaitingFileHead { .. }) {
                                    conn.flow = ActiveFlow::DrainingTail(TailDrain {
                                        mode: BeanCaptureMode::ListenInMeeting,
                                        until: now.saturating_add(Millis::new(TAIL_DRAIN_WINDOW_MS)),
                                        emit_button_commit: false,
                                        file_nonce: None,
                                        file_key: None,
                                        proof: None,
                                        seen_sequences: BTreeSet::new(),
                                    });
                                } else {
                                    conn.flow = ActiveFlow::ReadyIdle {
    cleanup: None,
    awaiting_host_release: false,
};
                                }
                            }
                            BeanCaptureMode::HotMicStandby if standby_pref => {
                                st.origin = StreamOrigin::StandbyLoop;
                            }
                            BeanCaptureMode::OnDemandManaged | BeanCaptureMode::HotMicStandby => {
                                let proof = match st.step {
                                    StartingStep::AwaitingFileHead { proof, .. } => proof,
                                    _ => None,
                                };
                                conn.telemetry.device_recording = false;
                                gatt_writes
                                    .push((limit, encode_audio_control(AudioControl::Pause)));
                                conn.flow = ActiveFlow::ReadyIdle {
                                    cleanup: Some(IdleCleanup::AwaitingPauseAck {
                                        proof,
                                        sent_at: now,
                                    }),
                                    awaiting_host_release: false,
                                };
                            }
                        }
                    }
                }
            },
            ActiveFlow::StreamingLive(live) => match &mut live.origin {
                StreamOrigin::BeanButton(sync) => {
                    if wants_capture {
                        *sync = ButtonSync::HostCapturing;
                    } else if matches!(sync, ButtonSync::HostCapturing) {
                        let proof = live.proof;
                        conn.telemetry.device_recording = false;
                        gatt_writes.push((limit, encode_audio_control(AudioControl::Pause)));
                        conn.flow = ActiveFlow::ReadyIdle {
                            cleanup: Some(IdleCleanup::AwaitingPauseAck {
                                proof,
                                sent_at: now,
                            }),
                            awaiting_host_release: false,
                        };
                    }
                }
                StreamOrigin::StandbyLoop => {
                    if wants_capture {
                        live.origin = StreamOrigin::HostTrigger;
                    }
                }
                StreamOrigin::HostTrigger => {
                    if !wants_capture {
                        match live.mode {
                            BeanCaptureMode::ListenInMeeting => {
                                let file_nonce = Some(live.file_nonce);
                                let file_key = Some(live.file_key.clone());
                                let seen = std::mem::take(&mut live.seen_sequences);
                                conn.flow = ActiveFlow::DrainingTail(TailDrain {
                                    mode: BeanCaptureMode::ListenInMeeting,
                                    until: now.saturating_add(Millis::new(TAIL_DRAIN_WINDOW_MS)),
                                    emit_button_commit: false,
                                    file_nonce,
                                    file_key,
                                    proof: None,
                                    seen_sequences: seen,
                                });
                            }
                            BeanCaptureMode::HotMicStandby if standby_pref => {
                                live.origin = StreamOrigin::StandbyLoop;
                            }
                            BeanCaptureMode::OnDemandManaged | BeanCaptureMode::HotMicStandby => {
                                let proof = live.proof;
                                conn.telemetry.device_recording = false;
                                gatt_writes
                                    .push((limit, encode_audio_control(AudioControl::Pause)));
                                conn.flow = ActiveFlow::ReadyIdle {
                                    cleanup: Some(IdleCleanup::AwaitingPauseAck {
                                        proof,
                                        sent_at: now,
                                    }),
                                    awaiting_host_release: false,
                                };
                            }
                        }
                    }
                }
            },
            ActiveFlow::DrainingTail(_) => {}
        }

        for (w_limit, frame) in gatt_writes {
            self.enqueue_gatt_frame(w_limit, &frame);
        }
    }

    fn handle_rx_frame(&mut self, frame: RxFrame, now: Millis) {
        if frame.cmd_type == 0x01 && frame.cmd_id == 0x03 {
            if let Some(push) = parse_battery_level_push(frame.payload()) {
                self.update_telemetry_battery(push.bean_battery_pct, push.case_battery_pct);
            }
            return;
        }
        if frame.cmd_type == 0x01 && frame.cmd_id == 0x04 {
            if let Some(push) = parse_charging_push(frame.payload()) {
                self.update_telemetry_charging(push.bean_charging, push.case_charging);
            }
            return;
        }

        let current_phase = std::mem::replace(
            &mut self.phase,
            LinkPhase::Unpaired {
                timed_out_last_scan: false,
            },
        );

        self.phase = match current_phase {
            LinkPhase::Handshaking(ctx) => self.step_handshake(ctx, &frame, now),
            LinkPhase::AwaitingCaseButton(ctx) => self.step_case_bind(ctx, &frame, now),
            LinkPhase::Active(conn) => self.step_active_session(conn, &frame, now),
            other => other,
        };
    }

    fn update_telemetry_battery(
        &mut self,
        bean_pct: Option<u8>,
        case_pct: Option<u8>,
    ) {
        let slot = match &mut self.phase {
            LinkPhase::Handshaking(ctx) => match &mut ctx.step {
                HandshakeStep::AwaitingEcdh { telemetry, .. }
                | HandshakeStep::AwaitingAuth { telemetry, .. }
                | HandshakeStep::AwaitingFileListProbe { telemetry, .. } => Some(telemetry),
                _ => None,
            },
            LinkPhase::AwaitingCaseButton(ctx) => Some(&mut ctx.telemetry),
            LinkPhase::AuthLocked { telemetry, .. } => Some(telemetry),
            LinkPhase::Active(conn) => Some(&mut conn.telemetry),
            _ => None,
        };
        if let Some(t) = slot {
            t.bean_battery_pct = bean_pct;
            t.case_battery_pct = case_pct;
        }
    }

    fn update_telemetry_charging(&mut self, bean_charging: bool, case_charging: bool) {
        let slot = match &mut self.phase {
            LinkPhase::Handshaking(ctx) => match &mut ctx.step {
                HandshakeStep::AwaitingEcdh { telemetry, .. }
                | HandshakeStep::AwaitingAuth { telemetry, .. }
                | HandshakeStep::AwaitingFileListProbe { telemetry, .. } => Some(telemetry),
                _ => None,
            },
            LinkPhase::AwaitingCaseButton(ctx) => Some(&mut ctx.telemetry),
            LinkPhase::AuthLocked { telemetry, .. } => Some(telemetry),
            LinkPhase::Active(conn) => Some(&mut conn.telemetry),
            _ => None,
        };
        if let Some(t) = slot {
            t.bean_charging = bean_charging;
            t.case_charging = case_charging;
        }
    }

    fn step_handshake(
        &mut self,
        mut ctx: Box<HandshakeContext>,
        frame: &RxFrame,
        now: Millis,
    ) -> LinkPhase {
        let limit = ctx.max_write_len;
        let step = std::mem::replace(
            &mut ctx.step,
            HandshakeStep::AwaitingDeviceInfo { deadline: now },
        );

        match step {
            HandshakeStep::AwaitingMtu { deadline } => {
                ctx.step = HandshakeStep::AwaitingMtu { deadline };
                LinkPhase::Handshaking(ctx)
            }
            HandshakeStep::AwaitingDeviceInfo { deadline } => {
                if frame.cmd_type != 0x01 || frame.cmd_id != 0x01 {
                    ctx.step = HandshakeStep::AwaitingDeviceInfo { deadline };
                    return LinkPhase::Handshaking(ctx);
                }
                let Ok(info) = parse_device_info(frame.payload()) else {
                    self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                    return self.disconnected_link_phase(now, 1_000);
                };
                if !ctx.has_confirmed_mac {
                    if let Some(derived) = info.serial_derived_mac().or(info.case_mac) {
                        ctx.mac = derived;
                        ctx.has_confirmed_mac = true;
                    }
                }
                let telemetry = BeanTelemetry {
                    mac: ctx.mac,
                    serial_number: info.serial_number.clone(),
                    firmware_version: info.firmware_version.clone(),
                    bean_battery_pct: info.bean_battery_pct,
                    bean_charging: info.bean_charging,
                    case_battery_pct: info.case_battery_pct,
                    case_charging: info.case_charging,
                    device_recording: info.recording,
                };
                let Ok(ecdh_key) = P256KeyPair::generate() else {
                    self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                    return self.disconnected_link_phase(now, 1_000);
                };
                let pubkey = ecdh_key.public_key_bytes();
                let Ok(tx) = encode_encryption_handshake(&pubkey) else {
                    self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                    return self.disconnected_link_phase(now, 1_000);
                };
                self.enqueue_gatt_frame(limit, &tx);
                ctx.step = HandshakeStep::AwaitingEcdh {
                    info,
                    telemetry,
                    ecdh_key,
                    deadline: now.saturating_add(Millis::new(HANDSHAKE_STEP_TIMEOUT_MS)),
                };
                LinkPhase::Handshaking(ctx)
            }
            HandshakeStep::AwaitingEcdh {
                info,
                telemetry,
                ecdh_key,
                deadline,
            } => {
                if frame.cmd_type != 0x2E || frame.cmd_id != 0x01 {
                    ctx.step = HandshakeStep::AwaitingEcdh {
                        info,
                        telemetry,
                        ecdh_key,
                        deadline,
                    };
                    return LinkPhase::Handshaking(ctx);
                }
                if !frame.is_status_ok() {
                    self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                    return self.disconnected_link_phase(now, 1_000);
                }
                let Ok(peer) = parse_handshake_reply(frame.payload()) else {
                    self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                    return self.disconnected_link_phase(now, 1_000);
                };
                let Ok(session_key) = ecdh_key
                    .verify_and_derive_key(&peer.device_public_key, &peer.device_shared_secret)
                else {
                    self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                    return self.disconnected_link_phase(now, 1_000);
                };

                if let Some(creds) = self.active_credentials() {
                    if self.send_auth_sequence(limit, &creds, now) {
                        ctx.step = HandshakeStep::AwaitingAuth {
                            info,
                            telemetry,
                            session_key,
                            deadline: now.saturating_add(Millis::new(HANDSHAKE_STEP_TIMEOUT_MS)),
                        };
                        return LinkPhase::Handshaking(ctx);
                    }
                }

                self.enqueue_gatt_frame(limit, &encode_file_list(0, !ctx.use_1a_list));
                ctx.step = HandshakeStep::AwaitingFileListProbe {
                    info,
                    telemetry,
                    session_key,
                    deadline: now.saturating_add(Millis::new(HANDSHAKE_STEP_TIMEOUT_MS)),
                };
                LinkPhase::Handshaking(ctx)
            }
            HandshakeStep::AwaitingAuth {
                info,
                telemetry,
                session_key,
                deadline,
            } => {
                if frame.cmd_type != 0x0B || frame.cmd_id != 0x8B {
                    ctx.step = HandshakeStep::AwaitingAuth {
                        info,
                        telemetry,
                        session_key,
                        deadline,
                    };
                    return LinkPhase::Handshaking(ctx);
                }
                if let Ok(AuthReplyCode::Unbound) = parse_auth_reply(frame.payload()) {
                    self.staged_credentials = None;
                }
                self.enqueue_gatt_frame(limit, &encode_file_list(0, !ctx.use_1a_list));
                ctx.step = HandshakeStep::AwaitingFileListProbe {
                    info,
                    telemetry,
                    session_key,
                    deadline: now.saturating_add(Millis::new(HANDSHAKE_STEP_TIMEOUT_MS)),
                };
                LinkPhase::Handshaking(ctx)
            }
            HandshakeStep::AwaitingFileListProbe {
                info,
                telemetry,
                session_key,
                deadline,
            } => {
                if (frame.cmd_type != 0x1B && frame.cmd_type != 0x1A) || frame.cmd_id != 0x0E {
                    ctx.step = HandshakeStep::AwaitingFileListProbe {
                        info,
                        telemetry,
                        session_key,
                        deadline,
                    };
                    return LinkPhase::Handshaking(ctx);
                }
                let Ok(outcome) = parse_file_list_frame(frame) else {
                    self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                    return self.disconnected_link_phase(now, 1_000);
                };
                match outcome {
                    FileListOutcome::Unauthorized => {
                        if !ctx.tried_external_auth {
                            ctx.tried_external_auth = true;
                            if let Some(ext_creds) = self.store.try_load_external_d3200_auth() {
                                self.staged_credentials = Some(ext_creds.clone());
                                if self.send_auth_sequence(limit, &ext_creds, now) {
                                    ctx.step = HandshakeStep::AwaitingAuth {
                                        info,
                                        telemetry,
                                        session_key,
                                        deadline: now.saturating_add(Millis::new(
                                            HANDSHAKE_STEP_TIMEOUT_MS,
                                        )),
                                    };
                                    return LinkPhase::Handshaking(ctx);
                                }
                            }
                        }
                        LinkPhase::AuthLocked {
                            mac: ctx.mac,
                            peripheral_id: ctx.peripheral_id,
                            max_write_len: limit,
                            telemetry,
                        }
                    }
                    FileListOutcome::Unbound => {
                        let Ok(account_id) = generate_random_account_id() else {
                            self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                            return self.disconnected_link_phase(now, 1_000);
                        };
                        let Ok(bind_key) = P256KeyPair::generate() else {
                            self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                            return self.disconnected_link_phase(now, 1_000);
                        };
                        let pubkey = bind_key.public_key_bytes();
                        let ts = unix_timestamp_secs(now);
                        let Ok(bind_tx) = encode_secure_bind(&account_id, ts, &pubkey) else {
                            self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
                            return self.disconnected_link_phase(now, 1_000);
                        };
                        self.enqueue_gatt_frame(limit, &bind_tx);
                        LinkPhase::AwaitingCaseButton(Box::new(CaseBindContext {
                            mac: ctx.mac,
                            peripheral_id: ctx.peripheral_id,
                            max_write_len: limit,
                            info,
                            telemetry,
                            session_key,
                            account_id,
                            bind_key,
                            deadline: now.saturating_add(Millis::new(CASE_BUTTON_BIND_TIMEOUT_MS)),
                        }))
                    }
                    FileListOutcome::Page(page) => {
                        if !ctx.use_1a_list && frame.cmd_type == 0x1B && page.raw_empty {
                            // D3200 firmware 03.68 returns a 0-byte 1B/0E payload even when recordings exist
                            // or when 1A/0E would report 0xFF/0xFE; probe 1A/0E before declaring ReadyIdle.
                            ctx.use_1a_list = true;
                            self.enqueue_gatt_frame(limit, &encode_file_list(0, false));
                            ctx.step = HandshakeStep::AwaitingFileListProbe {
                                info,
                                telemetry,
                                session_key,
                                deadline: now
                                    .saturating_add(Millis::new(HANDSHAKE_STEP_TIMEOUT_MS)),
                            };
                            return LinkPhase::Handshaking(ctx);
                        }
                        self.finalize_ready_session(
                            ctx.mac,
                            ctx.peripheral_id,
                            limit,
                            ctx.use_1a_list,
                            info,
                            telemetry,
                            session_key,
                            page,
                            now,
                        )
                    }
                }
            }
        }
    }

    fn step_case_bind(
        &mut self,
        ctx: Box<CaseBindContext>,
        frame: &RxFrame,
        now: Millis,
    ) -> LinkPhase {
        if frame.cmd_type != 0x0B {
            return LinkPhase::AwaitingCaseButton(ctx);
        }
        if frame.cmd_id == 0x87 {
            if !frame.is_status_ok() {
                return LinkPhase::AuthLocked {
                    mac: ctx.mac,
                    peripheral_id: ctx.peripheral_id,
                    max_write_len: ctx.max_write_len,
                    telemetry: ctx.telemetry,
                };
            }
            return LinkPhase::AwaitingCaseButton(ctx);
        }
        if frame.cmd_id != 0x88 {
            return LinkPhase::AwaitingCaseButton(ctx);
        }

        let Ok(confirm) = parse_bind_confirmation(frame.payload()) else {
            self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
            return self.disconnected_link_phase(now, 1_000);
        };
        let Ok(derived_binding_key) = ctx.bind_key.verify_and_derive_key(
            &confirm.device_public_key,
            &confirm.device_shared_secret,
        ) else {
            self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
            return self.disconnected_link_phase(now, 1_000);
        };
        let Ok(creds) =
            BeanBindingCredentials::from_key_bytes(ctx.account_id.clone(), &derived_binding_key, None)
        else {
            self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
            return self.disconnected_link_phase(now, 1_000);
        };

        let hot_mic_standby = self.paired.as_ref().is_some_and(|p| p.hot_mic_standby);
        let hint = (!ctx.peripheral_id.is_empty()).then_some(ctx.peripheral_id.clone());
        let record = BeanPairingRecord {
            mac: ctx.mac,
            serial_number: ctx.info.serial_number.clone(),
            firmware_version: ctx.info.firmware_version.clone(),
            peripheral_hint: hint,
            hot_mic_standby,
            credentials: Some(creds.clone()),
        };
        let _ = self.store.save(&record);
        self.paired = Some(record);
        self.staged_credentials = Some(creds.clone());

        let limit = ctx.max_write_len;
        if !self.send_auth_sequence(limit, &creds, now) {
            self.transport_cmds.push_back(BeanTransportCmd::Disconnect);
            return self.disconnected_link_phase(now, 1_000);
        }

        LinkPhase::Handshaking(Box::new(HandshakeContext {
            mac: ctx.mac,
            has_confirmed_mac: true,
            peripheral_id: ctx.peripheral_id,
            max_write_len: limit,
            tried_external_auth: true,
            use_1a_list: false,
            step: HandshakeStep::AwaitingAuth {
                info: ctx.info,
                telemetry: ctx.telemetry,
                session_key: ctx.session_key,
                deadline: now.saturating_add(Millis::new(HANDSHAKE_STEP_TIMEOUT_MS)),
            },
        }))
    }

    fn finalize_ready_session(
        &mut self,
        mac: BeanMac,
        peripheral_id: String,
        max_write_len: usize,
        use_1a_list: bool,
        info: ParsedDeviceInfo,
        mut telemetry: BeanTelemetry,
        session_key: Zeroizing<[u8; 32]>,
        page: ParsedFileList,
        now: Millis,
    ) -> LinkPhase {
        if page.current_transport_file_id.is_some() {
            telemetry.device_recording = true;
        }
        let hot_mic_standby = self.paired.as_ref().is_some_and(|p| p.hot_mic_standby);
        let creds = self.active_credentials();
        let hint = (!peripheral_id.is_empty()).then_some(peripheral_id.clone());

        let record = BeanPairingRecord {
            mac,
            serial_number: info.serial_number.clone(),
            firmware_version: info.firmware_version.clone(),
            peripheral_hint: hint,
            hot_mic_standby,
            credentials: creds,
        };
        let _ = self.store.save(&record);
        self.paired = Some(record);

        let known_files: BTreeSet<u32> = page.files.iter().map(|f| f.file_id).collect();
        let latest_file_id = page
            .current_transport_file_id
            .or(info.recording_original_time)
            .or_else(|| page.files.iter().map(|f| f.file_id).max());

        let flow = if hot_mic_standby && !telemetry.device_recording {
            let _ = self.audio_pipeline.reset();
            telemetry.device_recording = true;
            self.enqueue_gatt_frame(max_write_len, &encode_audio_control(AudioControl::Start));
            ActiveFlow::StartingStream(StartingFlow {
                mode: BeanCaptureMode::HotMicStandby,
                origin: StreamOrigin::StandbyLoop,
                step: StartingStep::AwaitingRecordNotify { started_at: now },
            })
        } else {
            ActiveFlow::ReadyIdle {
                cleanup: None,
                awaiting_host_release: false,
            }
        };

        LinkPhase::Active(Box::new(ConnectedSession {
            mac,
            peripheral_id,
            max_write_len,
            telemetry,
            recording_original_time: info.recording_original_time,
            session_key,
            use_1a_list,
            known_files,
            latest_file_id,
            flow,
        }))
    }

    fn step_active_session(
        &mut self,
        mut conn: Box<ConnectedSession>,
        frame: &RxFrame,
        now: Millis,
    ) -> LinkPhase {
        let limit = conn.max_write_len;
        let _ = &conn.peripheral_id;
        let _ = &conn.mac;

        match (frame.cmd_type, frame.cmd_id) {
            (0x1A, 0x06) => {
                let Some(ev) = parse_recording_started(frame.payload()) else {
                    return LinkPhase::Active(conn);
                };
                conn.telemetry.device_recording = true;
                conn.latest_file_id = Some(ev.file_id);
                self.raw_inspector.last_active_file_id = Some(ev.file_id);

                match &mut conn.flow {
                    ActiveFlow::ReadyIdle { cleanup, .. } => {
                        if let Some(IdleCleanup::ScheduledDelete { proof, .. }) = cleanup.take() {
                            if proof.file_id != ev.file_id {
                                conn.known_files.remove(&proof.file_id);
                                self.enqueue_gatt_frame(limit, &encode_delete_file(proof.file_id));
                            }
                        }
                        let _ = self.audio_pipeline.reset();
                        self.pending_host_actions
                            .push_back(BeanHostAction::ButtonStartDictation);
                        self.enqueue_gatt_frame(
                            limit,
                            &encode_start_file_transfer(ev.file_id, 0, true),
                        );
                        conn.flow = ActiveFlow::StartingStream(StartingFlow {
                            mode: BeanCaptureMode::OnDemandManaged,
                            origin: StreamOrigin::BeanButton(ButtonSync::AwaitingHostLatch {
                                deadline: now
                                    .saturating_add(Millis::new(BUTTON_HOST_LATCH_WINDOW_MS)),
                            }),
                            step: StartingStep::AwaitingFileHead {
                                file_id: ev.file_id,
                                proof: Some(DeletableDictationProof {
                                    file_id: ev.file_id,
                                }),
                                deadline: now.saturating_add(Millis::new(3_000)),
                            },
                        });
                    }
                    ActiveFlow::StartingStream(st) => {
                        if st.mode != BeanCaptureMode::ListenInMeeting {
                            let already_requesting_same = matches!(
                                st.step,
                                StartingStep::AwaitingFileHead {
                                    file_id,
                                    proof: Some(_),
                                    ..
                                } if file_id == ev.file_id
                            );
                            if !already_requesting_same {
                                let proof = Some(DeletableDictationProof {
                                    file_id: ev.file_id,
                                });
                                self.enqueue_gatt_frame(
                                    limit,
                                    &encode_start_file_transfer(ev.file_id, 0, true),
                                );
                                st.step = StartingStep::AwaitingFileHead {
                                    file_id: ev.file_id,
                                    proof,
                                    deadline: now.saturating_add(Millis::new(3_000)),
                                };
                            }
                        }
                    }
                    ActiveFlow::StreamingLive(live) => {
                        if live.mode != BeanCaptureMode::ListenInMeeting {
                            let proof = Some(DeletableDictationProof {
                                file_id: ev.file_id,
                            });
                            if live.file_id == ev.file_id {
                                live.proof = proof;
                            } else {
                                let mode = live.mode;
                                let origin = live.origin;
                                self.enqueue_gatt_frame(
                                    limit,
                                    &encode_start_file_transfer(ev.file_id, 0, true),
                                );
                                conn.flow = ActiveFlow::StartingStream(StartingFlow {
                                    mode,
                                    origin,
                                    step: StartingStep::AwaitingFileHead {
                                        file_id: ev.file_id,
                                        proof,
                                        deadline: now.saturating_add(Millis::new(3_000)),
                                    },
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
            (0x18, 0x82) => {
                let Some(&code) = frame.payload().first() else {
                    return LinkPhase::Active(conn);
                };
                let Some(ctrl) = AudioControl::from_u8(code) else {
                    return LinkPhase::Active(conn);
                };
                match &mut conn.flow {
                    ActiveFlow::ReadyIdle { cleanup, .. } => match (*cleanup, ctrl) {
                        (
                            Some(IdleCleanup::AwaitingPauseAck { proof, .. }),
                            AudioControl::Pause | AudioControl::Stop,
                        ) => {
                            conn.telemetry.device_recording = false;
                            self.enqueue_gatt_frame(
                                limit,
                                &encode_audio_control(AudioControl::Stop),
                            );
                            *cleanup = Some(IdleCleanup::AwaitingStopSettle {
                                proof,
                                stop_sent_at: now,
                            });
                        }
                        (
                            Some(IdleCleanup::AwaitingStopSettle { proof: None, .. }),
                            AudioControl::Stop,
                        ) => {
                            conn.telemetry.device_recording = false;
                            *cleanup = None;
                        }
                        (_, AudioControl::Stop) => {
                            conn.telemetry.device_recording = false;
                        }
                        _ => {}
                    },
                    ActiveFlow::StartingStream(st) if ctrl == AudioControl::Stop => {
                        conn.telemetry.device_recording = false;
                        let proof = match st.step {
                            StartingStep::AwaitingFileHead { proof, .. } => proof,
                            _ => None,
                        };
                        let emit_commit = matches!(
                            st.origin,
                            StreamOrigin::BeanButton(ButtonSync::HostCapturing)
                        );
                        let allowed_proof = match st.origin {
                            StreamOrigin::BeanButton(ButtonSync::AwaitingHostLatch { .. }) => None,
                            _ => proof,
                        };
                        conn.flow = ActiveFlow::DrainingTail(TailDrain {
                            mode: st.mode,
                            until: now.saturating_add(Millis::new(TAIL_DRAIN_WINDOW_MS)),
                            emit_button_commit: emit_commit,
                            file_nonce: None,
                            file_key: None,
                            proof: allowed_proof,
                            seen_sequences: BTreeSet::new(),
                        });
                    }
                    ActiveFlow::StreamingLive(live) if ctrl == AudioControl::Stop => {
                        conn.telemetry.device_recording = false;
                        let emit_commit = matches!(
                            live.origin,
                            StreamOrigin::BeanButton(ButtonSync::HostCapturing)
                                | StreamOrigin::BeanButton(ButtonSync::AwaitingHostLatch { .. })
                        );
                        let allowed_proof = match live.origin {
                            StreamOrigin::BeanButton(ButtonSync::AwaitingHostLatch { .. }) => None,
                            _ => live.proof,
                        };
                        let seen = std::mem::take(&mut live.seen_sequences);
                        conn.flow = ActiveFlow::DrainingTail(TailDrain {
                            mode: live.mode,
                            until: now.saturating_add(Millis::new(TAIL_DRAIN_WINDOW_MS)),
                            emit_button_commit: emit_commit,
                            file_nonce: Some(live.file_nonce),
                            file_key: Some(live.file_key.clone()),
                            proof: allowed_proof,
                            seen_sequences: seen,
                        });
                    }
                    _ => {}
                }
            }
            (0x1B | 0x1A, 0x0E) => {
                if let Ok(FileListOutcome::Page(page)) = parse_file_list_frame(frame) {
                    for f in &page.files {
                        conn.known_files.insert(f.file_id);
                    }
                    let newest = page
                        .current_transport_file_id
                        .or_else(|| page.files.iter().map(|f| f.file_id).max());
                    if let Some(id) = newest {
                        conn.latest_file_id = Some(id);
                    }
                    if let ActiveFlow::StartingStream(st) = &mut conn.flow {
                        if matches!(st.step, StartingStep::AwaitingFallbackFileList { .. }) {
                            if let Some(file_id) = newest.or(conn.latest_file_id) {
                                self.enqueue_gatt_frame(
                                    limit,
                                    &encode_start_file_transfer(file_id, 0, true),
                                );
                                st.step = StartingStep::AwaitingFileHead {
                                    file_id,
                                    proof: None,
                                    deadline: now.saturating_add(Millis::new(3_000)),
                                };
                            } else {
                                conn.flow = ActiveFlow::ReadyIdle {
    cleanup: None,
    awaiting_host_release: false,
};
                            }
                        }
                    }
                }
            }
            (0x1A, 0x07) => {
                if !frame.is_status_ok() {
                    return LinkPhase::Active(conn);
                }
                let Ok(head) = parse_file_head(frame.payload()) else {
                    return LinkPhase::Active(conn);
                };
                if head.error_code != 0 {
                    return LinkPhase::Active(conn);
                }
                if let ActiveFlow::StartingStream(st) = &conn.flow {
                    if let StartingStep::AwaitingFileHead {
                        file_id, proof, ..
                    } = st.step
                    {
                        if file_id != 0 && head.file_id != file_id {
                            return LinkPhase::Active(conn);
                        }
                        let Ok(file_key) = unwrap_file_key(
                            &conn.session_key,
                            &head.session_nonce,
                            &head.wrapped_file_key,
                        ) else {
                            return LinkPhase::Active(conn);
                        };
                        self.raw_inspector.last_active_file_id = Some(head.file_id);
                        conn.flow = ActiveFlow::StreamingLive(LiveStream {
                            mode: st.mode,
                            origin: st.origin,
                            file_id: head.file_id,
                            file_nonce: head.file_nonce,
                            file_key,
                            proof,
                            seen_sequences: BTreeSet::new(),
                        });
                    }
                }
            }
            (0x1A, 0x08 | 0x12) => {
                let Ok(slices) = parse_audio_slices(frame.payload()) else {
                    return LinkPhase::Active(conn);
                };
                match &mut conn.flow {
                    ActiveFlow::StreamingLive(live) => {
                        self.raw_inspector.last_active_file_id = Some(live.file_id);
                        for slice in slices {
                            if !live.seen_sequences.insert(slice.sequence) {
                                continue;
                            }
                            self.raw_inspector.last_sequence = Some(slice.sequence);
                            if let Ok(plain_opus) = decrypt_audio_slice(
                                &live.file_key,
                                &live.file_nonce,
                                slice.sequence,
                                &slice.ciphertext,
                            ) {
                                if let Ok(decoded) =
                                    self.audio_pipeline.decode_and_condition(&plain_opus)
                                {
                                    self.push_decoded_audio(decoded);
                                }
                            }
                        }
                    }
                    ActiveFlow::DrainingTail(drain) => {
                        let (Some(ref file_key), Some(ref file_nonce)) =
                            (&drain.file_key, &drain.file_nonce)
                        else {
                            return LinkPhase::Active(conn);
                        };
                        for slice in slices {
                            if !drain.seen_sequences.insert(slice.sequence) {
                                continue;
                            }
                            self.raw_inspector.last_sequence = Some(slice.sequence);
                            if let Ok(plain_opus) = decrypt_audio_slice(
                                file_key,
                                file_nonce,
                                slice.sequence,
                                &slice.ciphertext,
                            ) {
                                if let Ok(decoded) =
                                    self.audio_pipeline.decode_and_condition(&plain_opus)
                                {
                                    self.push_decoded_audio(decoded);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            (0x1A, 0x0A) => {
                let done = parse_transfer_done(frame.payload());
                let _ = done;
                if let ActiveFlow::ReadyIdle {
                    cleanup: Some(IdleCleanup::AwaitingStopSettle { proof, .. }),
                    awaiting_host_release,
                } = &mut conn.flow
                {
                    let keep_release = *awaiting_host_release;
                    let next_cleanup = proof.map(|valid_proof| IdleCleanup::ScheduledDelete {
                        proof: valid_proof,
                        send_at: now.saturating_add(Millis::new(DELETE_SETTLE_DELAY_MS)),
                    });
                    conn.flow = ActiveFlow::ReadyIdle {
                        cleanup: next_cleanup,
                        awaiting_host_release: keep_release,
                    };
                }
            }
            _ => {}
        }

        LinkPhase::Active(conn)
    }

    fn push_decoded_audio(&mut self, frame: DecodedBeanAudioFrame) {
        self.raw_inspector.last_raw_rms_db = frame.raw_rms_db;
        self.raw_inspector.last_conditioned_rms_db = frame.rms_db;
        if self.pending_audio_frames.len() >= MAX_PENDING_AUDIO_FRAMES {
            self.pending_audio_frames.pop_front();
        }
        self.pending_audio_frames.push_back(frame);
    }

    fn active_credentials(&self) -> Option<BeanBindingCredentials> {
        self.staged_credentials
            .clone()
            .or_else(|| self.paired.as_ref().and_then(|p| p.credentials.clone()))
    }

    fn send_auth_sequence(
        &mut self,
        max_write_len: usize,
        creds: &BeanBindingCredentials,
        now: Millis,
    ) -> bool {
        let Ok(key_bytes) = creds.decode_key_bytes() else {
            return false;
        };
        let Ok(nonce) = generate_random_nonce() else {
            return false;
        };
        if let Some(ref email) = creds.email {
            if let Ok(email_tx) = encode_account_email(email) {
                self.enqueue_gatt_frame(max_write_len, &email_tx);
            }
        }
        let ts = unix_timestamp_secs(now);
        let Ok(auth_tx) = encode_connection_auth(&creds.account_id, ts, &key_bytes, &nonce) else {
            return false;
        };
        self.enqueue_gatt_frame(max_write_len, &auth_tx);
        true
    }

    fn disconnected_link_phase(&mut self, now: Millis, backoff_ms: u64) -> LinkPhase {
        if self.paired.is_some() {
            LinkPhase::Scanning(ScanMode::ReconnectBackoff {
                resume_at: now.saturating_add(Millis::new(backoff_ms)),
                attempt: 0,
            })
        } else {
            LinkPhase::Unpaired {
                timed_out_last_scan: false,
            }
        }
    }
}

fn select_strongest_candidate(candidates: &[ScanCandidate]) -> Option<&ScanCandidate> {
    candidates
        .iter()
        .max_by_key(|c| (u8::from(c.has_real_mac), c.rssi))
}

const fn reconnect_backoff_ms(attempt: u32) -> u64 {
    match attempt {
        0 => 500,
        1 => 1_000,
        2 => 2_000,
        3 => 4_000,
        4 => 8_000,
        _ => 15_000,
    }
}

fn unix_timestamp_secs(now: Millis) -> u32 {
    if now.as_u64() >= EARLIEST_PLAUSIBLE_EPOCH_MS {
        return ((now.as_u64() / 1_000).min(u32::MAX as u64) as u32).max(1);
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs().min(u32::MAX as u64) as u32).max(1))
        .unwrap_or(1_736_068_436)
}

fn provisional_mac_from_id(peripheral_id: &str) -> BeanMac {
    let mut hash = [0x02_u8, 0x0C, 0xF5, 0xDA, 0x00, 0x01];
    for (idx, byte) in peripheral_id.bytes().enumerate() {
        hash[2 + (idx % 4)] ^= byte.wrapping_mul((idx as u8).wrapping_add(3));
    }
    if hash.iter().all(|&b| b == hash[0]) {
        hash[5] ^= 0x5A;
    }
    BeanMac::new(hash).expect("non-identical provisional MAC")
}
