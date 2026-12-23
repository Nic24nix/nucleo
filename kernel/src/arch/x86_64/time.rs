//! Clock source initialization and monotonic time (M3, no interrupts).

use core::sync::atomic::{AtomicU64, Ordering};

use super::cpu;
use super::hpet::Hpet;
use super::port::{inb, outb};
use crate::kinfo;
use nucleo_mm::time::{
    hpet_ticks_to_ns, ns_to_ticks, ticks_to_ns, AccumulatingCounter, FS_PER_NS, NS_PER_SEC,
};

const PIT_CMD: u16 = 0x43;
const PIT_CH2_DATA: u16 = 0x42;
const PIT_PORT_B: u16 = 0x61;
const PIT_CH2_SC: u8 = 0b10 << 6;
const PIT_ACCESS_LOHI: u8 = 0b11 << 4;
const PIT_MODE_TERMINAL_COUNT: u8 = 0b000 << 1; // mode 0: OUT low until TC
const PIT_PORTB_OUT2: u8 = 1 << 5;
const PIT_PORTB_GATE2: u8 = 1 << 0;

static CLOCK_SOURCE: AtomicU64 = AtomicU64::new(0); // 1 = HPET, 2 = TSC
static HPET_PERIOD_FS: AtomicU64 = AtomicU64::new(0);
static TSC_HZ: AtomicU64 = AtomicU64::new(0);
static TSC_BASE: AtomicU64 = AtomicU64::new(0);
static HPET_ACC: AccumulatingHolder = AccumulatingHolder::new();

struct AccumulatingHolder(core::cell::UnsafeCell<AccumulatingCounter>);
// SAFETY: M3 is single-CPU (BSP only) and all clock access is monotonic on BSP.
unsafe impl Sync for AccumulatingHolder {}

impl AccumulatingHolder {
    const fn new() -> Self {
        Self(core::cell::UnsafeCell::new(AccumulatingCounter::new(64, 0)))
    }
    fn update(&self, raw: u64) -> u64 {
        // SAFETY: Single BSP, no concurrent clock access in M3.
        unsafe { (*self.0.get()).update(raw) }
    }
    fn reset(&self, width_bits: u8, initial: u64) {
        // SAFETY: Single BSP, no concurrent clock access in M3.
        unsafe { (*self.0.get()).reset(width_bits, initial) }
    }
}

/// Calibrated TSC frequency in Hz (available after `init`).
pub fn tsc_hz() -> u64 {
    TSC_HZ.load(Ordering::Relaxed)
}

/// Returns nanoseconds since clock initialization, or 0 if uninitialized.
pub fn monotonic_ns() -> u64 {
    match CLOCK_SOURCE.load(Ordering::Relaxed) {
        1 => {
            let period = HPET_PERIOD_FS.load(Ordering::Relaxed);
            // SAFETY: HPET MMIO was mapped during init on BSP with IF=0;
            // subsequent reads are safe on the same CPU.
            let raw = unsafe { super::hpet::counter_virt_read() };
            let ticks = HPET_ACC.update(raw);
            hpet_ticks_to_ns(ticks, period)
        }
        2 => {
            let hz = TSC_HZ.load(Ordering::Relaxed);
            let base = TSC_BASE.load(Ordering::Relaxed);
            let rdtsc = cpu::rdtsc();
            ticks_to_ns(rdtsc.saturating_sub(base), hz)
        }
        _ => 0,
    }
}

/// Initializes HPET (if present) or PIT fallback and calibrates the TSC.
/// Must be called on the BSP with IF=0.
pub fn init(hpet_phys: Option<u64>) {
    let hpet = hpet_phys.and_then(Hpet::try_init);

    let tsc_hz = if let Some(ref hp) = hpet {
        calibrate_tsc_with_hpet(hp)
    } else {
        calibrate_tsc_with_pit()
    };

    TSC_HZ.store(tsc_hz.max(1), Ordering::Release);
    TSC_BASE.store(cpu::rdtsc(), Ordering::Release);

    if let Some(ref hp) = hpet {
        HPET_PERIOD_FS.store(hp.period_fs, Ordering::Release);
        HPET_ACC.reset(if hp.width_64 { 64 } else { 32 }, hp.counter());
        CLOCK_SOURCE.store(1, Ordering::Release);
        kinfo!("M3: clock source=HPET");
    } else {
        CLOCK_SOURCE.store(2, Ordering::Release);
        kinfo!("M3: clock source=TSC");
    }
}

fn calibrate_tsc_with_hpet(hpet: &Hpet) -> u64 {
    let width_bits = if hpet.width_64 { 64 } else { 32 };
    let mut acc = AccumulatingCounter::new(width_bits, hpet.counter());
    let tsc0 = cpu::rdtsc();
    let start = acc.value();
    // ~10 ms window using integer ns arithmetic.
    let window_ticks = ns_to_ticks(10_000_000, hz_from_period(hpet.period_fs));
    loop {
        let now = acc.update(hpet.counter());
        if now.saturating_sub(start) >= window_ticks {
            let tsc1 = cpu::rdtsc();
            let dt_tsc = tsc1.saturating_sub(tsc0);
            let elapsed_ns = hpet_ticks_to_ns(now.saturating_sub(start), hpet.period_fs);
            if elapsed_ns == 0 || dt_tsc == 0 {
                return 0;
            }
            return ((dt_tsc as u128 * NS_PER_SEC as u128) / elapsed_ns as u128) as u64;
        }
        core::hint::spin_loop();
    }
}

fn hz_from_period(period_fs: u64) -> u64 {
    ((FS_PER_NS as u128 * NS_PER_SEC as u128) / period_fs as u128) as u64
}

/// Calibrates TSC using PIT channel 2 in one-shot polling mode (no IRQ).
fn calibrate_tsc_with_pit() -> u64 {
    // SAFETY: Standard PC PIT ports 0x42/0x43/0x61; one-shot mode, no IRQ.
    // Gate2 enabled via port B bit 0; OUT2 polled via port B bit 5.
    unsafe {
        let pb = inb(PIT_PORT_B);
        outb(PIT_PORT_B, pb & !PIT_PORTB_GATE2);
        outb(
            PIT_CMD,
            PIT_CH2_SC | PIT_ACCESS_LOHI | PIT_MODE_TERMINAL_COUNT,
        );
        let count = 11_931u16; // ~10 ms at 1.193182 MHz
        outb(PIT_CH2_DATA, count as u8);
        outb(PIT_CH2_DATA, (count >> 8) as u8);
        outb(PIT_PORT_B, inb(PIT_PORT_B) | PIT_PORTB_GATE2);

        let tsc0 = cpu::rdtsc();
        // Poll until OUT2 goes high.
        for _ in 0..50_000_000 {
            if inb(PIT_PORT_B) & PIT_PORTB_OUT2 != 0 {
                let tsc1 = cpu::rdtsc();
                let dt = tsc1.saturating_sub(tsc0);
                // 10 ms = 1/100 s
                return dt.saturating_mul(100);
            }
            core::hint::spin_loop();
        }
        0
    }
}
