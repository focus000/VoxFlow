use voxflow_types::{BeanMac, VoxError, VoxResult};

use crate::crypto::{aes_256_ctr_apply, P256_SHARED_SECRET_LEN, P256_UNCOMPRESSED_PUBKEY_LEN};
use crate::frame::{encode_tx_frame, RxFrame};

/// Byte size of one encrypted `1A/08` / `1A/12` transport unit (`seq[4] | flags[1] | opus[160] | pad[1]`).
pub const TRANSPORT_SLICE_UNIT_LEN: usize = 166;

/// Byte size of each padded D3200 Opus packet (`20 ms` @ `64 kbps`).
pub const OPUS_PACKET_WIRE_LEN: usize = 160;

/// Sentinel `1A/07` wire size indicating the file is still actively open on the recorder.
pub const FILE_WIRE_SIZE_IN_PROGRESS: u32 = 0xFFFF_FFFF;

/// `18/82` audio recording control actions.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioControl {
    Stop = 0x00,
    Start = 0x01,
    Pause = 0x02,
}

impl AudioControl {
    /// Parses the leading byte of an `18/82` payload.
    pub const fn from_u8(byte: u8) -> Option<Self> {
        match byte {
            0x00 => Some(Self::Stop),
            0x01 => Some(Self::Start),
            0x02 => Some(Self::Pause),
            _ => None,
        }
    }
}

/// Converts a D3200 raw battery byte (`0..=9` bucket or `10..=100` literal) to `0..=100` percent.
pub const fn decode_battery_pct(raw: u8) -> Option<u8> {
    if raw <= 9 {
        Some((raw + 1) * 10)
    } else if raw <= 100 {
        Some(raw)
    } else {
        None
    }
}

/// Encodes `01/01` (`getDeviceInfo`).
pub fn encode_get_device_info() -> Vec<u8> {
    encode_tx_frame(0x01, 0x01, &[]).expect("fixed empty payload fits frame")
}

/// Encodes `01/A6` (`syncTime`) with Unix UTC seconds and signed timezone hour offset.
pub fn encode_sync_time(timestamp_secs: u32, tz_offset_hours: i8) -> Vec<u8> {
    let mut payload = [0_u8; 5];
    payload[0..4].copy_from_slice(&timestamp_secs.to_le_bytes());
    payload[4] = tz_offset_hours as u8;
    encode_tx_frame(0x01, 0xA6, &payload).expect("fixed 5-byte payload fits frame")
}

/// Encodes `2E/01` (`notifyEncryptFileData`) with a 65-byte uncompressed P-256 public key.
pub fn encode_encryption_handshake(
    public_key: &[u8; P256_UNCOMPRESSED_PUBKEY_LEN],
) -> VoxResult<Vec<u8>> {
    if public_key[0] != 0x04 {
        return Err(VoxError::InvalidValue {
            field: "public_key",
            reason: "uncompressed SEC1 point must start with 0x04".to_owned(),
        });
    }
    encode_tx_frame(0x2E, 0x01, public_key)
}

/// Encodes optional `0B/03` account email metadata (`[len_u8] || email_utf8`) prior to `0B/8B`.
pub fn encode_account_email(email: &str) -> VoxResult<Vec<u8>> {
    let bytes = email.trim().as_bytes();
    if bytes.is_empty() || bytes.len() > 250 {
        return Err(VoxError::InvalidValue {
            field: "account_email",
            reason: format!("email must be 1..=250 UTF-8 bytes, got {}", bytes.len()),
        });
    }
    let mut payload = Vec::with_capacity(1 + bytes.len());
    payload.push(bytes.len() as u8);
    payload.extend_from_slice(bytes);
    encode_tx_frame(0x0B, 0x03, &payload)
}

/// Encodes `0B/87` local secure bind (`01 | uid_len | uid[1..=250] | ts_u32_le | 41 | pubkey_65`).
pub fn encode_secure_bind(
    account_id: &str,
    timestamp_secs: u32,
    public_key: &[u8; P256_UNCOMPRESSED_PUBKEY_LEN],
) -> VoxResult<Vec<u8>> {
    let uid = validate_uid_and_ts(account_id, timestamp_secs)?;
    if public_key[0] != 0x04 {
        return Err(VoxError::InvalidValue {
            field: "public_key",
            reason: "uncompressed SEC1 point must start with 0x04".to_owned(),
        });
    }
    let mut payload = Vec::with_capacity(2 + uid.len() + 4 + 1 + P256_UNCOMPRESSED_PUBKEY_LEN);
    payload.push(0x01);
    payload.push(uid.len() as u8);
    payload.extend_from_slice(uid);
    payload.extend_from_slice(&timestamp_secs.to_le_bytes());
    payload.push(P256_UNCOMPRESSED_PUBKEY_LEN as u8);
    payload.extend_from_slice(public_key);
    encode_tx_frame(0x0B, 0x87, &payload)
}

/// Encodes `0B/8B` per-connection authentication (`ct_len | AES-256-CTR(uid || ts_u32_le) | 10 | nonce[16]`).
pub fn encode_connection_auth(
    account_id: &str,
    timestamp_secs: u32,
    binding_key: &[u8; 32],
    nonce: &[u8; 16],
) -> VoxResult<Vec<u8>> {
    let uid = validate_uid_and_ts(account_id, timestamp_secs)?;
    let mut plain = Vec::with_capacity(uid.len() + 4);
    plain.extend_from_slice(uid);
    plain.extend_from_slice(&timestamp_secs.to_le_bytes());
    let ciphertext = aes_256_ctr_apply(binding_key, nonce, &plain);
    let mut payload = Vec::with_capacity(1 + ciphertext.len() + 1 + nonce.len());
    payload.push(ciphertext.len() as u8);
    payload.extend_from_slice(&ciphertext);
    payload.push(16_u8);
    payload.extend_from_slice(nonce);
    encode_tx_frame(0x0B, 0x8B, &payload)
}

/// Encodes `18/82` audio recording control (`Start = 0x01`, `Pause = 0x02`, `Stop = 0x00`).
pub fn encode_audio_control(action: AudioControl) -> Vec<u8> {
    encode_tx_frame(0x18, 0x82, &[action as u8]).expect("1-byte payload fits frame")
}

/// Encodes `1B/0E` (`with_end_time = true`) or `1A/0E` (`with_end_time = false`) file list query.
pub fn encode_file_list(page: u16, with_end_time: bool) -> Vec<u8> {
    let cmd_type = if with_end_time { 0x1B } else { 0x1A };
    encode_tx_frame(cmd_type, 0x0E, &page.to_le_bytes()).expect("2-byte payload fits frame")
}

/// Encodes `1A/07` (`startTransportAudioFile`) with byte `offset`, `file_id`, and `realtime` flag.
pub fn encode_start_file_transfer(file_id: u32, offset: u32, realtime: bool) -> Vec<u8> {
    let mut payload = [0_u8; 9];
    payload[0..4].copy_from_slice(&offset.to_le_bytes());
    payload[4..8].copy_from_slice(&file_id.to_le_bytes());
    payload[8] = u8::from(realtime);
    encode_tx_frame(0x1A, 0x07, &payload).expect("9-byte payload fits frame")
}

/// Encodes `1A/0A` (`transferCompleteAck`).
pub fn encode_transfer_complete_ack() -> Vec<u8> {
    encode_tx_frame(0x1A, 0x0A, &[0x01]).expect("1-byte payload fits frame")
}

/// Encodes `1A/10` (`deleteFile`) for `file_id`.
pub fn encode_delete_file(file_id: u32) -> Vec<u8> {
    encode_tx_frame(0x1A, 0x10, &file_id.to_le_bytes()).expect("4-byte payload fits frame")
}

fn validate_uid_and_ts(account_id: &str, timestamp_secs: u32) -> VoxResult<&[u8]> {
    let bytes = account_id.as_bytes();
    if bytes.is_empty() || bytes.len() > 250 {
        return Err(VoxError::InvalidValue {
            field: "account_id",
            reason: format!(
                "account_id must be 1..=250 UTF-8 bytes, got {}",
                bytes.len()
            ),
        });
    }
    if timestamp_secs == 0 {
        return Err(VoxError::InvalidValue {
            field: "timestamp_secs",
            reason: "timestamp_secs must be non-zero".to_owned(),
        });
    }
    Ok(bytes)
}

/// Parsed `01/01` DeviceInfo payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDeviceInfo {
    pub connect_status: u8,
    pub bean_battery_pct: Option<u8>,
    pub bean_charging: bool,
    pub firmware_version: String,
    pub serial_number: String,
    pub total_memory_kb: u32,
    pub free_memory_kb: u32,
    pub case_charging: bool,
    pub case_firmware_version: String,
    pub case_battery_pct: Option<u8>,
    pub case_mac: Option<BeanMac>,
    pub device_color: Option<u8>,
    pub recording: bool,
    pub wifi_firmware_version: String,
    pub recording_original_time: Option<u32>,
}

impl ParsedDeviceInfo {
    /// Extracts a fallback [`BeanMac`] from the 16-char D3200 serial suffix (`"3200007f1d3e9f4f"`).
    pub fn serial_derived_mac(&self) -> Option<BeanMac> {
        let hex = if self.serial_number.len() == 16 {
            &self.serial_number[4..16]
        } else if self.serial_number.len() == 12 {
            &self.serial_number[0..12]
        } else {
            return None;
        };
        let mut bytes = [0_u8; 6];
        for (i, slot) in bytes.iter_mut().enumerate() {
            let pair = &hex[i * 2..i * 2 + 2];
            if !pair.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            *slot = u8::from_str_radix(pair, 16).ok()?;
        }
        BeanMac::new(bytes).ok()
    }
}

/// Parses a `01/01` payload (`>= 45` bytes).
pub fn parse_device_info(payload: &[u8]) -> VoxResult<ParsedDeviceInfo> {
    if payload.len() < 45 {
        return Err(VoxError::InvalidValue {
            field: "DeviceInfo",
            reason: format!("expected >= 45 payload bytes, got {}", payload.len()),
        });
    }
    let case_mac_bytes: [u8; 6] = payload[39..45].try_into().expect("6-byte slice");
    let case_mac = BeanMac::new(case_mac_bytes).ok();
    let recording = payload.get(50).copied() == Some(1);
    let wifi_firmware_version = if payload.len() >= 56 {
        decode_ascii_field(&payload[51..56])
    } else {
        String::new()
    };
    let recording_original_time = if recording && payload.len() >= 62 {
        let ts = read_u32_le(payload, 58);
        (ts > 0).then_some(ts)
    } else {
        None
    };

    Ok(ParsedDeviceInfo {
        connect_status: payload[0],
        bean_battery_pct: decode_battery_pct(payload[1]),
        bean_charging: payload[2] == 1,
        firmware_version: decode_ascii_field(&payload[3..8]),
        serial_number: decode_ascii_field(&payload[8..24]).to_ascii_lowercase(),
        total_memory_kb: read_u32_le(payload, 24),
        free_memory_kb: read_u32_le(payload, 28),
        case_charging: payload[32] == 1,
        case_firmware_version: decode_ascii_field(&payload[33..38]),
        case_battery_pct: decode_battery_pct(payload[38]),
        case_mac,
        device_color: payload.get(45).copied(),
        recording,
        wifi_firmware_version,
        recording_original_time,
    })
}

/// Live `01/03` battery percentage push.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryLevelPush {
    pub bean_battery_pct: Option<u8>,
    pub case_battery_pct: Option<u8>,
}

/// Live `01/04` charging state push.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChargingPush {
    pub bean_charging: bool,
    pub case_charging: bool,
}

/// Parses `01/03` battery level push payload.
pub fn parse_battery_level_push(payload: &[u8]) -> Option<BatteryLevelPush> {
    if payload.len() < 2 {
        return None;
    }
    Some(BatteryLevelPush {
        bean_battery_pct: decode_battery_pct(payload[0]),
        case_battery_pct: decode_battery_pct(payload[1]),
    })
}

/// Parses `01/04` charging status push payload.
pub fn parse_charging_push(payload: &[u8]) -> Option<ChargingPush> {
    if payload.len() < 2 {
        return None;
    }
    Some(ChargingPush {
        bean_charging: payload[0] == 1,
        case_charging: payload[1] == 1,
    })
}

/// Parsed `2E/01` or `0B/88` ECDH peer key material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EcdhPeerReply {
    pub device_public_key: [u8; P256_UNCOMPRESSED_PUBKEY_LEN],
    pub device_shared_secret: [u8; P256_SHARED_SECRET_LEN],
}

/// Parses `2E/01` handshake response payload (`device_pubkey[65] || shared_secret[32]`).
pub fn parse_handshake_reply(payload: &[u8]) -> VoxResult<EcdhPeerReply> {
    let min_len = P256_UNCOMPRESSED_PUBKEY_LEN + P256_SHARED_SECRET_LEN;
    if payload.len() < min_len {
        return Err(VoxError::InvalidValue {
            field: "HandshakeReply",
            reason: format!("expected >= {min_len} bytes, got {}", payload.len()),
        });
    }
    if payload[0] != 0x04 {
        return Err(VoxError::InvalidValue {
            field: "HandshakeReply.device_public_key",
            reason: "expected uncompressed 0x04 P-256 point".to_owned(),
        });
    }
    let mut device_public_key = [0_u8; P256_UNCOMPRESSED_PUBKEY_LEN];
    device_public_key.copy_from_slice(&payload[..P256_UNCOMPRESSED_PUBKEY_LEN]);
    let mut device_shared_secret = [0_u8; P256_SHARED_SECRET_LEN];
    device_shared_secret.copy_from_slice(&payload[P256_UNCOMPRESSED_PUBKEY_LEN..min_len]);
    Ok(EcdhPeerReply {
        device_public_key,
        device_shared_secret,
    })
}

/// Parses `0B/88` case-button bind confirmation (`01 | 41 | pubkey[65] | 20 | shared[32]`).
pub fn parse_bind_confirmation(payload: &[u8]) -> VoxResult<EcdhPeerReply> {
    if payload.len() != 100 || payload[0] != 0x01 || payload[1] != 0x41 || payload[67] != 0x20 {
        return Err(VoxError::InvalidValue {
            field: "BindConfirmation",
            reason: format!("malformed 0B/88 payload of length {}", payload.len()),
        });
    }
    if payload[2] != 0x04 {
        return Err(VoxError::InvalidValue {
            field: "BindConfirmation.device_public_key",
            reason: "expected uncompressed 0x04 P-256 point".to_owned(),
        });
    }
    let mut device_public_key = [0_u8; P256_UNCOMPRESSED_PUBKEY_LEN];
    device_public_key.copy_from_slice(&payload[2..67]);
    let mut device_shared_secret = [0_u8; P256_SHARED_SECRET_LEN];
    device_shared_secret.copy_from_slice(&payload[68..100]);
    Ok(EcdhPeerReply {
        device_public_key,
        device_shared_secret,
    })
}

/// Result byte returned by `0B/8B` connection authentication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthReplyCode {
    Ok,
    Rejected,
    Unbound,
    Other(u8),
}

/// Parses `0B/8B` 1-byte authentication result (`0x00` OK, `0xFF` rejected, `0xFD`/`0xFE` unbound).
pub fn parse_auth_reply(payload: &[u8]) -> VoxResult<AuthReplyCode> {
    let &[code] = payload else {
        return Err(VoxError::InvalidValue {
            field: "AuthReply",
            reason: format!("expected 1-byte 0B/8B payload, got {}", payload.len()),
        });
    };
    Ok(match code {
        0x00 => AuthReplyCode::Ok,
        0xFF => AuthReplyCode::Rejected,
        0xFD | 0xFE => AuthReplyCode::Unbound,
        other => AuthReplyCode::Other(other),
    })
}

/// Parsed `1A/06` new-recording notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordingStartedEvent {
    pub file_id: u32,
    pub duration_ms: Option<u32>,
    pub append_pre_audio: bool,
}

/// Parses `1A/06` payload (`file_id u32 LE` + optional `duration_ms` / `append` flag).
pub fn parse_recording_started(payload: &[u8]) -> Option<RecordingStartedEvent> {
    if payload.len() < 4 {
        return None;
    }
    let file_id = read_u32_le(payload, 0);
    if file_id == 0 {
        return None;
    }
    let duration_ms = (payload.len() >= 8).then(|| read_u32_le(payload, 4));
    let append_idx = if payload.len() > 8 { 8 } else { 4 };
    let append_pre_audio = payload.get(append_idx) == Some(&1);
    Some(RecordingStartedEvent {
        file_id,
        duration_ms,
        append_pre_audio,
    })
}

/// Single recording entry in a `1B/0E` or `1A/0E` offline inventory page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileListEntry {
    pub file_id: u32,
    pub end_time: Option<u32>,
    pub duration_ms: u32,
}

/// Parsed `1B/0E` or `1A/0E` inventory page including active open-file trailer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFileList {
    pub files: Vec<FileListEntry>,
    pub declared_count: u16,
    pub current_transport_file_id: Option<u32>,
    pub current_transport_duration: i32,
    pub raw_empty: bool,
}

/// Outcome of decoding a `1B/0E` or `1A/0E` response frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileListOutcome {
    Unauthorized,
    Unbound,
    Page(ParsedFileList),
}

/// Parses a `1B/0E` (`cmd_type == 0x1B`) or `1A/0E` (`cmd_type == 0x1A`) response frame.
pub fn parse_file_list_frame(frame: &RxFrame) -> VoxResult<FileListOutcome> {
    let payload = frame.payload();
    if payload.len() == 1 {
        match payload[0] {
            0xFF => return Ok(FileListOutcome::Unauthorized),
            0xFE | 0xFD => return Ok(FileListOutcome::Unbound),
            _ => {}
        }
    }
    if !frame.is_status_ok() {
        return Err(VoxError::InvalidValue {
            field: "FileList.status",
            reason: format!("unsuccessful status {:02X}", frame.status),
        });
    }
    if payload.is_empty() {
        return Ok(FileListOutcome::Page(ParsedFileList {
            files: Vec::new(),
            declared_count: 0,
            current_transport_file_id: None,
            current_transport_duration: 0,
            raw_empty: true,
        }));
    }
    if payload.len() < 10 {
        return Err(VoxError::InvalidValue {
            field: "FileList",
            reason: format!("file list payload shorter than 10 bytes ({})", payload.len()),
        });
    }
    let with_end_time = frame.cmd_type == 0x1B;
    let count = u16::from_le_bytes([payload[0], payload[1]]);
    let stride = if with_end_time { 12 } else { 8 };
    let trailer_offset = 2 + usize::from(count) * stride;
    let trailer_end = trailer_offset + 8;
    if payload.len() < trailer_end {
        return Err(VoxError::InvalidValue {
            field: "FileList",
            reason: format!(
                "truncated file list payload expected >= {trailer_end}, got {}",
                payload.len()
            ),
        });
    }
    let mut files = Vec::with_capacity(usize::from(count));
    for chunk in payload[2..trailer_offset].chunks_exact(stride) {
        let file_id = read_u32_le(chunk, 0);
        let (end_time, duration_ms) = if with_end_time {
            (Some(read_u32_le(chunk, 4)), read_u32_le(chunk, 8))
        } else {
            (None, read_u32_le(chunk, 4))
        };
        files.push(FileListEntry {
            file_id,
            end_time,
            duration_ms,
        });
    }
    let open_ts = read_u32_le(payload, trailer_offset);
    let open_dur = i32::from_le_bytes(
        payload[trailer_offset + 4..trailer_end]
            .try_into()
            .expect("4-byte i32"),
    );

    Ok(FileListOutcome::Page(ParsedFileList {
        files,
        declared_count: count,
        current_transport_file_id: (open_ts != 0).then_some(open_ts),
        current_transport_duration: open_dur,
        raw_empty: false,
    }))
}

/// Parsed `1A/07` file transfer header (`>= 87` payload bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedFileHead {
    pub file_id: u32,
    pub wire_size: u32,
    pub file_nonce: [u8; 16],
    pub wrapped_file_key: [u8; 46],
    pub session_nonce: [u8; 16],
    pub error_code: u8,
}

impl ParsedFileHead {
    /// Returns `true` when `wire_size` equals `0xFFFF_FFFF` (live open recording).
    pub const fn is_in_progress(&self) -> bool {
        self.wire_size == FILE_WIRE_SIZE_IN_PROGRESS
    }
}

/// Parses a `1A/07` file header payload (`>= 87` bytes).
pub fn parse_file_head(payload: &[u8]) -> VoxResult<ParsedFileHead> {
    if payload.len() < 87 {
        return Err(VoxError::InvalidValue {
            field: "FileHead",
            reason: format!("expected >= 87 payload bytes, got {}", payload.len()),
        });
    }
    let mut file_nonce = [0_u8; 16];
    file_nonce.copy_from_slice(&payload[8..24]);
    let mut wrapped_file_key = [0_u8; 46];
    wrapped_file_key.copy_from_slice(&payload[24..70]);
    let mut session_nonce = [0_u8; 16];
    session_nonce.copy_from_slice(&payload[70..86]);
    Ok(ParsedFileHead {
        file_id: read_u32_le(payload, 0),
        wire_size: read_u32_le(payload, 4),
        file_nonce,
        wrapped_file_key,
        session_nonce,
        error_code: payload[86],
    })
}

/// One 166-byte `1A/08` or `1A/12` encrypted audio transport slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedAudioSlice {
    pub sequence: u32,
    pub flags: u8,
    pub ciphertext: [u8; OPUS_PACKET_WIRE_LEN],
}

impl ParsedAudioSlice {
    /// Returns `true` when the user double-tapped the recorder highlight marker during this slice.
    pub const fn has_highlight_mark(&self) -> bool {
        (self.flags & 0x01) != 0
    }
}

/// Parses one or more 166-byte transport units from a `1A/08` or `1A/12` payload.
pub fn parse_audio_slices(payload: &[u8]) -> VoxResult<Vec<ParsedAudioSlice>> {
    if payload.len() < TRANSPORT_SLICE_UNIT_LEN || payload.len() % TRANSPORT_SLICE_UNIT_LEN != 0 {
        return Err(VoxError::InvalidValue {
            field: "AudioSlices",
            reason: format!(
                "payload length {} is not a positive multiple of {TRANSPORT_SLICE_UNIT_LEN}",
                payload.len()
            ),
        });
    }
    let mut slices = Vec::with_capacity(payload.len() / TRANSPORT_SLICE_UNIT_LEN);
    for unit in payload.chunks_exact(TRANSPORT_SLICE_UNIT_LEN) {
        let mut ciphertext = [0_u8; OPUS_PACKET_WIRE_LEN];
        ciphertext.copy_from_slice(&unit[5..5 + OPUS_PACKET_WIRE_LEN]);
        slices.push(ParsedAudioSlice {
            sequence: read_u32_le(unit, 0),
            flags: unit[4],
            ciphertext,
        });
    }
    Ok(slices)
}

/// Parsed `1A/0A` end-of-transfer notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedTransferDone {
    pub result: u8,
    pub duration_ms: u32,
    pub file_id: Option<u32>,
}

/// Parses `1A/0A` payload (`result u8 | duration_ms u32 LE | file_id u32 LE`).
pub fn parse_transfer_done(payload: &[u8]) -> ParsedTransferDone {
    if payload.len() < 9 {
        return ParsedTransferDone {
            result: payload.first().copied().unwrap_or(0),
            duration_ms: 0,
            file_id: None,
        };
    }
    let raw_id = read_u32_le(payload, 5);
    ParsedTransferDone {
        result: payload[0],
        duration_ms: read_u32_le(payload, 1),
        file_id: (raw_id != 0).then_some(raw_id),
    }
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("4-byte little-endian slice"),
    )
}

fn decode_ascii_field(bytes: &[u8]) -> String {
    bytes
        .split(|&b| b == 0)
        .next()
        .unwrap_or_default()
        .iter()
        .map(|&b| if b.is_ascii() { char::from(b) } else { '\u{FFFD}' })
        .collect::<String>()
        .trim()
        .to_owned()
}
