use opus_decoder::OpusDecoder;
use voxflow_audio::{
    compute_rms, Decibels, SampleRateHz, VoxtConditioningChain, WaveformBarAnalyzer,
    WAVEFORM_BAR_COUNT,
};
use voxflow_types::{VoxError, VoxResult};

/// Number of `16 kHz` mono PCM samples decoded from one `20 ms` D3200 Opus packet.
pub const BEAN_PCM_FRAME_SAMPLES_16K: usize = 320;

const MAX_OPUS_DECODE_SAMPLES_16K: usize = 960;
const AUTO_RESET_CORRUPT_THRESHOLD: u32 = 3;

/// Unconditioned and conditioned `16 kHz` mono PCM frames plus 9-bar HUD meter levels from one D3200 Opus slice.
#[derive(Debug, Clone)]
pub struct DecodedBeanAudioFrame {
    pub raw_pcm_16khz: Vec<f32>,
    pub raw_rms_db: Decibels,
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
    decoded_packets: u64,
    corrupt_packets: u32,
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
            decoded_packets: 0,
            corrupt_packets: 0,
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

    /// Resets cumulative Opus packet counters to zero.
    pub fn reset_counters(&mut self) {
        self.decoded_packets = 0;
        self.corrupt_packets = 0;
    }

    /// Returns the count of consecutive corrupt frames encountered since the last valid packet.
    pub const fn consecutive_corrupt_frames(&self) -> u32 {
        self.consecutive_corrupt_frames
    }

    /// Returns the cumulative number of valid `16 kHz` Opus packets decoded.
    pub const fn decoded_packets(&self) -> u64 {
        self.decoded_packets
    }

    /// Returns the cumulative number of corrupt or undecodable Opus packets rejected.
    pub const fn corrupt_packets(&self) -> u32 {
        self.corrupt_packets
    }

    /// Strips trailing `0x00` padding bytes appended by the D3200 to fixed 160-byte Opus slots.
    pub fn trim_opus_padding(padded_frame: &[u8]) -> &[u8] {
        let mut len = padded_frame.len();
        while len > 1 && padded_frame[len - 1] == 0 {
            len -= 1;
        }
        &padded_frame[..len]
    }

    /// Decodes one decrypted 160-byte D3200 Opus packet into unconditioned and conditioned `16 kHz` mono `f32` PCM and 9 bars.
    pub fn decode_and_condition(
        &mut self,
        padded_opus_frame: &[u8],
    ) -> VoxResult<DecodedBeanAudioFrame> {
        if padded_opus_frame.is_empty() {
            self.on_corrupt_frame();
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
                self.decoded_packets = self.decoded_packets.saturating_add(1);
                let mut raw_pcm_16khz = Vec::with_capacity(decoded_samples);
                for &sample in &self.pcm_i16_scratch[..decoded_samples] {
                    raw_pcm_16khz.push((sample as f32) / 32_768.0);
                }
                let raw_rms_db = Decibels::from_rms(compute_rms(&raw_pcm_16khz));
                let mut pcm_16khz = raw_pcm_16khz.clone();
                let rms_db = self.conditioning.process_in_place(&mut pcm_16khz);
                let dt_secs = ((decoded_samples as f32) / 16_000.0).max(0.005);
                let bars = self.waveform.analyze_and_step(&pcm_16khz, dt_secs);
                Ok(DecodedBeanAudioFrame {
                    raw_pcm_16khz,
                    raw_rms_db,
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
        self.corrupt_packets = self.corrupt_packets.saturating_add(1);
        self.consecutive_corrupt_frames = self.consecutive_corrupt_frames.saturating_add(1);
        if self.consecutive_corrupt_frames >= AUTO_RESET_CORRUPT_THRESHOLD {
            let _ = self.reset();
        }
    }
}
