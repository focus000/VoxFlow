use std::fs;
use std::path::Path;
use voxflow_types::{SampleRateHz, VoxError, VoxResult};

use crate::resampler::PolyphaseResampler;

/// Sample encoding formats supported by the zero-dependency RIFF `.wav` codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavSampleFormat {
    Pcm16Le,
    Float32Le,
}

/// Decoded RIFF `.wav` buffer normalized to interleaved `[-1.0, 1.0]` `f32` samples.
#[derive(Debug, Clone, PartialEq)]
pub struct WavAudio {
    pub sample_rate: SampleRateHz,
    pub channels: u16,
    pub format: WavSampleFormat,
    pub samples: Vec<f32>,
}

/// Parses a RIFF/WAVE byte buffer supporting 16-bit signed PCM (`format = 1`) and
/// 32-bit IEEE float (`format = 3`, plus `WAVE_FORMAT_EXTENSIBLE` `0xFFFE`).
pub fn decode_wav_bytes(bytes: &[u8]) -> VoxResult<WavAudio> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(VoxError::AudioStream {
            detail: "invalid RIFF/WAVE header magic".to_owned(),
        });
    }

    let mut offset = 12_usize;
    let mut fmt_tag: Option<u16> = None;
    let mut channels: u16 = 0;
    let mut sample_rate_raw: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut data_slice: Option<&[u8]> = None;

    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_len = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let body_start = offset + 8;
        let body_end = body_start.saturating_add(chunk_len).min(bytes.len());

        if chunk_id == b"fmt " {
            if body_end - body_start < 16 {
                return Err(VoxError::AudioStream {
                    detail: "truncated WAVE fmt chunk".to_owned(),
                });
            }
            let fmt_body = &bytes[body_start..body_end];
            let mut tag = u16::from_le_bytes([fmt_body[0], fmt_body[1]]);
            channels = u16::from_le_bytes([fmt_body[2], fmt_body[3]]);
            sample_rate_raw =
                u32::from_le_bytes([fmt_body[4], fmt_body[5], fmt_body[6], fmt_body[7]]);
            bits_per_sample = u16::from_le_bytes([fmt_body[14], fmt_body[15]]);
            if tag == 0xFFFE && fmt_body.len() >= 26 {
                tag = u16::from_le_bytes([fmt_body[24], fmt_body[25]]);
            }
            fmt_tag = Some(tag);
        } else if chunk_id == b"data" {
            data_slice = Some(&bytes[body_start..body_end]);
            if fmt_tag.is_some() {
                break;
            }
        }

        let padded = chunk_len + (chunk_len & 1);
        offset = match body_start.checked_add(padded) {
            Some(next) => next,
            None => break,
        };
    }

    let tag = fmt_tag.ok_or_else(|| VoxError::AudioStream {
        detail: "missing fmt chunk in WAV file".to_owned(),
    })?;
    let raw_data = data_slice.ok_or_else(|| VoxError::AudioStream {
        detail: "missing data chunk in WAV file".to_owned(),
    })?;
    if channels == 0 {
        return Err(VoxError::AudioStream {
            detail: "WAV channel count cannot be zero".to_owned(),
        });
    }
    let sample_rate = SampleRateHz::try_new(sample_rate_raw)?;

    let (format, samples) = match (tag, bits_per_sample) {
        (1, 16) => {
            let mut out = Vec::with_capacity(raw_data.len() / 2);
            for pair in raw_data.chunks_exact(2) {
                let s = i16::from_le_bytes([pair[0], pair[1]]);
                out.push((s as f32) / 32768.0);
            }
            (WavSampleFormat::Pcm16Le, out)
        }
        (3, 32) => {
            let mut out = Vec::with_capacity(raw_data.len() / 4);
            for quad in raw_data.chunks_exact(4) {
                let s = f32::from_le_bytes([quad[0], quad[1], quad[2], quad[3]]);
                out.push(if s.is_finite() { s } else { 0.0 });
            }
            (WavSampleFormat::Float32Le, out)
        }
        _ => {
            return Err(VoxError::AudioStream {
                detail: format!(
                    "unsupported WAV encoding: format_tag={tag}, bits_per_sample={bits_per_sample}"
                ),
            });
        }
    };

    Ok(WavAudio {
        sample_rate,
        channels,
        format,
        samples,
    })
}

/// Reads a RIFF `.wav` file from disk.
pub fn read_wav_file(path: impl AsRef<Path>) -> VoxResult<WavAudio> {
    let bytes = fs::read(path.as_ref()).map_err(|err| VoxError::AudioStream {
        detail: format!("failed reading WAV '{}': {err}", path.as_ref().display()),
    })?;
    decode_wav_bytes(&bytes)
}

/// Reads a `.wav` file and converts it into 16 kHz mono `f32` using [`PolyphaseResampler`].
pub fn read_wav_16khz_mono(path: impl AsRef<Path>) -> VoxResult<Vec<f32>> {
    let wav = read_wav_file(path)?;
    let mut resampler =
        PolyphaseResampler::try_new(wav.sample_rate, wav.channels, SampleRateHz::PCM_16KHZ)?;
    let mut mono_16k = Vec::new();
    resampler.process_interleaved(&wav.samples, &mut mono_16k);
    Ok(mono_16k)
}

/// Encodes interleaved `samples` into a canonical RIFF/WAVE byte vector.
pub fn encode_wav_bytes(
    samples: &[f32],
    sample_rate: SampleRateHz,
    channels: u16,
    format: WavSampleFormat,
) -> VoxResult<Vec<u8>> {
    if channels == 0 {
        return Err(VoxError::InvalidValue {
            field: "channels",
            reason: "WAV channel count must be >= 1".to_owned(),
        });
    }
    let (format_tag, bits_per_sample, bytes_per_sample): (u16, u16, usize) = match format {
        WavSampleFormat::Pcm16Le => (1, 16, 2),
        WavSampleFormat::Float32Le => (3, 32, 4),
    };

    let data_bytes_len =
        samples
            .len()
            .checked_mul(bytes_per_sample)
            .ok_or_else(|| VoxError::InvalidValue {
                field: "samples",
                reason: "WAV data size overflow".to_owned(),
            })?;
    let riff_chunk_size =
        36_u32
            .checked_add(data_bytes_len as u32)
            .ok_or_else(|| VoxError::InvalidValue {
                field: "samples",
                reason: "WAV RIFF size exceeds 4 GiB".to_owned(),
            })?;

    let block_align = channels.saturating_mul(bytes_per_sample as u16);
    let byte_rate = sample_rate.as_u32().saturating_mul(block_align as u32);

    let mut out = Vec::with_capacity(44 + data_bytes_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_chunk_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&format_tag.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.as_u32().to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_bytes_len as u32).to_le_bytes());

    match format {
        WavSampleFormat::Pcm16Le => {
            for &s in samples {
                let clamped = if s.is_finite() {
                    s.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                let quantized = (clamped * 32767.0).round() as i16;
                out.extend_from_slice(&quantized.to_le_bytes());
            }
        }
        WavSampleFormat::Float32Le => {
            for &s in samples {
                let clean = if s.is_finite() { s } else { 0.0 };
                out.extend_from_slice(&clean.to_le_bytes());
            }
        }
    }

    Ok(out)
}

/// Writes interleaved `samples` atomically to `path` via a sibling temporary file + rename.
pub fn write_wav_file(
    path: impl AsRef<Path>,
    samples: &[f32],
    sample_rate: SampleRateHz,
    channels: u16,
    format: WavSampleFormat,
) -> VoxResult<()> {
    let target = path.as_ref();
    let bytes = encode_wav_bytes(samples, sample_rate, channels, format)?;
    let tmp_path = target.with_extension("wav.tmp");
    fs::write(&tmp_path, &bytes).map_err(|err| VoxError::AudioStream {
        detail: format!("failed writing temp WAV '{}': {err}", tmp_path.display()),
    })?;
    fs::rename(&tmp_path, target).map_err(|err| VoxError::AudioStream {
        detail: format!("failed renaming WAV '{}': {err}", target.display()),
    })?;
    Ok(())
}
