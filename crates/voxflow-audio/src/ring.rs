use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use voxflow_types::{Millis, SampleRateHz, VoxError, VoxResult};

/// Minimum recommended pre-roll duration (`300 ms`) to preserve initial plosives.
pub const MIN_PRE_ROLL_MS: u64 = 300;
/// Maximum configurable pre-roll duration (`600 ms`) for quiet whispered speech onsets.
pub const MAX_PRE_ROLL_MS: u64 = 600;

/// Lock-free, zero-allocation single-producer single-consumer 16 kHz PCM ring buffer
/// with configurable `300..=600 ms` pre-roll rewind on capture trigger.
pub struct PcmPreRollRing {
    sample_rate: SampleRateHz,
    pre_roll: Millis,
    capacity: usize,
    mask: usize,
    slots: Box<[AtomicU32]>,
    write_cursor: AtomicU64,
    read_cursor: AtomicU64,
}

impl PcmPreRollRing {
    /// Allocates a new fixed-capacity lock-free PCM ring buffer.
    ///
    /// `pre_roll` must be within `300..=600 ms`, and `active_window` controls how many
    /// milliseconds of unread speech can accumulate beyond the pre-roll window.
    pub fn try_new(
        sample_rate: SampleRateHz,
        pre_roll: Millis,
        active_window: Millis,
    ) -> VoxResult<Self> {
        if pre_roll.as_u64() < MIN_PRE_ROLL_MS || pre_roll.as_u64() > MAX_PRE_ROLL_MS {
            return Err(VoxError::InvalidValue {
                field: "pre_roll",
                reason: format!(
                    "pre-roll must be between {MIN_PRE_ROLL_MS}ms and {MAX_PRE_ROLL_MS}ms, got {pre_roll}"
                ),
            });
        }
        let total_ms = pre_roll.saturating_add(active_window);
        let min_samples = sample_rate.samples_for(total_ms).max(1024);
        let capacity = min_samples
            .checked_next_power_of_two()
            .ok_or_else(|| VoxError::InvalidValue {
                field: "active_window",
                reason: "requested ring buffer capacity overflows usize".to_owned(),
            })?;

        let mut vec = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            vec.push(AtomicU32::new(0.0_f32.to_bits()));
        }

        Ok(Self {
            sample_rate,
            pre_roll,
            capacity,
            mask: capacity - 1,
            slots: vec.into_boxed_slice(),
            write_cursor: AtomicU64::new(0),
            read_cursor: AtomicU64::new(0),
        })
    }

    /// Creates a standard 16 kHz ring buffer with a `600 ms` pre-roll and `30 s` active buffer.
    pub fn new_16khz_default() -> Self {
        Self::try_new(
            SampleRateHz::PCM_16KHZ,
            Millis::new(MAX_PRE_ROLL_MS),
            Millis::from_secs(30),
        )
        .expect("default 16 kHz ring dimensions are valid")
    }

    /// Returns the sample rate of this ring buffer.
    pub const fn sample_rate(&self) -> SampleRateHz {
        self.sample_rate
    }

    /// Returns the configured pre-roll duration.
    pub const fn pre_roll(&self) -> Millis {
        self.pre_roll
    }

    /// Returns the power-of-two slot capacity in samples.
    pub const fn capacity_samples(&self) -> usize {
        self.capacity
    }

    /// Pushes mono `f32` PCM samples from the real-time producer thread without allocating.
    ///
    /// Returns the number of samples written (`samples.len()`). If the consumer falls behind
    /// by more than `capacity_samples()`, older unread samples are overwritten cleanly.
    pub fn push_samples(&self, samples: &[f32]) -> usize {
        let mut w = self.write_cursor.load(Ordering::Relaxed);
        for &sample in samples {
            let clean = if sample.is_finite() { sample } else { 0.0 };
            let idx = (w as usize) & self.mask;
            self.slots[idx].store(clean.to_bits(), Ordering::Relaxed);
            w = w.wrapping_add(1);
        }
        self.write_cursor.store(w, Ordering::Release);
        samples.len()
    }

    /// Arms capture at `t = 0 ms`, rewinding the consumer cursor by the configured pre-roll
    /// window so consonants spoken immediately before or during trigger press are retained.
    pub fn arm_capture(&self) -> usize {
        self.arm_capture_with_override(self.pre_roll)
    }

    /// Arms capture using an explicit pre-roll window clamped to `[0, capacity_samples()]`.
    pub fn arm_capture_with_override(&self, pre_roll: Millis) -> usize {
        let w = self.write_cursor.load(Ordering::Acquire);
        let pre_roll_samples = self
            .sample_rate
            .samples_for(pre_roll)
            .min(self.capacity.saturating_sub(1)) as u64;
        let rewind_to = w.saturating_sub(pre_roll_samples);
        self.read_cursor.store(rewind_to, Ordering::Release);
        (w - rewind_to) as usize
    }

    /// Returns the number of unread samples currently available for consumption.
    pub fn available_samples(&self) -> usize {
        let w = self.write_cursor.load(Ordering::Acquire);
        let r = self.read_cursor.load(Ordering::Acquire);
        let unread = w.saturating_sub(r);
        let max_keep = self.capacity as u64;
        unread.min(max_keep) as usize
    }

    /// Pops up to `out.len()` samples into the caller-supplied slice without heap allocation.
    pub fn pop_samples(&self, out: &mut [f32]) -> usize {
        if out.is_empty() {
            return 0;
        }
        let w = self.write_cursor.load(Ordering::Acquire);
        let mut r = self.read_cursor.load(Ordering::Relaxed);
        let max_keep = self.capacity as u64;
        if w.saturating_sub(r) > max_keep {
            r = w - max_keep;
        }
        let available = (w.saturating_sub(r) as usize).min(out.len());
        for slot_out in out.iter_mut().take(available) {
            let idx = (r as usize) & self.mask;
            let bits = self.slots[idx].load(Ordering::Relaxed);
            *slot_out = f32::from_bits(bits);
            r = r.wrapping_add(1);
        }
        self.read_cursor.store(r, Ordering::Release);
        available
    }

    /// Resets both producer and consumer cursors and zeroes stored samples.
    pub fn clear(&self) {
        for slot in self.slots.iter() {
            slot.store(0.0_f32.to_bits(), Ordering::Relaxed);
        }
        self.write_cursor.store(0, Ordering::Release);
        self.read_cursor.store(0, Ordering::Release);
    }
}
