use core::fmt;
use core::time::Duration;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{VoxError, VoxResult};

/// Monotonic generation identifier for a voice dictation session.
///
/// Stale asynchronous ASR or polish completions whose `SessionId` does not match
/// the active state machine generation are discarded in `O(1)`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct SessionId(pub u64);

impl SessionId {
    pub const INITIAL: Self = Self(1);

    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn as_u64(self) -> u64 {
        self.0
    }

    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "session#{}", self.0)
    }
}

/// Branded duration or monotonic timestamp measured in milliseconds.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct Millis(pub u64);

impl Millis {
    pub const ZERO: Self = Self(0);
    pub const PTT_HYSTERESIS: Self = Self(220);
    pub const PRE_ROLL_WINDOW: Self = Self(300);
    pub const HANDS_FREE_PAUSE: Self = Self(650);
    pub const FAST_POLISH_BUDGET: Self = Self(80);
    pub const UNDO_STAGE1_WINDOW: Self = Self(4_000);
    pub const LEXICON_WATCH_WINDOW: Self = Self(15_000);

    pub const fn new(ms: u64) -> Self {
        Self(ms)
    }

    pub const fn from_secs(secs: u64) -> Self {
        Self(secs.saturating_mul(1_000))
    }

    pub const fn as_u64(self) -> u64 {
        self.0
    }

    pub const fn as_duration(self) -> Duration {
        Duration::from_millis(self.0)
    }

    #[must_use]
    pub const fn saturating_add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }

    #[must_use]
    pub const fn saturating_sub(self, rhs: Self) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }

    #[must_use]
    pub const fn elapsed_since(self, earlier: Self) -> Self {
        Self(self.0.saturating_sub(earlier.0))
    }
}

impl fmt::Display for Millis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}ms", self.0)
    }
}

/// Validated non-zero PCM audio sample rate in Hertz.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct SampleRateHz(u32);

impl SampleRateHz {
    pub const PCM_16KHZ: Self = Self(16_000);
    pub const PCM_24KHZ: Self = Self(24_000);
    pub const PCM_44_1KHZ: Self = Self(44_100);
    pub const PCM_48KHZ: Self = Self(48_000);

    pub fn try_new(hz: u32) -> VoxResult<Self> {
        if hz == 0 {
            return Err(VoxError::InvalidValue {
                field: "sample_rate_hz",
                reason: "sample rate must be greater than 0 Hz".to_owned(),
            });
        }
        Ok(Self(hz))
    }

    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Computes exact sample count for the given millisecond window.
    pub const fn samples_for(self, window: Millis) -> usize {
        ((self.0 as u64).saturating_mul(window.0) / 1_000) as usize
    }
}

impl Default for SampleRateHz {
    fn default() -> Self {
        Self::PCM_16KHZ
    }
}

impl fmt::Display for SampleRateHz {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}Hz", self.0)
    }
}

impl<'de> Deserialize<'de> for SampleRateHz {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = u32::deserialize(deserializer)?;
        Self::try_new(raw).map_err(serde::de::Error::custom)
    }
}

/// Validated finite full-scale audio level in decibels (`dBFS`, `<= 0.0` nominal).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize)]
pub struct Decibels(f32);

impl Decibels {
    pub const SILENCE_FLOOR: Self = Self(-96.0);
    pub const METER_MIN_DBFS: Self = Self(-50.0);
    pub const WHISPER_THRESHOLD: Self = Self(-42.0);
    pub const METER_PEAK_DBFS: Self = Self(-6.0);
    pub const ZERO_DBFS: Self = Self(0.0);

    pub fn try_new(db: f32) -> VoxResult<Self> {
        if !db.is_finite() {
            return Err(VoxError::InvalidValue {
                field: "decibels",
                reason: "dBFS level must be a finite float".to_owned(),
            });
        }
        Ok(Self(db))
    }

    /// Converts linear PCM RMS amplitude (`[0.0, 1.0+]`) into clamped `dBFS`.
    pub fn from_rms(rms: f32) -> Self {
        if !rms.is_finite() || rms <= 1.584_893_2e-5 {
            return Self::SILENCE_FLOOR;
        }
        let db = 20.0 * rms.log10();
        Self(db.clamp(Self::SILENCE_FLOOR.0, 6.0))
    }

    pub const fn as_f32(self) -> f32 {
        self.0
    }

    /// Perceptual log-dB bar height mapping (`[-50 dBFS, -6 dBFS] -> [0.08, 1.0]`,
    /// `0.0` below silence gate `-60 dBFS`) so whispered speech at `-42 dBFS` visibly animates.
    pub fn normalized_meter_level(self) -> f32 {
        if self.0 <= -60.0 {
            return 0.0;
        }
        let t = ((self.0 - Self::METER_MIN_DBFS.0)
            / (Self::METER_PEAK_DBFS.0 - Self::METER_MIN_DBFS.0))
            .clamp(0.0, 1.0);
        0.08 + t * 0.92
    }
}

impl Default for Decibels {
    fn default() -> Self {
        Self::SILENCE_FLOOR
    }
}

impl fmt::Display for Decibels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.1} dBFS", self.0)
    }
}

impl<'de> Deserialize<'de> for Decibels {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = f32::deserialize(deserializer)?;
        Self::try_new(raw).map_err(serde::de::Error::custom)
    }
}
