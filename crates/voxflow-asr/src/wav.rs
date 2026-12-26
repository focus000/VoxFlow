use std::fs;
use std::path::Path;

use voxflow_types::{SampleRateHz, VoxError, VoxResult};

/// Decoded mono normalized `[-1.0, 1.0]` PCM waveform and sample rate loaded from a RIFF `.wav` file.
#[derive(Debug, Clone)]
pub struct PcmWav {
    pub samples: Vec<f32>,
    pub sample_rate: SampleRateHz,
}

impl PcmWav {
    /// Parses a 16-bit/24-bit/32-bit PCM or 32-bit IEEE float RIFF `.wav` file from disk into mono `f32`.
    pub fn read_from_path(path: &Path) -> VoxResult<Self> {
        let bytes = fs::read(path).map_err(|e| VoxError::AudioStream {
            detail: format!("failed to read WAV '{}': {e}", path.display()),
        })?;
        Self::parse_bytes(&bytes)
    }

    /// Parses in-memory RIFF/WAVE bytes into mono `f32` PCM samples.
    pub fn parse_bytes(bytes: &[u8]) -> VoxResult<Self> {
        if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(VoxError::AudioStream {
                detail: "invalid RIFF/WAVE header".to_owned(),
            });
        }

        let mut offset = 12usize;
        let mut format_tag = 0u16;
        let mut channels = 0u16;
        let mut sample_rate_raw = 0u32;
        let mut bits_per_sample = 0u16;
        let mut data_slice: Option<&[u8]> = None;

        while offset + 8 <= bytes.len() {
            let chunk_id = &bytes[offset..offset + 4];
            let chunk_size = u32::from_le_bytes([
                bytes[offset + 4],
                bytes[offset + 5],
                bytes[offset + 6],
                bytes[offset + 7],
            ]) as usize;
            let payload_start = offset + 8;
            let payload_end = payload_start.saturating_add(chunk_size).min(bytes.len());

            if chunk_id == b"fmt " && payload_end - payload_start >= 16 {
                let fmt = &bytes[payload_start..payload_end];
                format_tag = u16::from_le_bytes([fmt[0], fmt[1]]);
                channels = u16::from_le_bytes([fmt[2], fmt[3]]);
                sample_rate_raw = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
                bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);
                if format_tag == 0xFFFE && fmt.len() >= 26 {
                    format_tag = u16::from_le_bytes([fmt[24], fmt[25]]);
                }
            } else if chunk_id == b"data" {
                data_slice = Some(&bytes[payload_start..payload_end]);
                break;
            }

            let padded_size = chunk_size + (chunk_size & 1);
            offset = match payload_start.checked_add(padded_size) {
                Some(next) => next,
                None => break,
            };
        }

        let raw_data = data_slice.ok_or_else(|| VoxError::AudioStream {
            detail: "WAVE file missing data chunk".to_owned(),
        })?;
        if channels == 0 {
            return Err(VoxError::AudioStream {
                detail: "WAVE file reported 0 channels".to_owned(),
            });
        }
        let sample_rate = SampleRateHz::try_new(sample_rate_raw)?;
        let ch = channels as usize;

        let samples = match (format_tag, bits_per_sample) {
            (1, 16) => {
                let frame_bytes = 2 * ch;
                let frame_count = raw_data.len() / frame_bytes;
                let mut out = Vec::with_capacity(frame_count);
                for f in 0..frame_count {
                    let mut acc = 0.0_f32;
                    for c in 0..ch {
                        let idx = f * frame_bytes + c * 2;
                        let s = i16::from_le_bytes([raw_data[idx], raw_data[idx + 1]]);
                        acc += f32::from(s) / 32768.0;
                    }
                    out.push(acc / ch as f32);
                }
                out
            }
            (1, 32) => {
                let frame_bytes = 4 * ch;
                let frame_count = raw_data.len() / frame_bytes;
                let mut out = Vec::with_capacity(frame_count);
                for f in 0..frame_count {
                    let mut acc = 0.0_f32;
                    for c in 0..ch {
                        let idx = f * frame_bytes + c * 4;
                        let s = i32::from_le_bytes([
                            raw_data[idx],
                            raw_data[idx + 1],
                            raw_data[idx + 2],
                            raw_data[idx + 3],
                        ]);
                        acc += (s as f64 / 2_147_483_648.0) as f32;
                    }
                    out.push(acc / ch as f32);
                }
                out
            }
            (3, 32) => {
                let frame_bytes = 4 * ch;
                let frame_count = raw_data.len() / frame_bytes;
                let mut out = Vec::with_capacity(frame_count);
                for f in 0..frame_count {
                    let mut acc = 0.0_f32;
                    for c in 0..ch {
                        let idx = f * frame_bytes + c * 4;
                        let s = f32::from_le_bytes([
                            raw_data[idx],
                            raw_data[idx + 1],
                            raw_data[idx + 2],
                            raw_data[idx + 3],
                        ]);
                        acc += if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
                    }
                    out.push(acc / ch as f32);
                }
                out
            }
            _ => {
                return Err(VoxError::AudioStream {
                    detail: format!(
                        "unsupported WAV encoding: format_tag={format_tag}, bits={bits_per_sample}"
                    ),
                });
            }
        };

        Ok(Self {
            samples,
            sample_rate,
        })
    }
}
