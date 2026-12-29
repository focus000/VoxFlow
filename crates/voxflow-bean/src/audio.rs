use opus_decoder::OpusDecoder;
use voxflow_audio::{
    Decibels, SampleRateHz, VoxtConditioningChain, WaveformBarAnalyzer, WAVEFORM_BAR_COUNT,
};
use voxflow_types::{VoxError, VoxResult};

/// Number of `16 kHz` mono PCM samples decoded from one `20 ms` D3200 Opus packet.
pub const BEAN_PCM_FRAME_SAMPLES_16K: usize = 320;

const MAX_OPUS_DECODE_SAMPLES_16K: usize = 960;
const AUTO_RESET_CORRUPT_THRESHOLD: u32 = 3;

/// Conditioned `16 kHz` mono PCM frame and 9-bar HUD meter levels produced from one D3200 Opus slice.
#[derive(Debug, Clone)]
pub struct DecodedBeanAudioFrame {
    pub pcm_16khz: Vec<f32>,
    pub rms_db: Decibels,
    pub bars: [f32; WAVEFORM_BAR_COUNT],
}

/// Pure-Rust `16 kHz` Opus decoder, Butterworth/AGC/Limiter DSP chain, and 9-bar waveform analyzer.
pub struct BeanAudioPipeline {
    decoder: OpusDecoder,
    pcm_i16_scratch: [i16; MAX_OPUS_DECODE_SAMPLES_16K],
    conditioning: VoxtConditioningChain,
    waveform: WaveformBarAnalyzer,
    consecutive_corrupt_frames: u32,
}

impl BeanAudioPipeline {
    /// Creates a new `16 kHz` mono Opus + DSP audio pipeline.
    pub fn try_new() -> VoxResult<Self> {
        let decoder = OpusDecoder::new(16_000, 1).map_err(|err| VoxError::AudioStream {
            detail: format!("failed initializing 16 kHz mono Opus decoder: {err}"),
        })?;
        Ok(Self {
            decoder,
            pcm_i16_scratch: [0_i16; MAX_OPUS_DECODE_SAMPLES_16K],
            conditioning: VoxtConditioningChain::new(SampleRateHz::PCM_16KHZ),
            waveform: WaveformBarAnalyzer::new(SampleRateHz::PCM_16KHZ),
            consecutive_corrupt_frames: 0,
        })
    }

    /// Resets the Opus decoder, DSP filter history, and waveform spring state for a fresh stream.
    pub fn reset(&mut self) -> VoxResult<()> {
        self.decoder = OpusDecoder::new(16_000, 1).map_err(|err| VoxError::AudioStream {
            detail: format!("failed resetting 16 kHz mono Opus decoder: {err}"),
        })?;
        self.conditioning.reset();
        self.waveform = WaveformBarAnalyzer::new(SampleRateHz::PCM_16KHZ);
        self.consecutive_corrupt_frames = 0;
        Ok(())
    }

    /// Returns the count of consecutive corrupt frames encountered since the last valid packet.
    pub const fn consecutive_corrupt_frames(&self) -> u32 {
        self.consecutive_corrupt_frames
    }

    /// Strips trailing `0x00` padding bytes appended by the D3200 to fixed 160-byte Opus slots.
    pub fn trim_opus_padding(padded_frame: &[u8]) -> &[u8] {
        let mut len = padded_frame.len();
        while len > 1 && padded_frame[len - 1] == 0 {
            len -= 1;
        }
        &padded_frame[..len]
    }

    /// Decodes one decrypted 160-byte D3200 Opus packet into conditioned `16 kHz` mono `f32` PCM and 9 bars.
    pub fn decode_and_condition(
        &mut self,
        padded_opus_frame: &[u8],
    ) -> VoxResult<DecodedBeanAudioFrame> {
        if padded_opus_frame.is_empty() {
            return Err(VoxError::AudioStream {
                detail: "empty Opus packet".to_owned(),
            });
        }
        let packet = Self::trim_opus_padding(padded_opus_frame);
        match self
            .decoder
            .decode(packet, &mut self.pcm_i16_scratch, false)
        {
            Ok(decoded_samples) if decoded_samples > 0 => {
                self.consecutive_corrupt_frames = 0;
                let mut pcm_16khz = Vec::with_capacity(decoded_samples);
                for &sample in &self.pcm_i16_scratch[..decoded_samples] {
                    pcm_16khz.push((sample as f32) / 32_768.0);
                }
                let rms_db = self.conditioning.process_in_place(&mut pcm_16khz);
                let dt_secs = ((decoded_samples as f32) / 16_000.0).max(0.005);
                let bars = self.waveform.analyze_and_step(&pcm_16khz, dt_secs);
                Ok(DecodedBeanAudioFrame {
                    pcm_16khz,
                    rms_db,
                    bars,
                })
            }
            Ok(_) => {
                self.on_corrupt_frame();
                Err(VoxError::AudioStream {
                    detail: "Opus decoder produced 0 samples".to_owned(),
                })
            }
            Err(err) => {
                self.on_corrupt_frame();
                Err(VoxError::AudioStream {
                    detail: format!("Opus decode error: {err}"),
                })
            }
        }
    }

    fn on_corrupt_frame(&mut self) {
        self.consecutive_corrupt_frames = self.consecutive_corrupt_frames.saturating_add(1);
        if self.consecutive_corrupt_frames >= AUTO_RESET_CORRUPT_THRESHOLD {
            let _ = self.reset();
        }
    }
}
