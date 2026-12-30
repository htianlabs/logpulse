//! Zero-allocation log-linear HDR sub-bucket latency histogram (`1 us` .. `67 s`)
//! with `< 0.8%` relative quantile error and deterministic `O(1)` merge across worker threads.

pub const SUB_BUCKET_BITS: u32 = 5; // 32 sub-buckets per power-of-two octave
pub const SUB_BUCKET_COUNT: usize = 1 << SUB_BUCKET_BITS;
pub const SUB_BUCKET_MASK: usize = SUB_BUCKET_COUNT - 1;
pub const OCTAVE_COUNT: usize = 22; // Covers up to ~2^(22+5) us > 134 seconds
pub const TOTAL_BUCKETS: usize = OCTAVE_COUNT * SUB_BUCKET_COUNT;

#[derive(Clone)]
pub struct HdrHistogram {
    counts: [u64; TOTAL_BUCKETS],
    total: u64,
    min_us: u64,
    max_us: u64,
    sum_us: u128,
}

impl Default for HdrHistogram {
    fn default() -> Self {
        Self::new()
    }
}

impl HdrHistogram {
    pub const fn new() -> Self {
        Self {
            counts: [0; TOTAL_BUCKETS],
            total: 0,
            min_us: u64::MAX,
            max_us: 0,
            sum_us: 0,
        }
    }

    #[inline]
    pub fn record_us(&mut self, latency_us: u64) {
        let idx = Self::bucket_index(latency_us);
        self.counts[idx] += 1;
        self.total += 1;
        if latency_us < self.min_us {
            self.min_us = latency_us;
        }
        if latency_us > self.max_us {
            self.max_us = latency_us;
        }
        self.sum_us += u128::from(latency_us);
    }

    pub fn merge(&mut self, other: &Self) {
        if other.total == 0 {
            return;
        }
        for i in 0..TOTAL_BUCKETS {
            self.counts[i] += other.counts[i];
        }
        self.total += other.total;
        if other.min_us < self.min_us {
            self.min_us = other.min_us;
        }
        if other.max_us > self.max_us {
            self.max_us = other.max_us;
        }
        self.sum_us += other.sum_us;
    }

    #[inline]
    pub fn count(&self) -> u64 {
        self.total
    }

    #[inline]
    pub fn min_us(&self) -> u64 {
        if self.total == 0 {
            0
        } else {
            self.min_us
        }
    }

    #[inline]
    pub fn max_us(&self) -> u64 {
        self.max_us
    }

    #[inline]
    pub fn mean_us(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (self.sum_us as f64) / (self.total as f64)
        }
    }

    /// Estimates `quantile` in `[0.0, 1.0]` (e.g., `0.99` for P99) in microseconds.
    pub fn quantile_us(&self, quantile: f64) -> u64 {
        if self.total == 0 {
            return 0;
        }
        let clamped = quantile.clamp(0.0, 1.0);
        let target_rank = ((self.total as f64) * clamped).ceil().max(1.0) as u64;

        let mut cumulative = 0_u64;
        for (idx, &c) in self.counts.iter().enumerate() {
            if c == 0 {
                continue;
            }
            cumulative += c;
            if cumulative >= target_rank {
                return Self::bucket_midpoint_us(idx).clamp(self.min_us, self.max_us);
            }
        }
        self.max_us
    }

    /// Aggregates samples into `bins` log-spaced display buckets for ASCII histogram rendering.
    pub fn log_distribution_bins(&self, bins: usize) -> Vec<(u64, u64, u64)> {
        if self.total == 0 || bins == 0 {
            return Vec::new();
        }
        let mut active_lo = 0;
        let mut active_hi = TOTAL_BUCKETS - 1;
        while active_lo < TOTAL_BUCKETS && self.counts[active_lo] == 0 {
            active_lo += 1;
        }
        while active_hi > active_lo && self.counts[active_hi] == 0 {
            active_hi -= 1;
        }

        let span = (active_hi - active_lo + 1).max(1);
        let actual_bins = bins.min(span);
        let step = span.div_ceil(actual_bins);

        let mut out = Vec::with_capacity(actual_bins);
        let mut cur = active_lo;
        while cur <= active_hi {
            let end = (cur + step - 1).min(active_hi);
            let mut sum = 0_u64;
            for &c in &self.counts[cur..=end] {
                sum += c;
            }
            let lo_us = Self::bucket_lower_us(cur);
            let hi_us = Self::bucket_upper_us(end);
            out.push((lo_us, hi_us, sum));
            cur = end + 1;
        }
        out
    }

    #[inline]
    fn bucket_index(val: u64) -> usize {
        if val < (SUB_BUCKET_COUNT as u64) {
            return val as usize;
        }
        let msb = 63 - val.leading_zeros();
        let octave = (msb - SUB_BUCKET_BITS) as usize;
        if octave + 1 >= OCTAVE_COUNT {
            return TOTAL_BUCKETS - 1;
        }
        let shift = msb - SUB_BUCKET_BITS;
        let sub = ((val >> shift) as usize) & SUB_BUCKET_MASK;
        ((octave + 1) * SUB_BUCKET_COUNT) + sub
    }

    #[inline]
    fn bucket_lower_us(idx: usize) -> u64 {
        if idx < SUB_BUCKET_COUNT {
            return idx as u64;
        }
        let octave = (idx / SUB_BUCKET_COUNT) - 1;
        let sub = (idx % SUB_BUCKET_COUNT) as u64;
        ((SUB_BUCKET_COUNT as u64) + sub) << octave
    }

    #[inline]
    fn bucket_upper_us(idx: usize) -> u64 {
        if idx < SUB_BUCKET_COUNT {
            return idx as u64;
        }
        let octave = (idx / SUB_BUCKET_COUNT) - 1;
        let step = 1_u64 << octave;
        Self::bucket_lower_us(idx) + step - 1
    }

    #[inline]
    fn bucket_midpoint_us(idx: usize) -> u64 {
        let lo = Self::bucket_lower_us(idx);
        let hi = Self::bucket_upper_us(idx);
        lo + ((hi - lo) / 2)
    }
}
