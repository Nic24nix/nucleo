//! Pure time conversion helpers (no unsafe, host-testable).

/// Nanoseconds per second.
pub const NS_PER_SEC: u64 = 1_000_000_000;
/// Femtoseconds per nanosecond.
pub const FS_PER_NS: u64 = 1_000_000;

/// Converts HPET ticks to nanoseconds using the HPET period in femtoseconds.
///
/// Uses u128 intermediate to avoid overflow.
pub fn hpet_ticks_to_ns(ticks: u64, period_fs: u64) -> u64 {
    debug_assert!(period_fs != 0);
    ((ticks as u128 * period_fs as u128) / FS_PER_NS as u128) as u64
}

/// Converts nanoseconds to HPET ticks using the HPET period in femtoseconds.
pub fn ns_to_hpet_ticks(ns: u64, period_fs: u64) -> u64 {
    debug_assert!(period_fs != 0);
    ((ns as u128 * FS_PER_NS as u128) / period_fs as u128) as u64
}

/// Converts timer ticks to nanoseconds for a fixed frequency.
///
/// Uses u128 intermediate to avoid overflow.
pub fn ticks_to_ns(ticks: u64, hz: u64) -> u64 {
    debug_assert!(hz != 0);
    ((ticks as u128 * NS_PER_SEC as u128) / hz as u128) as u64
}

/// Converts nanoseconds to ticks for a fixed frequency.
pub fn ns_to_ticks(ns: u64, hz: u64) -> u64 {
    debug_assert!(hz != 0);
    ((ns as u128 * hz as u128) / NS_PER_SEC as u128) as u64
}

/// Accumulates a possibly-wrapping hardware counter into a monotonic u64.
///
/// width_bits is 32 or 64.
#[derive(Clone, Copy, Debug)]
pub struct AccumulatingCounter {
    width_bits: u8,
    last: u64,
    acc: u64,
}

impl AccumulatingCounter {
    /// Creates a new accumulator from an initial raw counter reading.
    pub const fn new(width_bits: u8, initial: u64) -> Self {
        Self {
            width_bits,
            last: initial,
            acc: 0,
        }
    }

    /// Resets the accumulator with a given counter width and initial reading.
    pub fn reset(&mut self, width_bits: u8, initial: u64) {
        self.width_bits = width_bits;
        self.last = initial;
        self.acc = 0;
    }

    /// Updates with a new raw reading and returns the monotonic accumulated value.
    pub fn update(&mut self, raw: u64) -> u64 {
        let delta = if self.width_bits == 64 {
            raw.wrapping_sub(self.last)
        } else {
            let mask = if self.width_bits == 32 {
                0xffff_ffffu64
            } else {
                (1u64 << self.width_bits) - 1
            };
            (raw.wrapping_sub(self.last)) & mask
        };
        self.acc = self.acc.wrapping_add(delta);
        self.last = raw;
        self.acc
    }

    /// Current accumulated value.
    pub const fn value(&self) -> u64 {
        self.acc
    }
}
