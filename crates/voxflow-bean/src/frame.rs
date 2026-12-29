use voxflow_types::{VoxError, VoxResult};

/// Outbound command magic prefix (`08 EE 00 00 00`).
pub const TX_MAGIC: [u8; 5] = [0x08, 0xEE, 0x00, 0x00, 0x00];

/// Inbound response magic prefix (`09 FF 00 00`).
pub const RX_MAGIC: [u8; 4] = [0x09, 0xFF, 0x00, 0x00];

/// Minimum valid D3200 frame length in bytes.
pub const MIN_FRAME_LEN: usize = 10;

/// Maximum buffered byte capacity retained by [`BeanFrameAssembler`] (`64 KiB`).
pub const MAX_ASSEMBLER_BUFFER_BYTES: usize = 65_536;

/// Computes the 8-bit wrapping additive checksum used by D3200 `08 EE` and `09 FF` frames.
pub fn additive_checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0_u8, |acc, &b| acc.wrapping_add(b))
}

/// Encodes an outbound `08 EE` command frame with little-endian length and trailing checksum.
pub fn encode_tx_frame(cmd_type: u8, cmd_id: u8, payload: &[u8]) -> VoxResult<Vec<u8>> {
    let total_len = payload
        .len()
        .checked_add(MIN_FRAME_LEN)
        .filter(|&len| len <= u16::MAX as usize)
        .ok_or_else(|| VoxError::InvalidValue {
            field: "BeanTxFrame.payload",
            reason: format!("payload length {} exceeds D3200 u16 frame limit", payload.len()),
        })?;
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&TX_MAGIC);
    out.push(cmd_type);
    out.push(cmd_id);
    out.extend_from_slice(&(total_len as u16).to_le_bytes());
    out.extend_from_slice(payload);
    out.push(additive_checksum(&out));
    Ok(out)
}

/// Validated inbound `09 FF` response frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RxFrame {
    pub raw: Vec<u8>,
    pub status: u8,
    pub cmd_type: u8,
    pub cmd_id: u8,
}

impl RxFrame {
    /// Parses and checksum-verifies a single complete `09 FF` frame slice.
    pub fn decode_exact(raw: &[u8]) -> VoxResult<Self> {
        if raw.len() < MIN_FRAME_LEN || !raw.starts_with(&RX_MAGIC) {
            return Err(VoxError::InvalidValue {
                field: "RxFrame",
                reason: "missing 09 FF 00 00 magic or frame shorter than 10 bytes".to_owned(),
            });
        }
        let declared = u16::from_le_bytes([raw[7], raw[8]]) as usize;
        if declared < MIN_FRAME_LEN || declared != raw.len() {
            return Err(VoxError::InvalidValue {
                field: "RxFrame.length",
                reason: format!(
                    "declared frame length {declared} does not match slice length {}",
                    raw.len()
                ),
            });
        }
        let expected = additive_checksum(&raw[..declared - 1]);
        let actual = raw[declared - 1];
        if expected != actual {
            return Err(VoxError::InvalidValue {
                field: "RxFrame.checksum",
                reason: format!(
                    "checksum mismatch on {:02X}/{:02X} expected {expected:02X} got {actual:02X}",
                    raw[5], raw[6]
                ),
            });
        }
        Ok(Self {
            raw: raw.to_vec(),
            status: raw[4],
            cmd_type: raw[5],
            cmd_id: raw[6],
        })
    }

    /// Returns the inner payload slice (`raw[9..raw.len() - 1]`).
    pub fn payload(&self) -> &[u8] {
        &self.raw[9..self.raw.len() - 1]
    }

    /// Evaluates response status according to Anker SoundcoreSDK per-family dispatch rules.
    pub const fn is_status_ok(&self) -> bool {
        match self.cmd_type {
            0x01 | 0x10 | 0xFF => self.status == 1,
            _ => (self.status & 0x0F) == 1,
        }
    }
}

/// Bounded streaming BLE GATT notification reassembler with magic/checksum resynchronization.
#[derive(Debug, Default, Clone)]
pub struct BeanFrameAssembler {
    buf: Vec<u8>,
    bad_checksum_count: u64,
}

impl BeanFrameAssembler {
    /// Creates an empty frame reassembler.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears buffered partial bytes on BLE disconnect.
    pub fn reset(&mut self) {
        self.buf.clear();
    }

    /// Number of candidate headers rejected due to invalid additive checksums.
    pub const fn bad_checksum_count(&self) -> u64 {
        self.bad_checksum_count
    }

    /// Currently buffered unconsumed byte count (`<= 64 KiB`).
    pub fn buffered_len(&self) -> usize {
        self.buf.len()
    }

    /// Feeds an arbitrary BLE notification chunk and extracts zero or more validated [`RxFrame`]s.
    pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<RxFrame> {
        let mut out = Vec::new();
        let mut offset = 0usize;
        while offset < chunk.len() {
            let take = (chunk.len() - offset).min(MAX_ASSEMBLER_BUFFER_BYTES - self.buf.len());
            self.buf.extend_from_slice(&chunk[offset..offset + take]);
            offset += take;
            self.drain_complete_frames(&mut out);
        }
        out
    }

    fn drain_complete_frames(&mut self, out: &mut Vec<RxFrame>) {
        let mut cursor = 0usize;
        loop {
            let remaining = self.buf.len().saturating_sub(cursor);
            if remaining < RX_MAGIC.len() {
                break;
            }
            let Some(rel_magic) = self.buf[cursor..]
                .windows(RX_MAGIC.len())
                .position(|w| w == RX_MAGIC)
            else {
                let keep_tail = remaining.min(RX_MAGIC.len() - 1);
                cursor = self.buf.len() - keep_tail;
                break;
            };
            cursor += rel_magic;
            if self.buf.len() - cursor < MIN_FRAME_LEN {
                break;
            }
            let total_len =
                u16::from_le_bytes([self.buf[cursor + 7], self.buf[cursor + 8]]) as usize;
            if total_len < MIN_FRAME_LEN {
                cursor += 1;
                continue;
            }
            if self.buf.len() - cursor < total_len {
                break;
            }
            let slice = &self.buf[cursor..cursor + total_len];
            let expected = additive_checksum(&slice[..total_len - 1]);
            let actual = slice[total_len - 1];
            if expected == actual {
                out.push(RxFrame {
                    raw: slice.to_vec(),
                    status: slice[4],
                    cmd_type: slice[5],
                    cmd_id: slice[6],
                });
                cursor += total_len;
            } else {
                self.bad_checksum_count = self.bad_checksum_count.saturating_add(1);
                cursor += 1;
            }
        }
        if cursor > 0 {
            self.buf.drain(..cursor);
        }
    }
}
